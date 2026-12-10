use std::{path::PathBuf, sync::Arc};

use clap::{Parser, Subcommand, ValueEnum};
use quantaflow_core::{
    CoreApi, CoreConfig, CoreEngine,
    model::{ConnectionProfile, Protocol, RemotePath, TransferDirection},
};

#[derive(Parser)]
#[command(
    name = "quantaflow",
    version,
    about = "QuantaFlow headless transfer CLI"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Credential {
        #[command(subcommand)]
        command: CredentialCommand,
    },
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    Remote {
        #[command(subcommand)]
        command: RemoteCommand,
    },
    Upload {
        profile_id: String,
        local_path: PathBuf,
        remote_path: String,
    },
    Download {
        profile_id: String,
        remote_path: String,
        local_path: PathBuf,
    },
    Jobs,
    Cancel {
        job_id: String,
    },
    QueueLimit {
        limit: usize,
    },
    Discover,
}

#[derive(Subcommand)]
enum CredentialCommand {
    /// Securely prompt for a secret and store it in the OS credential vault.
    Set {
        credential_id: String,
        #[arg(long)]
        stdin: bool,
    },
    Delete {
        credential_id: String,
    },
}

#[derive(Subcommand)]
enum ProfileCommand {
    List,
    Create {
        name: String,
        host: String,
        #[arg(long, value_enum, default_value_t = ProtocolArg::Sftp)]
        protocol: ProtocolArg,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        username: Option<String>,
    },
    Delete {
        profile_id: String,
    },
}

#[derive(Subcommand)]
enum RemoteCommand {
    Ls {
        profile_id: String,
        #[arg(default_value = "/")]
        path: String,
    },
    Mkdir {
        profile_id: String,
        path: String,
    },
    Rename {
        profile_id: String,
        from: String,
        to: String,
    },
    Delete {
        profile_id: String,
        path: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ProtocolArg {
    Sftp,
    Ftp,
    Ftps,
}
impl From<ProtocolArg> for Protocol {
    fn from(value: ProtocolArg) -> Self {
        match value {
            ProtocolArg::Sftp => Self::Sftp,
            ProtocolArg::Ftp => Self::Ftp,
            ProtocolArg::Ftps => Self::Ftps,
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let core: Arc<dyn CoreApi> = Arc::new(CoreEngine::new(CoreConfig::with_system_backends()?)?);
    let output = execute(core.as_ref(), args.command).await?;
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

async fn execute(
    core: &dyn CoreApi,
    command: Command,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let output = match command {
        Command::Credential {
            command:
                CredentialCommand::Set {
                    credential_id,
                    stdin,
                },
        } => {
            use std::io::Read;
            let secret = if stdin {
                let mut secret = String::new();
                std::io::stdin().read_to_string(&mut secret)?;
                secret.trim_end_matches(['\r', '\n']).to_owned()
            } else {
                rpassword::prompt_password("Secret: ")?
            };
            core.set_credential(credential_id.clone(), secret).await?;
            serde_json::json!({"stored": credential_id})
        }
        Command::Credential {
            command: CredentialCommand::Delete { credential_id },
        } => {
            core.delete_credential(credential_id.clone()).await?;
            serde_json::json!({"deleted": credential_id})
        }
        Command::Profile {
            command: ProfileCommand::List,
        } => serde_json::to_value(core.list_profiles().await?)?,
        Command::Profile {
            command:
                ProfileCommand::Create {
                    name,
                    host,
                    protocol,
                    port,
                    username,
                },
        } => {
            let mut profile = ConnectionProfile::new(name, protocol.into(), host);
            profile.port = port;
            profile.username = username;
            core.save_profile(profile.clone()).await?;
            serde_json::to_value(profile)?
        }
        Command::Profile {
            command: ProfileCommand::Delete { profile_id },
        } => {
            core.delete_profile(parse_id(&profile_id)?).await?;
            serde_json::json!({"deleted":profile_id})
        }
        Command::Remote {
            command: RemoteCommand::Ls { profile_id, path },
        } => serde_json::to_value(
            core.list_directory(parse_id(&profile_id)?, RemotePath::new(path))
                .await?,
        )?,
        Command::Remote {
            command: RemoteCommand::Mkdir { profile_id, path },
        } => {
            core.create_directory(parse_id(&profile_id)?, RemotePath::new(path.clone()))
                .await?;
            serde_json::json!({"created":path})
        }
        Command::Remote {
            command:
                RemoteCommand::Rename {
                    profile_id,
                    from,
                    to,
                },
        } => {
            core.rename(
                parse_id(&profile_id)?,
                RemotePath::new(from.clone()),
                RemotePath::new(to.clone()),
            )
            .await?;
            serde_json::json!({"renamed":{"from":from,"to":to}})
        }
        Command::Remote {
            command: RemoteCommand::Delete { profile_id, path },
        } => {
            core.delete(parse_id(&profile_id)?, RemotePath::new(path.clone()))
                .await?;
            serde_json::json!({"deleted":path})
        }
        Command::Upload {
            profile_id,
            local_path,
            remote_path,
        } => serde_json::to_value(
            core.enqueue_transfer(
                parse_id(&profile_id)?,
                local_path,
                RemotePath::new(remote_path),
                TransferDirection::Upload,
            )
            .await?,
        )?,
        Command::Download {
            profile_id,
            remote_path,
            local_path,
        } => serde_json::to_value(
            core.enqueue_transfer(
                parse_id(&profile_id)?,
                local_path,
                RemotePath::new(remote_path),
                TransferDirection::Download,
            )
            .await?,
        )?,
        Command::Jobs => serde_json::to_value(core.list_jobs().await?)?,
        Command::Cancel { job_id } => {
            serde_json::to_value(core.cancel_job(parse_id(&job_id)?).await?)?
        }
        Command::QueueLimit { limit } => serde_json::to_value(core.set_concurrency(limit).await?)?,
        Command::Discover => serde_json::to_value(core.discover_hosts().await?)?,
    };
    Ok(output)
}

fn parse_id<T: std::str::FromStr>(value: &str) -> Result<T, Box<dyn std::error::Error>>
where
    T::Err: std::error::Error + 'static,
{
    Ok(value.parse()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantaflow_core::InMemoryCore;

    #[tokio::test]
    async fn cli_remote_and_queue_commands_call_core_api() {
        let core = InMemoryCore::default();
        let profile = ConnectionProfile::new("mock", Protocol::Sftp, "mock.test");
        core.save_profile(profile.clone()).await.unwrap();
        execute(
            &core,
            Command::Remote {
                command: RemoteCommand::Mkdir {
                    profile_id: profile.id.to_string(),
                    path: "/created".into(),
                },
            },
        )
        .await
        .unwrap();
        let jobs = execute(&core, Command::QueueLimit { limit: 1 })
            .await
            .unwrap();
        assert!(jobs.as_array().unwrap().is_empty());
        let job = core
            .enqueue_transfer(
                profile.id,
                PathBuf::from("local"),
                RemotePath::from("/remote"),
                TransferDirection::Upload,
            )
            .await
            .unwrap();
        let listed = execute(&core, Command::Jobs).await.unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["id"], job.id.to_string());
    }
}
