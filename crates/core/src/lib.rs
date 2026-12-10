//! Shared, frontend-independent file-transfer contracts and orchestration.
//!
//! Protocol implementations and platform discovery belong behind this API in
//! later stages. Desktop Tauri commands and the CLI should call this library
//! directly; browser clients should call a separate service that also embeds
//! this library rather than invoking the CLI executable.

mod mock;
mod queue;

pub mod api;
pub mod discovery;
pub mod model;
pub mod protocols;

pub use api::{CoreApi, CoreError, CoreResult};
pub use mock::InMemoryCore;
pub use queue::TransferQueue;
