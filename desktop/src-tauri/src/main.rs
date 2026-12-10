#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use quantaflow_core::{
    ConnectionProfile, CoreApi, CoreError, InMemoryCore, JobId, ProfileId, RemotePath,
    TransferDirection,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::State;

struct AppState {
    core: Arc<dyn CoreApi>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum CoreRequest {
    ListProfiles,
    SaveProfile {
        profile: ConnectionProfile,
    },
    DeleteProfile {
        profile_id: ProfileId,
    },
    DiscoverHosts,
    ListDirectory {
        profile_id: ProfileId,
        path: String,
    },
    EnqueueTransfer {
        profile_id: ProfileId,
        local_path: String,
        remote_path: String,
        direction: TransferDirection,
    },
    ListJobs,
    CancelJob {
        job_id: JobId,
    },
    SetConcurrency {
        limit: usize,
    },
}

/// IPC boundary for the TypeScript frontend. This adapter calls the core library
/// in-process; it deliberately does not launch the CLI executable.
#[tauri::command]
async fn core_request(state: State<'_, AppState>, request: CoreRequest) -> Result<Value, String> {
    let result = match request {
        CoreRequest::ListProfiles => state.core.list_profiles().await.map(|value| json!(value)),
        CoreRequest::SaveProfile { profile } => {
            state.core.save_profile(profile).await.map(|_| json!(null))
        }
        CoreRequest::DeleteProfile { profile_id } => state
            .core
            .delete_profile(profile_id)
            .await
            .map(|_| json!(null)),
        CoreRequest::DiscoverHosts => state.core.discover_hosts().await.map(|value| json!(value)),
        CoreRequest::ListDirectory { profile_id, path } => state
            .core
            .list_directory(profile_id, RemotePath::new(path))
            .await
            .map(|value| json!(value)),
        CoreRequest::EnqueueTransfer {
            profile_id,
            local_path,
            remote_path,
            direction,
        } => state
            .core
            .enqueue_transfer(
                profile_id,
                local_path.into(),
                RemotePath::new(remote_path),
                direction,
            )
            .await
            .map(|value| json!(value)),
        CoreRequest::ListJobs => state.core.list_jobs().await.map(|value| json!(value)),
        CoreRequest::CancelJob { job_id } => state
            .core
            .cancel_job(job_id)
            .await
            .map(|value| json!(value)),
        CoreRequest::SetConcurrency { limit } => state
            .core
            .set_concurrency(limit)
            .await
            .map(|value| json!(value)),
    };
    result.map_err(|error: CoreError| error.to_string())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            core: Arc::new(InMemoryCore::default()),
        })
        .invoke_handler(tauri::generate_handler![core_request])
        .run(tauri::generate_context!())
        .expect("error while running QuantaFlow desktop application");
}
