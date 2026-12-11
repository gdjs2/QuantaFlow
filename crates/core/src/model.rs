use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type ProfileId = Uuid;
pub type JobId = Uuid;

/// A protocol choice is explicit: plain FTP is never a fallback from FTPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Sftp,
    Ftp,
    Ftps,
}

impl Protocol {
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Sftp => 22,
            Self::Ftp | Self::Ftps => 21,
        }
    }
}

/// Embedded SSH is the default. OpenSSH is an explicit advanced backend choice.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SftpBackend {
    #[default]
    Embedded,
    OpenSsh,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FtpsMode {
    /// Probe explicit and implicit FTPS only. Never try plaintext FTP.
    #[default]
    Auto,
    Explicit,
    Implicit,
}

impl FtpsMode {
    /// Modes eligible for automatic FTPS detection. Plain FTP is deliberately
    /// not expressible here and must be selected as `Protocol::Ftp` explicitly.
    pub const fn secure_candidates(self) -> &'static [Self] {
        const EXPLICIT_ONLY: &[FtpsMode] = &[FtpsMode::Explicit];
        const IMPLICIT_ONLY: &[FtpsMode] = &[FtpsMode::Implicit];
        const AUTO: &[FtpsMode] = &[FtpsMode::Explicit, FtpsMode::Implicit];
        match self {
            Self::Auto => AUTO,
            Self::Explicit => EXPLICIT_ONLY,
            Self::Implicit => IMPLICIT_ONLY,
        }
    }

    pub const fn default_port(self) -> u16 {
        match self {
            Self::Implicit => 990,
            Self::Auto | Self::Explicit => 21,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Authentication {
    Password {
        credential_id: String,
    },
    PrivateKey {
        key_path: PathBuf,
        passphrase_credential_id: Option<String>,
    },
    SshAgent,
    Anonymous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: ProfileId,
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    /// `None` selects the protocol's conventional port.
    pub port: Option<u16>,
    pub username: Option<String>,
    pub authentication: Option<Authentication>,
    pub sftp_backend: SftpBackend,
    /// Consulted only for `Protocol::Ftps`; `Auto` cannot resolve to FTP.
    pub ftps_mode: FtpsMode,
    pub initial_remote_directory: Option<RemotePath>,
}

impl ConnectionProfile {
    pub fn new(name: impl Into<String>, protocol: Protocol, host: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            protocol,
            host: host.into(),
            port: None,
            username: None,
            authentication: None,
            sftp_backend: SftpBackend::default(),
            ftps_mode: FtpsMode::default(),
            initial_remote_directory: None,
        }
    }

    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or_else(|| match self.protocol {
            Protocol::Ftps => self.ftps_mode.default_port(),
            other => other.default_port(),
        })
    }

    pub fn validate(&self) -> Result<(), ProfileValidationError> {
        if self.name.trim().is_empty() {
            return Err(ProfileValidationError::EmptyName);
        }
        if self.host.trim().is_empty() {
            return Err(ProfileValidationError::EmptyHost);
        }
        if self.port == Some(0) {
            return Err(ProfileValidationError::InvalidPort);
        }
        if self.protocol != Protocol::Sftp && self.sftp_backend != SftpBackend::Embedded {
            return Err(ProfileValidationError::SftpBackendForNonSftp);
        }
        if self.protocol != Protocol::Ftps && self.ftps_mode != FtpsMode::Auto {
            return Err(ProfileValidationError::FtpsModeForNonFtps);
        }
        match (self.protocol, self.authentication.as_ref()) {
            (Protocol::Sftp, Some(Authentication::Anonymous))
            | (
                Protocol::Ftp | Protocol::Ftps,
                Some(Authentication::PrivateKey { .. } | Authentication::SshAgent),
            ) => {
                return Err(ProfileValidationError::AuthenticationForProtocol);
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProfileValidationError {
    #[error("profile name cannot be empty")]
    EmptyName,
    #[error("host cannot be empty")]
    EmptyHost,
    #[error("port must be between 1 and 65535")]
    InvalidPort,
    #[error("SFTP backend can only be selected for SFTP profiles")]
    SftpBackendForNonSftp,
    #[error("FTPS mode can only be selected for FTPS profiles")]
    FtpsModeForNonFtps,
    #[error("authentication method is not supported by this protocol")]
    AuthenticationForProtocol,
}

/// Remote paths are kept as protocol-neutral UTF-8 strings; path joining is
/// performed by a protocol adapter because remote path rules vary.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn new(path: impl Into<String>) -> Self {
        Self(path.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for RemotePath {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for RemotePath {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub name: String,
    pub path: RemotePath,
    pub kind: RemoteEntryKind,
    pub size_bytes: Option<u64>,
    pub modified_unix_seconds: Option<i64>,
    pub permissions: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteEntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredHost {
    pub alias: String,
    pub hostname: String,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub identity_files: Vec<PathBuf>,
    pub source_file: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverySources {
    pub additional_config_files: Vec<PathBuf>,
    pub additional_key_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Upload,
    Download,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Ask,
    Overwrite,
    Skip,
    Rename,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRequest {
    pub profile_id: ProfileId,
    pub direction: TransferDirection,
    pub local_path: PathBuf,
    pub remote_path: RemotePath,
    /// Download a remote directory tree into an existing local directory.
    #[serde(default)]
    pub recursive: bool,
    pub conflict_policy: ConflictPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferProgress {
    pub bytes_transferred: u64,
    pub total_bytes: Option<u64>,
    pub bytes_per_second: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum TransferJobState {
    Queued,
    Running,
    Completed,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferJob {
    pub id: JobId,
    pub request: TransferRequest,
    pub state: TransferJobState,
    pub progress: TransferProgress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueLimits {
    pub global_concurrency: usize,
    pub per_profile_concurrency: Option<usize>,
}

impl Default for QueueLimits {
    fn default() -> Self {
        Self {
            global_concurrency: 2,
            per_profile_concurrency: Some(2),
        }
    }
}

impl QueueLimits {
    pub fn validate(self) -> Result<Self, QueueValidationError> {
        if self.global_concurrency == 0 || self.per_profile_concurrency == Some(0) {
            return Err(QueueValidationError::ConcurrencyMustBePositive);
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionProfile, FtpsMode, Protocol, SftpBackend};

    #[test]
    fn sftp_defaults_to_embedded_backend() {
        let profile = ConnectionProfile::new("server", Protocol::Sftp, "example.test");
        assert_eq!(profile.sftp_backend, SftpBackend::Embedded);
        assert_eq!(profile.effective_port(), 22);
    }

    #[test]
    fn ftps_auto_mode_is_secure_and_has_explicit_default_port() {
        let profile = ConnectionProfile::new("server", Protocol::Ftps, "example.test");
        assert_eq!(profile.ftps_mode, FtpsMode::Auto);
        assert_eq!(profile.effective_port(), 21);
    }

    #[test]
    fn profiles_require_a_host_and_name() {
        let mut profile = ConnectionProfile::new("server", Protocol::Ftp, "example.test");
        profile.name.clear();
        assert!(profile.validate().is_err());
        profile.name = "server".into();
        profile.host.clear();
        assert!(profile.validate().is_err());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum QueueValidationError {
    #[error("queue concurrency limits must be greater than zero")]
    ConcurrencyMustBePositive,
}
