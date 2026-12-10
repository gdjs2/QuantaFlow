//! Discovery seam for SSH config and local key providers.

use std::path::PathBuf;

use async_trait::async_trait;
use thiserror::Error;

use crate::model::DiscoveredHost;

pub type DiscoveryResult<T> = Result<T, DiscoveryError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiscoveryError {
    #[error("could not read discovery input {path}: {reason}")]
    ReadInput { path: PathBuf, reason: String },
    #[error("discovery provider failed: {0}")]
    Provider(String),
}

/// Platform-aware discovery implementation supplied by core in a later stage.
/// Additional paths are explicit user-provided config/key files.
#[async_trait]
pub trait HostDiscovery: Send + Sync {
    async fn discover_hosts(
        &self,
        additional_config_files: &[PathBuf],
    ) -> DiscoveryResult<Vec<DiscoveredHost>>;
    async fn discover_private_keys(
        &self,
        additional_key_files: &[PathBuf],
    ) -> DiscoveryResult<Vec<PathBuf>>;
}
