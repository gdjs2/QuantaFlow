use std::{path::PathBuf, sync::Arc};

use clap::{Parser, Subcommand, ValueEnum};
use quantaflow_core::{
    CoreApi, CoreConfig, CoreEngine,
    model::{
        Authentication, ConnectionProfile, FtpsMode, Protocol, RemotePath, SftpBackend,
        TransferDirection,
    },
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
        /// Recursively download a remote directory into an existing local directory.
        #[arg(long)]
        recursive: bool,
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
        /// Authentication method (defaults to ssh-agent for SFTP, anonymous otherwise).
        #[arg(long, value_enum)]
        auth: Option<AuthArg>,
        /// Password credential ID; generated automatically for password auth if omitted.
        #[arg(long, requires = "auth")]
        credential_id: Option<String>,
        /// Private-key path; required for --auth private-key.
        #[arg(long)]
        key_path: Option<PathBuf>,
        /// Existing vault ID for an encrypted key's passphrase.
        #[arg(long, conflicts_with = "store_passphrase")]
        passphrase_credential_id: Option<String>,
        /// Generate and include a vault ID for a private-key passphrase.
        #[arg(long)]
        store_passphrase: bool,
        /// SFTP implementation (defaults to embedded); only valid with SFTP.
        #[arg(long, value_enum)]
        sftp_backend: Option<SftpBackendArg>,
        /// FTPS mode (defaults to auto); only valid with FTPS.
        #[arg(long, value_enum)]
        ftps_mode: Option<FtpsModeArg>,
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

#[derive(Clone, Copy, Debug, ValueEnum)]
enum AuthArg {
    Password,
    PrivateKey,
    SshAgent,
    Anonymous,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum SftpBackendArg {
    Embedded,
    Openssh,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum FtpsModeArg {
    Auto,
    Explicit,
    Implicit,
}

impl From<SftpBackendArg> for SftpBackend {
    fn from(value: SftpBackendArg) -> Self {
        match value {
            SftpBackendArg::Embedded => Self::Embedded,
            SftpBackendArg::Openssh => Self::OpenSsh,
        }
    }
}

impl From<FtpsModeArg> for FtpsMode {
    fn from(value: FtpsModeArg) -> Self {
        match value {
            FtpsModeArg::Auto => Self::Auto,
            FtpsModeArg::Explicit => Self::Explicit,
            FtpsModeArg::Implicit => Self::Implicit,
        }
    }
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
                    auth,
                    credential_id,
                    key_path,
                    passphrase_credential_id,
                    store_passphrase,
                    sftp_backend,
                    ftps_mode,
                },
        } => {
            let (profile, credential_ids_to_set) = build_profile(
                name,
                host,
                protocol,
                port,
                username,
                auth,
                credential_id,
                key_path,
                passphrase_credential_id,
                store_passphrase,
                sftp_backend,
                ftps_mode,
            )?;
            core.save_profile(profile.clone()).await?;
            serde_json::json!({"profile":profile,"credential_ids_to_set":credential_ids_to_set})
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
                false,
            )
            .await?,
        )?,
        Command::Download {
            profile_id,
            remote_path,
            local_path,
            recursive,
        } => serde_json::to_value(
            core.enqueue_transfer(
                parse_id(&profile_id)?,
                local_path,
                RemotePath::new(remote_path),
                TransferDirection::Download,
                recursive,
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

#[allow(clippy::too_many_arguments)]
fn build_profile(
    name: String,
    host: String,
    protocol: ProtocolArg,
    port: Option<u16>,
    username: Option<String>,
    auth: Option<AuthArg>,
    credential_id: Option<String>,
    key_path: Option<PathBuf>,
    passphrase_credential_id: Option<String>,
    store_passphrase: bool,
    sftp_backend: Option<SftpBackendArg>,
    ftps_mode: Option<FtpsModeArg>,
) -> Result<(ConnectionProfile, Vec<String>), Box<dyn std::error::Error>> {
    let protocol: Protocol = protocol.into();
    if sftp_backend.is_some() && protocol != Protocol::Sftp {
        return Err("--sftp-backend is only valid with --protocol sftp".into());
    }
    if ftps_mode.is_some() && protocol != Protocol::Ftps {
        return Err("--ftps-mode is only valid with --protocol ftps".into());
    }
    let auth = auth.unwrap_or(match protocol {
        Protocol::Sftp => AuthArg::SshAgent,
        Protocol::Ftp | Protocol::Ftps => AuthArg::Anonymous,
    });
    let mut profile = ConnectionProfile::new(name, protocol, host);
    profile.port = port;
    profile.username = username;
    profile.sftp_backend = sftp_backend.unwrap_or(SftpBackendArg::Embedded).into();
    profile.ftps_mode = ftps_mode.unwrap_or(FtpsModeArg::Auto).into();
    let mut credential_ids_to_set = Vec::new();

    if profile.sftp_backend == SftpBackend::OpenSsh {
        match auth {
            AuthArg::Password => {
                return Err("the OpenSSH backend does not support password auth; use the embedded backend or ssh-agent".into());
            }
            AuthArg::PrivateKey if passphrase_credential_id.is_some() || store_passphrase => {
                return Err("the OpenSSH backend cannot read passphrases from the credential vault; load the encrypted key into ssh-agent".into());
            }
            _ => {}
        }
    }

    match auth {
        AuthArg::Password => {
            if key_path.is_some() || passphrase_credential_id.is_some() || store_passphrase {
                return Err("password auth does not accept key or passphrase options".into());
            }
            if profile.username.as_deref().is_none_or(str::is_empty) {
                return Err("password auth requires --username".into());
            }
            let id = credential_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            if id.trim().is_empty() {
                return Err("credential IDs cannot be empty".into());
            }
            profile.authentication = Some(Authentication::Password {
                credential_id: id.clone(),
            });
            credential_ids_to_set.push(id);
        }
        AuthArg::PrivateKey => {
            if credential_id.is_some() {
                return Err("use --passphrase-credential-id for a private-key passphrase".into());
            }
            let key_path = key_path.ok_or("private-key auth requires --key-path")?;
            let passphrase_id = match (passphrase_credential_id, store_passphrase) {
                (Some(_), true) => {
                    return Err("choose an existing passphrase ID or --store-passphrase".into());
                }
                (Some(id), false) => Some(id),
                (None, true) => Some(uuid::Uuid::new_v4().to_string()),
                (None, false) => None,
            };
            if let Some(id) = &passphrase_id {
                if id.trim().is_empty() {
                    return Err("credential IDs cannot be empty".into());
                }
                credential_ids_to_set.push(id.clone());
            }
            profile.authentication = Some(Authentication::PrivateKey {
                key_path,
                passphrase_credential_id: passphrase_id,
            });
        }
        AuthArg::SshAgent => {
            if credential_id.is_some()
                || key_path.is_some()
                || passphrase_credential_id.is_some()
                || store_passphrase
            {
                return Err("ssh-agent auth does not accept credential or key options".into());
            }
            profile.authentication = Some(Authentication::SshAgent);
        }
        AuthArg::Anonymous => {
            if credential_id.is_some()
                || key_path.is_some()
                || passphrase_credential_id.is_some()
                || store_passphrase
            {
                return Err("anonymous auth does not accept credential or key options".into());
            }
            profile.authentication = Some(Authentication::Anonymous);
        }
    }
    Ok((profile, credential_ids_to_set))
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
    use quantaflow_core::{InMemoryCore, model::SftpBackend};

    #[test]
    fn download_accepts_recursive_directory_option() {
        let args = Args::try_parse_from([
            "quantaflow",
            "download",
            "profile-id",
            "/remote/folder",
            "/tmp/folder",
            "--recursive",
        ])
        .unwrap();
        assert!(matches!(
            args.command,
            Command::Download {
                recursive: true,
                ..
            }
        ));
    }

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
                false,
            )
            .await
            .unwrap();
        let listed = execute(&core, Command::Jobs).await.unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["id"], job.id.to_string());
    }

    #[tokio::test]
    async fn profile_create_builds_password_profile_and_reports_generated_vault_id() {
        let core = InMemoryCore::default();
        let args = Args::try_parse_from([
            "quantaflow",
            "profile",
            "create",
            "ftp-main",
            "ftp.example",
            "--protocol",
            "ftp",
            "--username",
            "deploy",
            "--auth",
            "password",
        ])
        .unwrap();
        let output = execute(&core, args.command).await.unwrap();
        let id = output["profile"]["authentication"]["credential_id"]
            .as_str()
            .unwrap();
        assert!(uuid::Uuid::parse_str(id).is_ok());
        assert_eq!(output["credential_ids_to_set"][0], id);
        let saved = core.list_profiles().await.unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            saved[0].authentication,
            Some(Authentication::Password {
                credential_id: id.into()
            })
        );
    }

    #[tokio::test]
    async fn profile_create_supports_key_passphrase_and_backend_options() {
        let core = InMemoryCore::default();
        let args = Args::try_parse_from([
            "quantaflow",
            "profile",
            "create",
            "ssh-main",
            "ssh.example",
            "--auth",
            "private-key",
            "--key-path",
            "/home/user/.ssh/id_ed25519",
            "--store-passphrase",
        ])
        .unwrap();
        let output = execute(&core, args.command).await.unwrap();
        let id = output["profile"]["authentication"]["passphrase_credential_id"]
            .as_str()
            .unwrap();
        assert!(uuid::Uuid::parse_str(id).is_ok());
        assert_eq!(output["credential_ids_to_set"][0], id);
        let saved = core.list_profiles().await.unwrap();
        assert_eq!(saved[0].sftp_backend, SftpBackend::Embedded);
    }

    #[tokio::test]
    async fn defaults_and_core_profile_validation_reject_incompatible_auth() {
        let core = InMemoryCore::default();
        let ftp_args = Args::try_parse_from([
            "quantaflow",
            "profile",
            "create",
            "ftp",
            "ftp.example",
            "--protocol",
            "ftp",
        ])
        .unwrap();
        let ftp = execute(&core, ftp_args.command).await.unwrap();
        assert_eq!(ftp["profile"]["authentication"]["kind"], "anonymous");

        let sftp_args =
            Args::try_parse_from(["quantaflow", "profile", "create", "ssh", "ssh.example"])
                .unwrap();
        let sftp = execute(&core, sftp_args.command).await.unwrap();
        assert_eq!(sftp["profile"]["authentication"]["kind"], "ssh_agent");
        assert_eq!(sftp["profile"]["sftp_backend"], "embedded");

        let ftps_args = Args::try_parse_from([
            "quantaflow",
            "profile",
            "create",
            "ftps",
            "ftps.example",
            "--protocol",
            "ftps",
        ])
        .unwrap();
        let ftps = execute(&core, ftps_args.command).await.unwrap();
        assert_eq!(ftps["profile"]["authentication"]["kind"], "anonymous");
        assert_eq!(ftps["profile"]["ftps_mode"], "auto");

        let invalid = Args::try_parse_from([
            "quantaflow",
            "profile",
            "create",
            "bad",
            "host",
            "--auth",
            "anonymous",
        ])
        .unwrap();
        assert!(execute(&core, invalid.command).await.is_err());
        assert_eq!(core.list_profiles().await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn profile_create_preserves_caller_supplied_credential_ids() {
        let core = InMemoryCore::default();
        let ftp = Args::try_parse_from([
            "quantaflow",
            "profile",
            "create",
            "ftp",
            "ftp.example",
            "--protocol",
            "ftp",
            "--username",
            "deploy",
            "--auth",
            "password",
            "--credential-id",
            "ftp-vault-id",
        ])
        .unwrap();
        let output = execute(&core, ftp.command).await.unwrap();
        assert_eq!(
            output["profile"]["authentication"]["credential_id"],
            "ftp-vault-id"
        );
        assert_eq!(output["credential_ids_to_set"][0], "ftp-vault-id");

        let ssh = Args::try_parse_from([
            "quantaflow",
            "profile",
            "create",
            "ssh",
            "ssh.example",
            "--auth",
            "private-key",
            "--key-path",
            "/keys/id",
            "--passphrase-credential-id",
            "ssh-key-vault-id",
        ])
        .unwrap();
        let output = execute(&core, ssh.command).await.unwrap();
        assert_eq!(
            output["profile"]["authentication"]["passphrase_credential_id"],
            "ssh-key-vault-id"
        );
        assert_eq!(output["credential_ids_to_set"][0], "ssh-key-vault-id");
    }

    #[tokio::test]
    async fn openssh_backend_rejects_password_and_vault_passphrases() {
        let core = InMemoryCore::default();
        for extra in [
            vec!["--auth", "password", "--username", "deploy"],
            vec![
                "--auth",
                "private-key",
                "--key-path",
                "/keys/id",
                "--store-passphrase",
            ],
            vec![
                "--auth",
                "private-key",
                "--key-path",
                "/keys/id",
                "--passphrase-credential-id",
                "vault-id",
            ],
        ] {
            let mut argv = vec![
                "quantaflow",
                "profile",
                "create",
                "ssh",
                "ssh.example",
                "--sftp-backend",
                "openssh",
            ];
            argv.extend(extra);
            let args = Args::try_parse_from(argv).unwrap();
            assert!(execute(&core, args.command).await.is_err());
        }
        assert!(core.list_profiles().await.unwrap().is_empty());
    }
}
