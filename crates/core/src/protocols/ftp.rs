//! FTP and FTPS backend implemented with `suppaftp`.
//!
//! FTPS uses the operating system's trusted certificate roots through
//! `rustls-native-certs`; certificate and hostname verification are never
//! disabled. A session serializes operations because FTP has one control
//! connection and supports only one data transfer at a time.

use std::{net::SocketAddr, path::Path, sync::Arc, time::UNIX_EPOCH};

use async_trait::async_trait;
use suppaftp::{
    FtpError,
    list::{File, FileType, ListParser},
    tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream},
};
use tokio::{
    fs::File as TokioFile,
    io::{AsyncReadExt, AsyncWriteExt},
    sync::Mutex,
};

use crate::model::{
    Authentication, ConnectionProfile, FtpsMode, Protocol, RemoteEntry, RemoteEntryKind, RemotePath,
};

use super::{ProtocolBackend, ProtocolError, ProtocolResult, ProtocolSession, TransferContext};

/// Resolves opaque profile credential IDs without requiring the protocol
/// backend to know how credentials are stored by the application.
#[async_trait]
pub trait FtpCredentialProvider: Send + Sync {
    async fn password(&self, credential_id: &str) -> ProtocolResult<String>;
}

/// FTP and FTPS backend. Supply the application's credential store for
/// password-authenticated profiles; anonymous profiles need no provider call.
pub struct FtpBackend {
    credentials: Arc<dyn FtpCredentialProvider>,
}

struct NoCredentials;

#[async_trait]
impl FtpCredentialProvider for NoCredentials {
    async fn password(&self, _credential_id: &str) -> ProtocolResult<String> {
        Err(ProtocolError::AuthenticationFailed)
    }
}

impl Default for FtpBackend {
    fn default() -> Self {
        Self {
            credentials: Arc::new(NoCredentials),
        }
    }
}

impl FtpBackend {
    /// Construct an FTP backend that can connect to anonymous profiles. A
    /// password provider should be injected when profiles use stored secrets.
    pub fn new(credentials: Arc<dyn FtpCredentialProvider>) -> Self {
        Self { credentials }
    }
}

#[async_trait]
impl ProtocolBackend for FtpBackend {
    async fn connect(
        &self,
        profile: &ConnectionProfile,
    ) -> ProtocolResult<Box<dyn ProtocolSession>> {
        if !matches!(profile.protocol, Protocol::Ftp | Protocol::Ftps) {
            return Err(ProtocolError::UnsupportedOperation);
        }

        let mut stream = match profile.protocol {
            Protocol::Ftp => connect_plain(profile).await?,
            Protocol::Ftps => connect_ftps(profile).await?,
            Protocol::Sftp => unreachable!("protocol checked above"),
        };

        let (username, password) = match profile.authentication.as_ref() {
            Some(Authentication::Password { credential_id }) => (
                profile
                    .username
                    .as_deref()
                    .filter(|username| !username.is_empty())
                    .ok_or(ProtocolError::AuthenticationFailed)?
                    .to_owned(),
                self.credentials.password(credential_id).await?,
            ),
            Some(Authentication::Anonymous) | None => (
                profile
                    .username
                    .as_deref()
                    .unwrap_or("anonymous")
                    .to_owned(),
                "anonymous@".to_owned(),
            ),
            Some(Authentication::PrivateKey { .. } | Authentication::SshAgent) => {
                return Err(ProtocolError::UnsupportedOperation);
            }
        };

        stream
            .login(&username, &password)
            .await
            .map_err(map_ftp_error)?;
        // Avoid retaining the password in the returned session state.
        drop(password);
        Ok(Box::new(FtpSession {
            stream: Mutex::new(stream),
        }))
    }
}

type FtpStream = AsyncRustlsFtpStream;

async fn connect_plain(profile: &ConnectionProfile) -> ProtocolResult<FtpStream> {
    let address = server_address(&profile.host, profile.port.unwrap_or(21))?;
    let mut stream = FtpStream::connect(address).await.map_err(map_ftp_error)?;
    configure_passive_mode(&mut stream);
    Ok(stream)
}

