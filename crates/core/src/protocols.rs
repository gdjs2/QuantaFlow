//! Protocol-neutral backend contract. Concrete FTP/FTPS/SFTP implementations
//! plug in here without exposing protocol library types to the application API.

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use thiserror::Error;

use crate::model::{ConnectionProfile, Protocol, RemoteEntry, RemotePath, SftpBackend};

pub mod ftp;
pub mod sftp;
pub use sftp::{
    EmbeddedSftpBackend, OpenSshSftpBackend, SftpCredentialProvider, register_sftp_backends,
};

pub type ProtocolResult<T> = Result<T, ProtocolError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("connection failed: {0}")]
    ConnectionFailed(String),
    #[error("private key passphrase required")]
    PrivateKeyPassphraseRequired,
    #[error("authentication failed")]
    AuthenticationFailed,
    #[error("SFTP host key was rejected")]
    HostKeyRejected,
    #[error("TLS certificate validation failed: {0}")]
    TlsValidationFailed(String),
    #[error("remote operation failed: {0}")]
    RemoteFailure(String),
    #[error("local file operation failed: {0}")]
    LocalIo(String),
    #[error("operation is unsupported by this server/backend")]
    UnsupportedOperation,
    #[error("transfer cancelled")]
    Cancelled,
}

/// Selects a backend from the effective protocol and the SFTP implementation
/// choice. FTPS mode remains part of the profile and is handled by its backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BackendKey {
    pub protocol: Protocol,
    pub sftp_backend: Option<SftpBackend>,
}

impl BackendKey {
    pub fn for_profile(profile: &ConnectionProfile) -> Self {
        Self {
            protocol: profile.protocol,
            sftp_backend: (profile.protocol == Protocol::Sftp).then_some(profile.sftp_backend),
        }
    }
}

#[async_trait]
pub trait ProtocolBackend: Send + Sync {
    async fn connect(
        &self,
        profile: &ConnectionProfile,
    ) -> ProtocolResult<Box<dyn ProtocolSession>>;
}

/// A connected protocol session. Implementations own connection state and
/// translate these neutral operations to their protocol library.
#[async_trait]
pub trait ProtocolSession: Send + Sync {
    async fn list(&self, path: &RemotePath) -> ProtocolResult<Vec<RemoteEntry>>;
    async fn create_directory(&self, path: &RemotePath) -> ProtocolResult<()>;
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> ProtocolResult<()>;
    async fn delete(&self, path: &RemotePath) -> ProtocolResult<()>;
    async fn upload(&self, local_path: &Path, remote_path: &RemotePath) -> ProtocolResult<()>;
    async fn download(&self, remote_path: &RemotePath, local_path: &Path) -> ProtocolResult<()>;
    async fn upload_with_context(
        &self,
        local_path: &Path,
        remote_path: &RemotePath,
        context: &TransferContext,
    ) -> ProtocolResult<()> {
        context.check_cancelled()?;
        self.upload(local_path, remote_path).await?;
        context.report(context.total_bytes.unwrap_or(0));
        Ok(())
    }
    async fn download_with_context(
        &self,
        remote_path: &RemotePath,
        local_path: &Path,
        context: &TransferContext,
    ) -> ProtocolResult<()> {
        context.check_cancelled()?;
        self.download(remote_path, local_path).await?;
        context.report(context.total_bytes.unwrap_or(0));
        Ok(())
    }
}

#[derive(Clone)]
pub struct TransferContext {
    cancelled: Arc<AtomicBool>,
    transferred: Arc<AtomicU64>,
    total_bytes: Option<u64>,
    offset: u64,
}
impl TransferContext {
    pub(crate) fn new(total_bytes: Option<u64>) -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            transferred: Arc::new(AtomicU64::new(0)),
            total_bytes,
            offset: 0,
        }
    }
    pub(crate) fn with_offset(&self, offset: u64) -> Self {
        Self {
            cancelled: self.cancelled.clone(),
            transferred: self.transferred.clone(),
            total_bytes: self.total_bytes,
            offset,
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn check_cancelled(&self) -> ProtocolResult<()> {
        if self.is_cancelled() {
            Err(ProtocolError::Cancelled)
        } else {
            Ok(())
        }
    }
    pub fn report(&self, bytes: u64) {
        self.transferred
            .store(self.offset.saturating_add(bytes), Ordering::Release);
    }
    pub fn bytes_transferred(&self) -> u64 {
        self.transferred.load(Ordering::Acquire)
    }
    pub fn total_bytes(&self) -> Option<u64> {
        self.total_bytes
    }
}

#[derive(Default)]
pub struct BackendRegistry {
    backends: HashMap<BackendKey, Arc<dyn ProtocolBackend>>,
}

impl BackendRegistry {
    pub fn register(
        &mut self,
        key: BackendKey,
        backend: Arc<dyn ProtocolBackend>,
    ) -> Option<Arc<dyn ProtocolBackend>> {
        self.backends.insert(key, backend)
    }

    pub fn backend_for(&self, profile: &ConnectionProfile) -> Option<Arc<dyn ProtocolBackend>> {
        self.backends
            .get(&BackendKey::for_profile(profile))
            .cloned()
    }

    pub async fn connect(
        &self,
        profile: &ConnectionProfile,
    ) -> ProtocolResult<Box<dyn ProtocolSession>> {
        let key = BackendKey::for_profile(profile);
        let backend = self.backends.get(&key).ok_or_else(|| {
            ProtocolError::ConnectionFailed(format!("no backend registered for {key:?}"))
        })?;
        backend.connect(profile).await
    }
}

#[cfg(test)]
mod tests {
    use crate::model::{ConnectionProfile, FtpsMode, Protocol, SftpBackend};

    use super::BackendKey;

    #[test]
    fn backend_key_uses_sftp_implementation_only_for_sftp() {
        let mut sftp = ConnectionProfile::new("ssh", Protocol::Sftp, "example.test");
        assert_eq!(
            BackendKey::for_profile(&sftp).sftp_backend,
            Some(SftpBackend::Embedded)
        );
        sftp.sftp_backend = SftpBackend::OpenSsh;
        assert_eq!(
            BackendKey::for_profile(&sftp).sftp_backend,
            Some(SftpBackend::OpenSsh)
        );

        let ftp = ConnectionProfile::new("ftp", Protocol::Ftp, "example.test");
        assert_eq!(BackendKey::for_profile(&ftp).sftp_backend, None);
    }

    #[test]
    fn automatic_ftps_candidates_never_include_plain_ftp() {
        assert_eq!(
            FtpsMode::Auto.secure_candidates(),
            &[FtpsMode::Explicit, FtpsMode::Implicit]
        );
        assert_eq!(FtpsMode::Explicit.default_port(), 21);
        assert_eq!(FtpsMode::Implicit.default_port(), 990);
    }
}
