//! SFTP adapters. Embedded mode uses the pure-Rust `russh` / `russh-sftp`
//! stack and an AWS-LC crypto provider (CMake/native toolchain required at
//! build time); this avoids linking libssh2/OpenSSL and supports Linux x86_64,
//! macOS aarch64, and Windows x86_64 targets. Windows aarch64 remains a
//! cross-target validation item. OpenSSH mode requires the platform `sftp`
//! executable and delegates configuration/agent handling to it.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use russh::{
    ChannelId, client,
    keys::{self, PrivateKeyWithHashAlg, PublicKeyOrCertificate, agent::client::AgentClient},
};
use russh_sftp::{client::SftpSession, protocol::FileType};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Mutex,
};

use crate::{
    discovery::OpenSshDiscovery,
    model::{
        Authentication, ConnectionProfile, RemoteEntry, RemoteEntryKind, RemotePath, SftpBackend,
    },
    protocols::{ProtocolBackend, ProtocolError, ProtocolResult, ProtocolSession, TransferContext},
};

/// Secret lookup is deliberately injected: credential IDs in profiles are not
/// treated as plaintext passwords or passphrases.
#[async_trait]
pub trait SftpCredentialProvider: Send + Sync {
    async fn resolve_secret(&self, credential_id: &str) -> Option<String>;
}

#[derive(Clone, Default)]
pub struct EmbeddedSftpBackend {
    credentials: Option<Arc<dyn SftpCredentialProvider>>,
    known_hosts_files: Vec<PathBuf>,
    ssh_config_files: Vec<PathBuf>,
}
impl EmbeddedSftpBackend {
    pub fn new(credentials: Option<Arc<dyn SftpCredentialProvider>>) -> Self {
        Self {
            credentials,
            known_hosts_files: default_known_hosts(),
            ssh_config_files: Vec::new(),
        }
    }
    pub fn with_known_hosts_files(mut self, paths: Vec<PathBuf>) -> Self {
        self.known_hosts_files = paths;
        self
    }
    pub fn with_ssh_config_files(mut self, paths: Vec<PathBuf>) -> Self {
        self.ssh_config_files = paths;
        self
    }
}
#[derive(Clone, Default)]
pub struct OpenSshSftpBackend {
    known_hosts_file: Option<PathBuf>,
}
impl OpenSshSftpBackend {
    pub fn with_known_hosts_file(mut self, path: PathBuf) -> Self {
        self.known_hosts_file = Some(path);
        self
    }
}

pub fn register_sftp_backends(
    registry: &mut crate::protocols::BackendRegistry,
    credentials: Option<Arc<dyn SftpCredentialProvider>>,
) {
    registry.register(
        crate::protocols::BackendKey {
            protocol: crate::model::Protocol::Sftp,
            sftp_backend: Some(SftpBackend::Embedded),
        },
        Arc::new(EmbeddedSftpBackend::new(credentials.clone())),
    );
    registry.register(
        crate::protocols::BackendKey {
            protocol: crate::model::Protocol::Sftp,
            sftp_backend: Some(SftpBackend::OpenSsh),
        },
        Arc::new(OpenSshSftpBackend::default()),
    );
}

fn default_known_hosts() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        let ssh = PathBuf::from(home).join(".ssh");
        paths.push(ssh.join("known_hosts"));
        paths.push(ssh.join("known_hosts2"));
    }
    paths
}

