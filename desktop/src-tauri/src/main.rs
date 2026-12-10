#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use quantaflow_core::{
    model::Protocol,
    protocols::{ftp::FtpBackend, register_sftp_backends, BackendKey, BackendRegistry},
    ConnectionProfile, CoreApi, CoreConfig, CoreEngine, CoreError, DiscoverySources, JobId,
    ProfileId, QueueLimits, RemotePath, TransferDirection,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::State;

struct AppState {
    core: CoreEngine,
}

#[derive(Debug, Deserialize, Serialize)]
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
    GetDiscoverySources,
    SetDiscoverySources {
        sources: DiscoverySources,
    },
    DiscoverPrivateKeys,
    ListDirectory {
        profile_id: ProfileId,
        path: String,
    },
    CreateDirectory {
        profile_id: ProfileId,
        path: String,
    },
    Rename {
        profile_id: ProfileId,
        from: String,
        to: String,
    },
    Delete {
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
    QueueLimits,
    SetQueueLimits {
        limits: QueueLimits,
    },
    SetConcurrency {
        limit: usize,
    },
}

/// Map core failures to safe UI-facing messages. In particular, don't forward
/// backend or OS error strings: those may contain user paths or server details.
fn safe_error(error: CoreError) -> String {
    match error {
        CoreError::ProfileNotFound(_) => "Profile not found".to_owned(),
        CoreError::JobNotFound(_) => "Transfer job not found".to_owned(),
        CoreError::InvalidProfile(_) => "Invalid connection profile".to_owned(),
        CoreError::InvalidQueueLimits(_) => "Invalid queue limits".to_owned(),
        CoreError::Discovery(_) => "SSH discovery failed".to_owned(),
        CoreError::NotImplemented => "Operation is not available".to_owned(),
        CoreError::Internal(_) => "Core operation failed".to_owned(),
    }
}

fn sanitize_response(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(sanitize_response),
        Value::Object(object) => {
            if object.get("state").and_then(Value::as_str) == Some("failed") {
                if let Some(Value::String(detail)) = object.get_mut("detail") {
                    *detail = "Transfer failed".to_owned();
                }
            }
            object.values_mut().for_each(sanitize_response);
        }
        _ => {}
    }
}

/// IPC boundary for the TypeScript frontend. This adapter calls the core library
/// in-process; it deliberately does not launch the CLI executable.
#[tauri::command]
async fn core_request(state: State<'_, AppState>, request: CoreRequest) -> Result<Value, String> {
    let core = &state.core;
    let result = match request {
        CoreRequest::ListProfiles => core.list_profiles().await.map(|value| json!(value)),
        CoreRequest::SaveProfile { profile } => {
            core.save_profile(profile).await.map(|_| json!(null))
        }
        CoreRequest::DeleteProfile { profile_id } => {
            core.delete_profile(profile_id).await.map(|_| json!(null))
        }
        CoreRequest::DiscoverHosts => core.discover_hosts().await.map(|value| json!(value)),
        CoreRequest::GetDiscoverySources => {
            core.discovery_sources().await.map(|value| json!(value))
        }
        CoreRequest::SetDiscoverySources { sources } => core
            .set_discovery_sources(sources)
            .await
            .map(|_| json!(null)),
        CoreRequest::DiscoverPrivateKeys => {
            core.discover_private_keys().await.map(|value| json!(value))
        }
        CoreRequest::ListDirectory { profile_id, path } => core
            .list_directory(profile_id, RemotePath::new(path))
            .await
            .map(|value| json!(value)),
        CoreRequest::CreateDirectory { profile_id, path } => core
            .create_directory(profile_id, RemotePath::new(path))
            .await
            .map(|_| json!(null)),
        CoreRequest::Rename {
            profile_id,
            from,
            to,
        } => core
            .rename(profile_id, RemotePath::new(from), RemotePath::new(to))
            .await
            .map(|_| json!(null)),
        CoreRequest::Delete { profile_id, path } => core
            .delete(profile_id, RemotePath::new(path))
            .await
            .map(|_| json!(null)),
        CoreRequest::EnqueueTransfer {
            profile_id,
            local_path,
            remote_path,
            direction,
        } => core
            .enqueue_transfer(
                profile_id,
                local_path.into(),
                RemotePath::new(remote_path),
                direction,
            )
            .await
            .map(|value| json!(value)),
        CoreRequest::ListJobs => core.list_jobs().await.map(|value| json!(value)),
        CoreRequest::CancelJob { job_id } => {
            core.cancel_job(job_id).await.map(|value| json!(value))
        }
        CoreRequest::QueueLimits => core.queue_limits().await.map(|value| json!(value)),
        CoreRequest::SetQueueLimits { limits } => core
            .set_queue_limits(limits)
            .await
            .map(|value| json!(value)),
        CoreRequest::SetConcurrency { limit } => {
            core.set_concurrency(limit).await.map(|value| json!(value))
        }
    };
    result
        .map(|mut value| {
            sanitize_response(&mut value);
            value
        })
        .map_err(safe_error)
}

fn create_core() -> Result<CoreEngine, String> {
    let mut backends = BackendRegistry::default();
    let ftp = Arc::new(FtpBackend::default());
    for protocol in [Protocol::Ftp, Protocol::Ftps] {
        backends.register(
            BackendKey {
                protocol,
                sftp_backend: None,
            },
            ftp.clone(),
        );
    }
    // The default SFTP profile selects embedded Rust SSH; OpenSSH remains an
    // explicit advanced option in profile settings.
    register_sftp_backends(&mut backends, None);
    CoreEngine::new(CoreConfig::new(backends)?)
}

fn main() {
    let core = create_core().expect("could not initialize QuantaFlow core engine");
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState { core })
        .invoke_handler(tauri::generate_handler![core_request])
        .run(tauri::generate_context!())
        .expect("error while running QuantaFlow desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_uses_snake_case_tag_and_fields() {
        let request: CoreRequest = serde_json::from_value(json!({
            "operation": "set_discovery_sources",
            "sources": {
                "additional_config_files": ["/tmp/ssh_config"],
                "additional_key_files": ["/tmp/private_key"]
            }
        }))
        .unwrap();

        assert!(matches!(request, CoreRequest::SetDiscoverySources { .. }));
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({
                "operation": "set_discovery_sources",
                "sources": {
                    "additional_config_files": ["/tmp/ssh_config"],
                    "additional_key_files": ["/tmp/private_key"]
                }
            })
        );
    }

    #[test]
    fn request_rejects_unknown_operation() {
        assert!(serde_json::from_value::<CoreRequest>(json!({
            "operation": "run_cli"
        }))
        .is_err());
    }

    #[test]
    fn core_errors_are_not_forwarded_verbatim() {
        let message = safe_error(CoreError::Internal("password=hunter2".to_owned()));
        assert_eq!(message, "Core operation failed");
        assert!(!message.contains("hunter2"));
    }

    #[test]
    fn failed_job_details_are_sanitized_before_ipc() {
        let mut value = json!({"state": "failed", "detail": "server echoed password=hunter2"});
        sanitize_response(&mut value);
        assert_eq!(
            value,
            json!({"state": "failed", "detail": "Transfer failed"})
        );
    }
}
