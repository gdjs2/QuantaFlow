//! Protocol-neutral backend contract. Concrete FTP/FTPS/SFTP implementations
//! plug in here without exposing protocol library types to the application API.

use std::{collections::HashMap, path::Path, sync::Arc};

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
