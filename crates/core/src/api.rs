use async_trait::async_trait;
use thiserror::Error;

use crate::model::{
    ConnectionProfile, DiscoveredHost, DiscoverySources, JobId, ProfileId, QueueLimits,
    RemoteEntry, RemotePath, TransferDirection, TransferJob,
};

pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreError {
    #[error("profile not found: {0}")]
    ProfileNotFound(ProfileId),
    #[error("transfer job not found: {0}")]
    JobNotFound(JobId),
    #[error("invalid profile: {0}")]
    InvalidProfile(String),
    #[error("invalid queue limits: {0}")]
    InvalidQueueLimits(String),
    #[error("invalid or inaccessible local directory")]
    InvalidLocalDirectory,
    #[error("private key passphrase required")]
    PrivateKeyPassphraseRequired,
    #[error("discovery failed: {0}")]
    Discovery(String),
    #[error("operation is not implemented by this core instance")]
    NotImplemented,
    #[error("internal core error: {0}")]
    Internal(String),
}

/// Runtime-independent application API shared by the GUI, CLI, and service.
/// Desktop Tauri commands and CLI call this API directly; an HTTP service may
/// adapt it for a browser UI.
#[async_trait]
pub trait CoreApi: Send + Sync {
    async fn list_profiles(&self) -> CoreResult<Vec<ConnectionProfile>>;
    async fn save_profile(&self, profile: ConnectionProfile) -> CoreResult<()>;
    async fn delete_profile(&self, profile_id: ProfileId) -> CoreResult<()>;
    /// Store a secret under an opaque ID in the configured OS vault.
    async fn set_credential(&self, credential_id: String, secret: String) -> CoreResult<()>;
    async fn delete_credential(&self, credential_id: String) -> CoreResult<()>;
    async fn list_directory(
        &self,
        profile_id: ProfileId,
        path: RemotePath,
    ) -> CoreResult<Vec<RemoteEntry>>;
    /// List metadata for a local directory without reading file contents.
    async fn list_local_directory(&self, path: std::path::PathBuf) -> CoreResult<Vec<RemoteEntry>>;
    async fn create_directory(&self, profile_id: ProfileId, path: RemotePath) -> CoreResult<()>;
    async fn rename(
        &self,
        profile_id: ProfileId,
        from: RemotePath,
        to: RemotePath,
    ) -> CoreResult<()>;
    async fn delete(&self, profile_id: ProfileId, path: RemotePath) -> CoreResult<()>;
    async fn discover_hosts(&self) -> CoreResult<Vec<DiscoveredHost>>;
    async fn discovery_sources(&self) -> CoreResult<DiscoverySources>;
    async fn set_discovery_sources(&self, sources: DiscoverySources) -> CoreResult<()>;
    async fn discover_private_keys(&self) -> CoreResult<Vec<std::path::PathBuf>>;
    async fn enqueue_transfer(
        &self,
        profile_id: ProfileId,
        local_path: std::path::PathBuf,
        remote_path: RemotePath,
        direction: TransferDirection,
        recursive: bool,
    ) -> CoreResult<TransferJob>;
    async fn list_jobs(&self) -> CoreResult<Vec<TransferJob>>;
    async fn cancel_job(&self, job_id: JobId) -> CoreResult<TransferJob>;
    async fn queue_limits(&self) -> CoreResult<QueueLimits>;
    async fn set_queue_limits(&self, limits: QueueLimits) -> CoreResult<Vec<TransferJob>>;
    async fn set_concurrency(&self, limit: usize) -> CoreResult<Vec<TransferJob>>;
}