struct HostVerifier {
    host: String,
    port: u16,
    files: Vec<PathBuf>,
    rejected: Arc<AtomicBool>,
}
impl client::Handler for HostVerifier {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = key.public_key();
        let trusted = self.files.iter().any(|path| {
            keys::known_hosts::check_known_hosts_path(&self.host, self.port, &key, path)
                .unwrap_or(false)
        });
        if !trusted {
            self.rejected.store(true, Ordering::Relaxed);
        }
        Ok(trusted)
    }
    async fn data(
        &mut self,
        _channel: ChannelId,
        _data: &[u8],
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[async_trait]
impl ProtocolBackend for EmbeddedSftpBackend {
    async fn connect(
        &self,
        profile: &ConnectionProfile,
    ) -> ProtocolResult<Box<dyn ProtocolSession>> {
        let discovered = OpenSshDiscovery
            .resolve_host(&profile.host, &self.ssh_config_files)
            .map_err(|e| ProtocolError::ConnectionFailed(e.to_string()))?;
        let host = discovered.hostname;
        let port = profile.port.or(discovered.port).unwrap_or(22);
        let user = profile
            .username
            .clone()
            .or(discovered.username)
            .or_else(|| std::env::var("USER").ok())
            .or_else(|| std::env::var("USERNAME").ok())
            .ok_or_else(|| {
                ProtocolError::ConnectionFailed("SSH username is not configured".into())
            })?;
        let rejected = Arc::new(AtomicBool::new(false));
        let verifier = HostVerifier {
            host: host.clone(),
            port,
            files: self.known_hosts_files.clone(),
            rejected: rejected.clone(),
        };
        let mut ssh = client::connect(
            Arc::new(client::Config::default()),
            (host.as_str(), port),
            verifier,
        )
        .await
        .map_err(|e| {
            if rejected.load(Ordering::Relaxed) {
                ProtocolError::HostKeyRejected
            } else {
                ProtocolError::ConnectionFailed(e.to_string())
            }
        })?;
        let credentials = self.credentials.as_ref();
        let authed = match profile.authentication.as_ref() {
            Some(Authentication::Password { credential_id }) => {
                let secret = match credentials {
                    Some(provider) => provider.resolve_secret(credential_id).await,
                    None => None,
                };
                if let Some(secret) = secret {
                    ssh.authenticate_password(user.clone(), &secret)
                        .await
                        .map_err(|_| ProtocolError::AuthenticationFailed)?
                        .success()
                } else {
                    return Err(ProtocolError::AuthenticationFailed);
                }
            }
            Some(Authentication::PrivateKey {
                key_path,
                passphrase_credential_id,
            }) => {
                let passphrase = match passphrase_credential_id {
                    Some(id) => match credentials {
                        Some(provider) => provider.resolve_secret(id).await,
                        None => None,
                    },
                    None => None,
                };
                let key = load_private_key(key_path, passphrase.as_deref())?;
                let hash = ssh
                    .best_supported_rsa_hash()
                    .await
                    .map_err(|_| ProtocolError::AuthenticationFailed)?
                    .flatten();
                ssh.authenticate_publickey(
                    user.clone(),
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                )
                .await
                .map_err(|_| ProtocolError::AuthenticationFailed)?
                .success()
            }
            Some(Authentication::Anonymous) => return Err(ProtocolError::AuthenticationFailed),
            Some(Authentication::SshAgent) => authenticate_agent(&mut ssh, user.clone()).await?,
            None => {
                let mut authenticated = false;
                for key_path in &discovered.identity_files {
                    let Ok(key) = keys::load_secret_key(key_path, None) else {
                        continue;
                    };
                    let hash = ssh
                        .best_supported_rsa_hash()
                        .await
                        .map_err(|_| ProtocolError::AuthenticationFailed)?
                        .flatten();
                    let result = ssh
                        .authenticate_publickey(
                            user.clone(),
                            PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                        )
                        .await
                        .map_err(|_| ProtocolError::AuthenticationFailed)?;
                    if result.success() {
                        authenticated = true;
                        break;
                    }
                }
                if !authenticated {
                    authenticated = authenticate_agent(&mut ssh, user.clone()).await?;
                }
                authenticated
            }
        };
        if !authed {
            return Err(ProtocolError::AuthenticationFailed);
        }
        let channel = ssh
            .channel_open_session()
            .await
            .map_err(|e| ProtocolError::ConnectionFailed(e.to_string()))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| ProtocolError::ConnectionFailed(e.to_string()))?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| ProtocolError::ConnectionFailed(e.to_string()))?;
        Ok(Box::new(EmbeddedSession {
            sftp: Mutex::new(sftp),
        }))
    }
}

fn load_private_key(key_path: &Path, passphrase: Option<&str>) -> ProtocolResult<keys::PrivateKey> {
    keys::load_secret_key(key_path, passphrase).map_err(|error| match error {
        keys::Error::KeyIsEncrypted | keys::Error::SshKey(keys::ssh_key::Error::Crypto) => {
            ProtocolError::PrivateKeyPassphraseRequired
        }
        _ => ProtocolError::AuthenticationFailed,
    })
}