async fn connect_ftps(profile: &ConnectionProfile) -> ProtocolResult<FtpStream> {
    let candidates = ftps_candidates(profile);
    let mut last_error = None;
    for (mode, port) in candidates {
        match connect_secure_mode(&profile.host, port, mode).await {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        ProtocolError::ConnectionFailed("no secure FTPS mode was selected".to_owned())
    }))
}

async fn connect_secure_mode(host: &str, port: u16, mode: FtpsMode) -> ProtocolResult<FtpStream> {
    let address = server_address(host, port)?;
    let connector = tls_connector()?;
    let mut stream = match mode {
        FtpsMode::Explicit => {
            let stream = FtpStream::connect(address).await.map_err(map_ftp_error)?;
            stream
                .into_secure(connector, host)
                .await
                .map_err(map_ftp_error)?
        }
        FtpsMode::Implicit =>
        {
            #[allow(deprecated)]
            FtpStream::connect_secure_implicit(address, connector, host)
                .await
                .map_err(map_ftp_error)?
        }
        FtpsMode::Auto => return Err(ProtocolError::UnsupportedOperation),
    };
    configure_passive_mode(&mut stream);
    Ok(stream)
}

fn tls_connector() -> ProtocolResult<AsyncRustlsConnector> {
    let certs = rustls_native_certs::load_native_certs();
    let mut roots = suppaftp::rustls::RootCertStore::empty();
    let (added, rejected) = roots.add_parsable_certificates(certs.certs);
    if roots.is_empty() {
        let detail = if certs.errors.is_empty() {
            format!("no usable system trust roots (rejected {rejected} certificates)")
        } else {
            format!("could not load system trust roots: {}", certs.errors[0])
        };
        return Err(ProtocolError::TlsValidationFailed(detail));
    }
    if added == 0 {
        return Err(ProtocolError::TlsValidationFailed(format!(
            "no usable system trust roots (rejected {rejected} certificates)"
        )));
    }

    let config = suppaftp::rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = suppaftp::tokio_rustls::TlsConnector::from(Arc::new(config));
    Ok(AsyncRustlsConnector::from(connector))
}

fn server_address(host: &str, port: u16) -> ProtocolResult<SocketAddr> {
    use std::net::ToSocketAddrs;

    (host, port)
        .to_socket_addrs()
        .map_err(|error| ProtocolError::ConnectionFailed(error.to_string()))?
        .next()
        .ok_or_else(|| ProtocolError::ConnectionFailed("host resolved to no addresses".into()))
}

fn configure_passive_mode(stream: &mut FtpStream) {
    // FTP servers behind NAT often advertise an unroutable private IP in PASV
    // responses. Use the control connection's peer address while preserving
    // the advertised port. EPSV remains available inside suppaftp as well.
    stream.set_passive_nat_workaround(true);
}

fn ftps_candidates(profile: &ConnectionProfile) -> Vec<(FtpsMode, u16)> {
    profile
        .ftps_mode
        .secure_candidates()
        .iter()
        .copied()
        .map(|mode| (mode, profile.port.unwrap_or_else(|| mode.default_port())))
        .collect()
}

struct FtpSession {
    stream: Mutex<FtpStream>,
}

#[async_trait]
impl ProtocolSession for FtpSession {
    async fn list(&self, path: &RemotePath) -> ProtocolResult<Vec<RemoteEntry>> {
        let mut stream = self.stream.lock().await;
        let lines = match stream.mlsd(Some(path.as_str())).await {
            Ok(lines) => lines,
            Err(FtpError::UnexpectedResponse(response))
                if matches!(response.status.code(), 500 | 501 | 502 | 504) =>
            {
                stream
                    .list(Some(path.as_str()))
                    .await
                    .map_err(map_ftp_error)?
            }
            Err(error) => return Err(map_ftp_error(error)),
        };

        Ok(lines
            .iter()
            .filter_map(|line| parse_listing_line(line, path))
            .collect())
    }

