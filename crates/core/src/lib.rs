//! Shared, frontend-independent file-transfer contracts and orchestration.
//!
//! Protocol implementations and platform discovery belong behind this API in
//! later stages. Desktop Tauri commands and the CLI should call this library
//! directly; browser clients should call a separate service that also embeds
//! this library rather than invoking the CLI executable.

pub mod engine;
mod mock;
pub mod profile_store;
mod queue;

pub mod api;
pub mod credentials;
pub mod discovery;
pub mod model;
pub mod protocols;

pub use api::{CoreApi, CoreError, CoreResult};
pub use credentials::{
    CredentialStore, CredentialStoreError, MemoryCredentialStore, SystemCredentialStore,
};
pub use engine::{CoreConfig, CoreEngine};
pub use mock::InMemoryCore;
pub use profile_store::{JsonProfileStore, MemoryProfileStore, ProfileStore};
pub use queue::TransferQueue;