async fn authenticate_agent(
    ssh: &mut client::Handle<HostVerifier>,
    user: String,
) -> ProtocolResult<bool> {
    #[cfg(unix)]
    let mut agent = AgentClient::connect_env()
        .await
        .map_err(|_| ProtocolError::AuthenticationFailed)?;
    #[cfg(windows)]
    let mut agent = if let Some(path) = std::env::var_os("SSH_AUTH_SOCK") {
        AgentClient::connect_named_pipe(path)
            .await
            .map_err(|_| ProtocolError::AuthenticationFailed)?
            .dynamic()
    } else {
        AgentClient::connect_pageant()
            .await
            .map_err(|_| ProtocolError::AuthenticationFailed)?
            .dynamic()
    };
    #[cfg(not(any(unix, windows)))]
    return Err(ProtocolError::AuthenticationFailed);
    #[allow(unreachable_code)]
    {
        let identities = agent
            .request_identities()
            .await
            .map_err(|_| ProtocolError::AuthenticationFailed)?;
        for identity in identities {
            let public_key = identity.public_key().into_owned();
            let result = ssh
                .authenticate_publickey_with(user.clone(), public_key, None, &mut agent)
                .await
                .map_err(|_| ProtocolError::AuthenticationFailed)?;
            if result.success() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

struct EmbeddedSession {
    sftp: Mutex<SftpSession>,
}
#[async_trait]
impl ProtocolSession for EmbeddedSession {
    async fn list(&self, path: &RemotePath) -> ProtocolResult<Vec<RemoteEntry>> {
        let sftp = self.sftp.lock().await;
        let entries = sftp.read_dir(path.as_str()).await.map_err(remote)?;
        let mut result = Vec::new();
        for entry in entries {
            let name = entry.file_name().to_string();
            let metadata = entry.metadata();
            let kind = match entry.file_type() {
                FileType::Dir => RemoteEntryKind::Directory,
                FileType::File => RemoteEntryKind::File,
                FileType::Symlink => RemoteEntryKind::Symlink,
                _ => RemoteEntryKind::Other,
            };
            let path = entry.path().to_string();
            result.push(RemoteEntry {
                name,
                path: RemotePath::new(path),
                kind,
                size_bytes: metadata.size,
                modified_unix_seconds: metadata.mtime.map(i64::from),
                permissions: metadata.permissions,
            });
        }
        Ok(result)
    }
    async fn create_directory(&self, path: &RemotePath) -> ProtocolResult<()> {
        self.sftp
            .lock()
            .await
            .create_dir(path.as_str())
            .await
            .map_err(remote)
    }
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> ProtocolResult<()> {
        self.sftp
            .lock()
            .await
            .rename(from.as_str(), to.as_str())
            .await
            .map_err(remote)
    }
    async fn delete(&self, path: &RemotePath) -> ProtocolResult<()> {
        let sftp = self.sftp.lock().await;
        if sftp.remove_file(path.as_str()).await.is_ok() {
            Ok(())
        } else {
            sftp.remove_dir(path.as_str()).await.map_err(remote)
        }
    }
    async fn upload(&self, local_path: &Path, remote_path: &RemotePath) -> ProtocolResult<()> {
        let mut input = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        let mut output = self
            .sftp
            .lock()
            .await
            .create(remote_path.as_str())
            .await
            .map_err(remote)?;
        tokio::io::copy(&mut input, &mut output)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        output.shutdown().await.map_err(remote)
    }
    async fn download(&self, remote_path: &RemotePath, local_path: &Path) -> ProtocolResult<()> {
        let mut input = self
            .sftp
            .lock()
            .await
            .open(remote_path.as_str())
            .await
            .map_err(remote)?;
        let mut output = tokio::fs::File::create(local_path)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        tokio::io::copy(&mut input, &mut output)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        output
            .flush()
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))
    }
    async fn upload_with_context(
        &self,
        local_path: &Path,
        remote_path: &RemotePath,
        context: &TransferContext,
    ) -> ProtocolResult<()> {
        let mut input = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        let mut output = self
            .sftp
            .lock()
            .await
            .create(remote_path.as_str())
            .await
            .map_err(remote)?;
        let mut buf = vec![0; 64 * 1024];
        let mut total = 0;
        loop {
            context.check_cancelled()?;
            let n = input
                .read(&mut buf)
                .await
                .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n]).await.map_err(remote)?;
            total += n as u64;
            context.report(total);
        }
        output.shutdown().await.map_err(remote)
    }
    async fn download_with_context(
        &self,
        remote_path: &RemotePath,
        local_path: &Path,
        context: &TransferContext,
    ) -> ProtocolResult<()> {
        let mut input = self
            .sftp
            .lock()
            .await
            .open(remote_path.as_str())
            .await
            .map_err(remote)?;
        let mut output = tokio::fs::File::create(local_path)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        let mut buf = vec![0; 64 * 1024];
        let mut total = 0;
        loop {
            context.check_cancelled()?;
            let n = input
                .read(&mut buf)
                .await
                .map_err(|e| ProtocolError::RemoteFailure(e.to_string()))?;
            if n == 0 {
                break;
            }
            output
                .write_all(&buf[..n])
                .await
                .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
            total += n as u64;
            context.report(total);
        }
        output
            .flush()
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))
    }
}
fn remote(error: impl std::fmt::Display) -> ProtocolError {
    ProtocolError::RemoteFailure(error.to_string())
}