    async fn create_directory(&self, path: &RemotePath) -> ProtocolResult<()> {
        self.stream
            .lock()
            .await
            .mkdir(path.as_str())
            .await
            .map_err(map_ftp_error)
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> ProtocolResult<()> {
        self.stream
            .lock()
            .await
            .rename(from.as_str(), to.as_str())
            .await
            .map_err(map_ftp_error)
    }

    async fn delete(&self, path: &RemotePath) -> ProtocolResult<()> {
        let mut stream = self.stream.lock().await;
        match stream.rm(path.as_str()).await {
            Ok(()) => Ok(()),
            Err(file_error) => match stream.rmdir(path.as_str()).await {
                Ok(()) => Ok(()),
                Err(_) => Err(map_ftp_error(file_error)),
            },
        }
    }

    async fn upload(&self, local_path: &Path, remote_path: &RemotePath) -> ProtocolResult<()> {
        let mut file = TokioFile::open(local_path)
            .await
            .map_err(|error| ProtocolError::LocalIo(error.to_string()))?;
        let mut stream = self.stream.lock().await;
        stream
            .put_file(remote_path.as_str(), &mut file)
            .await
            .map_err(map_ftp_error)?;
        Ok(())
    }

    async fn download(&self, remote_path: &RemotePath, local_path: &Path) -> ProtocolResult<()> {
        let mut file = TokioFile::create(local_path)
            .await
            .map_err(|error| ProtocolError::LocalIo(error.to_string()))?;
        let mut stream = self.stream.lock().await;
        let mut data = stream
            .retr_as_stream(remote_path.as_str())
            .await
            .map_err(map_ftp_error)?;
        let copy_result = tokio::io::copy(&mut data, &mut file).await;
        stream
            .finalize_retr_stream(data)
            .await
            .map_err(map_ftp_error)?;
        copy_result.map_err(|error| ProtocolError::LocalIo(error.to_string()))?;
        file.flush()
            .await
            .map_err(|error| ProtocolError::LocalIo(error.to_string()))?;
        Ok(())
    }

    async fn upload_with_context(
        &self,
        local_path: &Path,
        remote_path: &RemotePath,
        context: &TransferContext,
    ) -> ProtocolResult<()> {
        let mut file = TokioFile::open(local_path)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        let mut stream = self.stream.lock().await;
        let mut data = stream
            .put_with_stream(remote_path.as_str())
            .await
            .map_err(map_ftp_error)?;
        let mut buf = vec![0; 64 * 1024];
        let mut total = 0;
        let result = loop {
            context.check_cancelled()?;
            let n = file
                .read(&mut buf)
                .await
                .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
            if n == 0 {
                break Ok(());
            }
            data.write_all(&buf[..n])
                .await
                .map_err(|e| ProtocolError::RemoteFailure(e.to_string()))?;
            total += n as u64;
            context.report(total);
        };
        let finalized = stream
            .finalize_put_stream(data)
            .await
            .map_err(map_ftp_error);
        result?;
        finalized
    }

    async fn download_with_context(
        &self,
        remote_path: &RemotePath,
        local_path: &Path,
        context: &TransferContext,
    ) -> ProtocolResult<()> {
        let mut file = TokioFile::create(local_path)
            .await
            .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
        let mut stream = self.stream.lock().await;
        let mut data = stream
            .retr_as_stream(remote_path.as_str())
            .await
            .map_err(map_ftp_error)?;
        let mut buf = vec![0; 64 * 1024];
        let mut total = 0;
        let result: ProtocolResult<()> = async {
            loop {
                context.check_cancelled()?;
                let n = data
                    .read(&mut buf)
                    .await
                    .map_err(|e| ProtocolError::RemoteFailure(e.to_string()))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n])
                    .await
                    .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
                total += n as u64;
                context.report(total);
            }
            file.flush()
                .await
                .map_err(|e| ProtocolError::LocalIo(e.to_string()))?;
            Ok(())
        }
        .await;
        let finalized = stream
            .finalize_retr_stream(data)
            .await
            .map_err(map_ftp_error);
        result?;
        finalized
    }
}

fn parse_listing_line(line: &str, parent: &RemotePath) -> Option<RemoteEntry> {
    let entry = ListParser::parse_mlsd(line)
        .or_else(|_| ListParser::parse_posix(line))
        .or_else(|_| ListParser::parse_dos(line))
        .ok()?;
    let name = entry.name().to_owned();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let path = join_remote_path(parent.as_str(), &name);
    let modified_unix_seconds = entry
        .modified()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs() as i64);
    let permissions = permissions(&entry);
    Some(RemoteEntry {
        name,
        path: RemotePath::new(path),
        kind: match entry.file_type() {
            FileType::Directory => RemoteEntryKind::Directory,
            FileType::Symlink(_) => RemoteEntryKind::Symlink,
            FileType::File => RemoteEntryKind::File,
        },
        size_bytes: Some(entry.size() as u64),
        modified_unix_seconds,
        permissions,
    })
}

fn permissions(entry: &File) -> Option<u32> {
    // The public File API exposes permission predicates, not the raw octal
    // mask. Preserve the conventional rwx bits when all three classes parse.
    let bits = |read, write, execute| {
        (if read { 4 } else { 0 }) | (if write { 2 } else { 0 }) | (if execute { 1 } else { 0 })
    };
    use suppaftp::list::PosixPexQuery::{Group, Others, Owner};
    Some(
        (bits(
            entry.can_read(Owner),
            entry.can_write(Owner),
            entry.can_execute(Owner),
        ) << 6)
            | (bits(
                entry.can_read(Group),
                entry.can_write(Group),
                entry.can_execute(Group),
            ) << 3)
            | bits(
                entry.can_read(Others),
                entry.can_write(Others),
                entry.can_execute(Others),
            ),
    )
}

fn join_remote_path(parent: &str, name: &str) -> String {
    let parent = parent.trim_end_matches('/');
    if parent.is_empty() {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn map_ftp_error(error: FtpError) -> ProtocolError {
    match error {
        FtpError::ConnectionError(error) => ProtocolError::ConnectionFailed(error.to_string()),
        FtpError::SecureError(error) => ProtocolError::TlsValidationFailed(error),
        FtpError::UnexpectedResponse(response) if matches!(response.status.code(), 530 | 532) => {
            ProtocolError::AuthenticationFailed
        }
        FtpError::UnexpectedResponse(response) => {
            ProtocolError::RemoteFailure(response.to_string())
        }
        FtpError::InvalidAddress(error) => ProtocolError::ConnectionFailed(error.to_string()),
        other => ProtocolError::RemoteFailure(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use crate::model::{ConnectionProfile, FtpsMode, Protocol};

    use super::{ftps_candidates, join_remote_path};

    #[test]
    fn auto_mode_uses_both_secure_ports_and_never_plain_ftp() {
        let profile = ConnectionProfile::new("auto", Protocol::Ftps, "example.test");
        assert_eq!(
            ftps_candidates(&profile),
            vec![(FtpsMode::Explicit, 21), (FtpsMode::Implicit, 990)]
        );
    }

    #[test]
    fn explicit_and_implicit_modes_only_select_the_configured_security_mode() {
        let mut profile = ConnectionProfile::new("explicit", Protocol::Ftps, "example.test");
        profile.ftps_mode = FtpsMode::Explicit;
        assert_eq!(ftps_candidates(&profile), vec![(FtpsMode::Explicit, 21)]);
        profile.ftps_mode = FtpsMode::Implicit;
        assert_eq!(ftps_candidates(&profile), vec![(FtpsMode::Implicit, 990)]);
    }

    #[test]
    fn manually_configured_port_is_used_for_each_secure_probe() {
        let mut profile = ConnectionProfile::new("auto", Protocol::Ftps, "example.test");
        profile.port = Some(2121);
        assert_eq!(
            ftps_candidates(&profile),
            vec![(FtpsMode::Explicit, 2121), (FtpsMode::Implicit, 2121)]
        );
    }

    #[test]
    fn remote_path_join_handles_root_and_trailing_slashes() {
        assert_eq!(join_remote_path("/", "file.txt"), "/file.txt");
        assert_eq!(
            join_remote_path("/home/user/", "file.txt"),
            "/home/user/file.txt"
        );
    }
}