#[async_trait]
impl ProtocolBackend for OpenSshSftpBackend {
    async fn connect(
        &self,
        profile: &ConnectionProfile,
    ) -> ProtocolResult<Box<dyn ProtocolSession>> {
        if profile
            .authentication
            .as_ref()
            .is_some_and(|auth| matches!(auth, Authentication::Password { .. }))
        {
            return Err(ProtocolError::UnsupportedOperation);
        }
        if profile.authentication.as_ref().is_some_and(|auth| {
            matches!(auth, Authentication::Anonymous)
                || matches!(
                    auth,
                    Authentication::PrivateKey {
                        passphrase_credential_id: Some(_),
                        ..
                    }
                )
        }) {
            return Err(ProtocolError::UnsupportedOperation);
        }
        Ok(Box::new(OpenSshSession {
            profile: profile.clone(),
            known_hosts_file: self.known_hosts_file.clone(),
        }))
    }
}
struct OpenSshSession {
    profile: ConnectionProfile,
    known_hosts_file: Option<PathBuf>,
}
impl OpenSshSession {
    async fn run(&self, operation: String) -> ProtocolResult<String> {
        let mut command = Command::new("sftp");
        command
            .arg("-q")
            .arg("-b")
            .arg("-")
            .kill_on_drop(true)
            .arg("-oBatchMode=yes")
            .arg("-oStrictHostKeyChecking=yes");
        if let Some(path) = &self.known_hosts_file {
            command.arg(format!("-oUserKnownHostsFile={}", path.display()));
        }
        if let Some(Authentication::PrivateKey { key_path, .. }) = &self.profile.authentication {
            command.arg("-oIdentitiesOnly=yes").arg("-i").arg(key_path);
        }
        if let Some(port) = self.profile.port {
            command.arg("-P").arg(port.to_string());
        }
        let destination = if let Some(user) = &self.profile.username {
            format!("{user}@{}", self.profile.host)
        } else {
            self.profile.host.clone()
        };
        command
            .arg(destination)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().map_err(|e| {
            ProtocolError::ConnectionFailed(format!("could not start OpenSSH sftp: {e}"))
        })?;
        child
            .stdin
            .take()
            .ok_or_else(|| {
                ProtocolError::ConnectionFailed("could not open sftp batch input".into())
            })?
            .write_all(operation.as_bytes())
            .await
            .map_err(|e| ProtocolError::ConnectionFailed(e.to_string()))?;
        let output = child
            .wait_with_output()
            .await
            .map_err(|e| ProtocolError::ConnectionFailed(e.to_string()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("Host key verification failed")
                || stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
            {
                return Err(ProtocolError::HostKeyRejected);
            }
            return Err(ProtocolError::RemoteFailure(stderr.trim().to_owned()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}
fn quote_sftp(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}
#[async_trait]
impl ProtocolSession for OpenSshSession {
    async fn list(&self, path: &RemotePath) -> ProtocolResult<Vec<RemoteEntry>> {
        let output = self
            .run(format!("ls -1 {}\n", quote_sftp(path.as_str())))
            .await?;
        Ok(output
            .lines()
            .map(str::trim)
            .filter(|name| {
                !name.is_empty()
                    && !name.starts_with("sftp> ")
                    && !name.starts_with("Connected to ")
            })
            .map(|remote_name| {
                let name = remote_name
                    .rsplit('/')
                    .next()
                    .unwrap_or(remote_name)
                    .to_owned();
                let entry_path = if remote_name.starts_with('/') {
                    remote_name.to_owned()
                } else {
                    format!("{}/{}", path.as_str().trim_end_matches('/'), remote_name)
                };
                RemoteEntry {
                    name,
                    path: RemotePath::new(entry_path),
                    kind: RemoteEntryKind::Other,
                    size_bytes: None,
                    modified_unix_seconds: None,
                    permissions: None,
                }
            })
            .collect())
    }
    async fn create_directory(&self, path: &RemotePath) -> ProtocolResult<()> {
        self.run(format!("mkdir {}\n", quote_sftp(path.as_str())))
            .await
            .map(|_| ())
    }
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> ProtocolResult<()> {
        self.run(format!(
            "rename {} {}\n",
            quote_sftp(from.as_str()),
            quote_sftp(to.as_str())
        ))
        .await
        .map(|_| ())
    }
    async fn delete(&self, path: &RemotePath) -> ProtocolResult<()> {
        match self
            .run(format!("rm {}\n", quote_sftp(path.as_str())))
            .await
        {
            Ok(_) => Ok(()),
            Err(_) => self
                .run(format!("rmdir {}\n", quote_sftp(path.as_str())))
                .await
                .map(|_| ()),
        }
    }
    async fn upload(&self, local_path: &Path, remote_path: &RemotePath) -> ProtocolResult<()> {
        self.run(format!(
            "put {} {}\n",
            quote_sftp(&local_path.to_string_lossy()),
            quote_sftp(remote_path.as_str())
        ))
        .await
        .map(|_| ())
    }
    async fn download(&self, remote_path: &RemotePath, local_path: &Path) -> ProtocolResult<()> {
        self.run(format!(
            "get {} {}\n",
            quote_sftp(remote_path.as_str()),
            quote_sftp(&local_path.to_string_lossy())
        ))
        .await
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_quoting_escapes_sftp_metacharacters() {
        assert_eq!(quote_sftp("a b\"c\\d"), "\"a b\\\"c\\\\d\"");
    }

    #[cfg(unix)]
    #[test]
    fn encrypted_private_key_requests_and_accepts_a_passphrase() {
        let temp = tempfile::tempdir().unwrap();
        let key_path = temp.path().join("encrypted_key");
        let generated = std::process::Command::new("ssh-keygen")
            .args([
                "-q",
                "-t",
                "ed25519",
                "-N",
                "correct horse battery staple",
                "-f",
            ])
            .arg(&key_path)
            .status();
        let Ok(status) = generated else { return };
        if !status.success() {
            return;
        }

        assert!(matches!(
            load_private_key(&key_path, None),
            Err(ProtocolError::PrivateKeyPassphraseRequired)
        ));
        assert!(matches!(
            load_private_key(&key_path, Some("incorrect")),
            Err(ProtocolError::PrivateKeyPassphraseRequired)
        ));
        assert!(load_private_key(&key_path, Some("correct horse battery staple")).is_ok());
    }
}

#[cfg(all(test, unix))]
mod integration_tests {
    use super::*;
    use crate::model::{Protocol, RemotePath};
    use std::{process::Stdio, time::Duration};
    use tokio::{net::TcpStream, process::Command as TokioCommand};

    fn generate_key(path: &Path) -> bool {
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", ""])
            .arg("-f")
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }

    #[tokio::test]
    async fn localhost_sshd_supports_sftp_operations_and_rejects_unknown_hosts() {
        if !Path::new("/usr/sbin/sshd").exists()
            || !Command::new("ssh-keygen").arg("-V").output().await.is_ok()
        {
            eprintln!("sshd/ssh-keygen unavailable; skipping local SFTP integration test");
            return;
        }
        let Ok(listener) = tokio::net::TcpListener::bind("127.0.0.1:0").await else {
            return;
        };
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let temp = tempfile::tempdir().unwrap();
        let host_key = temp.path().join("host_key");
        let user_key = temp.path().join("user_key");
        if !generate_key(&host_key) || !generate_key(&user_key) {
            return;
        }
        let public_key = std::process::Command::new("ssh-keygen")
            .arg("-y")
            .arg("-f")
            .arg(&host_key)
            .output()
            .unwrap();
        let host_key_line = String::from_utf8(public_key.stdout).unwrap();
        let known_hosts = temp.path().join("known_hosts");
        std::fs::write(&known_hosts, format!("[127.0.0.1]:{port} {host_key_line}")).unwrap();
        let user_public = std::fs::read_to_string(user_key.with_extension("pub")).unwrap();
        let authorized_keys = temp.path().join("authorized_keys");
        std::fs::write(&authorized_keys, user_public).unwrap();
        let config = temp.path().join("sshd_config");
        std::fs::write(&config, format!("Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile {}\nAuthorizedKeysFile {}\nStrictModes no\nUsePAM no\nPasswordAuthentication no\nPubkeyAuthentication yes\nPermitRootLogin yes\nSubsystem sftp internal-sftp\nLogLevel QUIET\n", host_key.display(), temp.path().join("sshd.pid").display(), authorized_keys.display())).unwrap();
        let mut server = match TokioCommand::new("/usr/sbin/sshd")
            .args(["-D", "-f"])
            .arg(&config)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(server) => server,
            Err(_) => return,
        };
        let mut ready = false;
        for _ in 0..60 {
            if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if !ready {
            let _ = server.kill().await;
            return;
        }

        let mut profile = ConnectionProfile::new("local integration", Protocol::Sftp, "127.0.0.1");
        profile.port = Some(port);
        profile.username = Some(
            std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap(),
        );
        profile.authentication = Some(Authentication::PrivateKey {
            key_path: user_key,
            passphrase_credential_id: None,
        });
        let backend =
            EmbeddedSftpBackend::new(None).with_known_hosts_files(vec![known_hosts.clone()]);
        let session = backend
            .connect(&profile)
            .await
            .expect("trusted local SSH connection");
        let root = temp.path().join("remote");
        let dir = RemotePath::new(root.to_string_lossy().to_string());
        session.create_directory(&dir).await.unwrap();
        let local_upload = temp.path().join("input.txt");
        std::fs::write(&local_upload, b"sftp roundtrip").unwrap();
        let remote_file = RemotePath::new(format!("{}/input.txt", dir.as_str()));
        session.upload(&local_upload, &remote_file).await.unwrap();
        assert_eq!(session.list(&dir).await.unwrap().len(), 1);
        let renamed = RemotePath::new(format!("{}/renamed.txt", dir.as_str()));
        session.rename(&remote_file, &renamed).await.unwrap();
        let local_download = temp.path().join("download.txt");
        session.download(&renamed, &local_download).await.unwrap();
        assert_eq!(std::fs::read(local_download).unwrap(), b"sftp roundtrip");
        session.delete(&renamed).await.unwrap();
        session.delete(&dir).await.unwrap();

        let mut openssh_profile = profile.clone();
        openssh_profile.authentication = Some(Authentication::PrivateKey {
            key_path: temp.path().join("user_key"),
            passphrase_credential_id: None,
        });
        let openssh = OpenSshSftpBackend::default().with_known_hosts_file(known_hosts.clone());
        let openssh_session = openssh.connect(&openssh_profile).await.unwrap();
        let openssh_dir = RemotePath::new(
            temp.path()
                .join("openssh_remote")
                .to_string_lossy()
                .to_string(),
        );
        openssh_session
            .create_directory(&openssh_dir)
            .await
            .unwrap();
        openssh_session
            .upload(
                &local_upload,
                &RemotePath::new(format!("{}/input.txt", openssh_dir.as_str())),
            )
            .await
            .unwrap();
        let openssh_entries = openssh_session.list(&openssh_dir).await.unwrap();
        assert!(
            openssh_entries
                .iter()
                .any(|entry| entry.name == "input.txt"),
            "unexpected OpenSSH directory listing: {openssh_entries:?}"
        );
        openssh_session
            .delete(&RemotePath::new(format!(
                "{}/input.txt",
                openssh_dir.as_str()
            )))
            .await
            .unwrap();
        openssh_session.delete(&openssh_dir).await.unwrap();

        let untrusted = EmbeddedSftpBackend::new(None)
            .with_known_hosts_files(vec![temp.path().join("empty_known_hosts")]);
        assert!(matches!(
            untrusted.connect(&profile).await,
            Err(ProtocolError::HostKeyRejected)
        ));
        let _ = server.kill().await;
    }
}
