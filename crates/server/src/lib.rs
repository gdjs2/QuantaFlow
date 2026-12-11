//! HTTP adapter over the in-process core API.
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, FromRequest, Multipart, Path, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use quantaflow_core::{
    CoreApi, CoreError,
    model::{
        ConnectionProfile, DiscoverySources, JobId, ProfileId, QueueLimits, RemotePath,
        TransferDirection, TransferJobState,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{fs, io::AsyncWriteExt, sync::Mutex, time::interval};
use tokio_util::io::ReaderStream;
use tower_http::cors::CorsLayer;
use uuid::Uuid;

#[derive(Clone)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    pub bearer_token: Option<String>,
    pub allowed_origins: Vec<String>,
    pub max_upload_bytes: u64,
}

impl ServerConfig {
    fn validate(&self) -> Result<(), String> {
        if !self.bind.ip().is_loopback() && self.bearer_token.as_deref().is_none_or(str::is_empty) {
            return Err("QUANTAFLOW_BEARER_TOKEN is required for non-loopback binding".into());
        }
        if self.max_upload_bytes == 0 {
            return Err("maximum upload size must be greater than zero".into());
        }
        for origin in &self.allowed_origins {
            let parsed: axum::http::Uri = origin
                .parse()
                .map_err(|_| format!("invalid CORS origin: {origin}"))?;
            if parsed.scheme_str().is_none()
                || parsed.authority().is_none()
                || !matches!(parsed.path(), "" | "/")
                || parsed.query().is_some()
            {
                return Err(format!("CORS origin must be an origin only: {origin}"));
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct AppState {
    core: Arc<dyn CoreApi>,
    token: Option<Arc<str>>,
    max_upload_bytes: u64,
    artifacts: Arc<Mutex<HashMap<JobId, Artifact>>>,
}

struct Artifact {
    path: PathBuf,
    upload: bool,
    completed_at: Option<Instant>,
}

pub fn router(core: Arc<dyn CoreApi>, config: ServerConfig) -> Result<Router, String> {
    config.validate()?;
    let state = AppState {
        core,
        token: config.bearer_token.map(Arc::from),
        max_upload_bytes: config.max_upload_bytes,
        artifacts: Arc::new(Mutex::new(HashMap::new())),
    };
    tokio::spawn(reap_artifacts(state.clone()));
    let origins = config
        .allowed_origins
        .iter()
        .map(|origin| HeaderValue::from_str(origin).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    let app = Router::new()
        .route("/api/v1/core/{operation}", post(operation))
        .route("/api/v1/core/remote/{operation}", post(remote_operation))
        .route("/api/v1/transfers", post(create_transfer))
        .route("/api/v1/transfers/{job_id}/download", get(download))
        .layer(cors)
        .layer(DefaultBodyLimit::max(
            config
                .max_upload_bytes
                .saturating_add(1024 * 1024)
                .min(usize::MAX as u64) as usize,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), authorize))
        .with_state(state);
    Ok(app)
}

async fn authorize(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if let Some(expected) = state.token.as_deref() {
        let valid = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|token| constant_time_eq(token.as_bytes(), expected.as_bytes()));
        if !valid {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"unauthorized"})),
            )
                .into_response();
        }
    }
    next.run(request).await
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    for i in 0..left.len().max(right.len()) {
        diff |= usize::from(left.get(i).copied().unwrap_or(0) ^ right.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

async fn operation(
    State(state): State<AppState>,
    Path(op): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let result: Result<Value, CoreError> = match op.as_str() {
        "list_profiles" => state.core.list_profiles().await.map(|v| json!(v)),
        "save_profile" => match serde_json::from_value::<ConnectionProfile>(
            body.get("profile").cloned().unwrap_or(Value::Null),
        ) {
            Ok(profile) => state.core.save_profile(profile).await.map(|_| Value::Null),
            Err(e) => return bad_request(e.to_string()),
        },
        "delete_profile" => match parse_id::<ProfileId>(&body, &["profile_id", "profileId"]) {
            Ok(id) => state.core.delete_profile(id).await.map(|_| Value::Null),
            Err(e) => return bad_request(e),
        },
        "set_credential" => {
            if state.token.is_none() {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error":"credential operations require bearer authentication"})),
                )
                    .into_response();
            }
            match (
                string_field(&body, &["credential_id", "credentialId"]),
                string_field(&body, &["secret"]),
            ) {
                (Ok(id), Ok(secret)) => state
                    .core
                    .set_credential(id, secret)
                    .await
                    .map(|_| Value::Null),
                (Err(e), _) | (_, Err(e)) => return bad_request(e),
            }
        }
        "delete_credential" => {
            if state.token.is_none() {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error":"credential operations require bearer authentication"})),
                )
                    .into_response();
            }
            match string_field(&body, &["credential_id", "credentialId"]) {
                Ok(id) => state.core.delete_credential(id).await.map(|_| Value::Null),
                Err(e) => return bad_request(e),
            }
        }
        "discover_hosts" => {
            let sources = DiscoverySources {
                additional_config_files: paths_field(
                    &body,
                    &["extra_config_paths", "extraConfigPaths"],
                ),
                additional_key_files: paths_field(&body, &["extra_key_paths", "extraKeyPaths"]),
            };
            if let Err(e) = state.core.set_discovery_sources(sources).await {
                Err(e)
            } else {
                state.core.discover_hosts().await.map(|v| json!(v))
            }
        }
        "discover_private_keys" => {
            let sources = DiscoverySources {
                additional_config_files: paths_field(
                    &body,
                    &["extra_config_paths", "extraConfigPaths"],
                ),
                additional_key_files: paths_field(&body, &["extra_key_paths", "extraKeyPaths"]),
            };
            if let Err(e) = state.core.set_discovery_sources(sources).await {
                Err(e)
            } else {
                state.core.discover_private_keys().await.map(|v| json!(v))
            }
        }
        "remote/list" | "list_directory" => match (
            parse_id::<ProfileId>(&body, &["profile_id", "profileId"]),
            string_field(&body, &["path"]),
        ) {
            (Ok(id), Ok(path)) => state
                .core
                .list_directory(id, RemotePath::new(path))
                .await
                .map(|v| json!(v)),
            (Err(e), _) | (_, Err(e)) => return bad_request(e),
        },
        "create_directory" | "remote/mkdir" => {
            remote_unary(&state, &body, "path", RemoteAction::Mkdir).await
        }
        "rename" | "remote/rename" => match remote_args(&body, true) {
            Ok((id, a, b)) => state.core.rename(id, a, b).await.map(|_| Value::Null),
            Err(e) => return bad_request(e),
        },
        "delete" | "remote/delete" => {
            remote_unary(&state, &body, "path", RemoteAction::Delete).await
        }
        "list_jobs" => state.core.list_jobs().await.map(|v| json!(v)),
        "cancel_job" => match parse_id::<JobId>(&body, &["job_id", "jobId"]) {
            Ok(id) => state.core.cancel_job(id).await.map(|v| json!(v)),
            Err(e) => return bad_request(e),
        },
        "set_concurrency" => match body
            .get("limit")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        {
            Some(n) if n > 0 => state.core.set_concurrency(n).await.map(|v| json!(v)),
            _ => return bad_request("limit must be a positive integer".into()),
        },
        "set_queue_limits" => match serde_json::from_value::<QueueLimits>(body) {
            Ok(limits) => state.core.set_queue_limits(limits).await.map(|v| json!(v)),
            Err(e) => return bad_request(e.to_string()),
        },
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"unknown operation"})),
            )
                .into_response();
        }
    };
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => core_error(error),
    }
}

async fn remote_operation(
    State(state): State<AppState>,
    Path(op): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    operation(State(state), Path(format!("remote/{op}")), Json(body)).await
}

enum RemoteAction {
    Mkdir,
    Delete,
}
async fn remote_unary(
    state: &AppState,
    body: &Value,
    path_key: &str,
    action: RemoteAction,
) -> Result<Value, CoreError> {
    let id = parse_id::<ProfileId>(body, &["profile_id", "profileId"])
        .map_err(CoreError::InvalidProfile)?;
    let path = string_field(body, &[path_key]).map_err(CoreError::InvalidProfile)?;
    match action {
        RemoteAction::Mkdir => {
            state
                .core
                .create_directory(id, RemotePath::new(path))
                .await?
        }
        RemoteAction::Delete => state.core.delete(id, RemotePath::new(path)).await?,
    }
    Ok(Value::Null)
}
fn remote_args(body: &Value, two: bool) -> Result<(ProfileId, RemotePath, RemotePath), String> {
    let id = parse_id(body, &["profile_id", "profileId"])?;
    let from = string_field(body, &["from", "from_path", "fromPath"])?;
    let to = if two {
        string_field(body, &["to", "to_path", "toPath"])?
    } else {
        from.clone()
    };
    Ok((id, RemotePath::new(from), RemotePath::new(to)))
}
fn parse_id<T: std::str::FromStr<Err = uuid::Error>>(
    body: &Value,
    names: &[&str],
) -> Result<T, String> {
    names
        .iter()
        .find_map(|name| body.get(*name).and_then(Value::as_str))
        .ok_or_else(|| format!("missing {}", names[0]))?
        .parse()
        .map_err(|_| format!("invalid {}", names[0]))
}
fn string_field(body: &Value, names: &[&str]) -> Result<String, String> {
    names
        .iter()
        .find_map(|name| body.get(*name).and_then(Value::as_str))
        .map(str::to_owned)
        .ok_or_else(|| format!("missing {}", names[0]))
}
fn paths_field(body: &Value, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .find_map(|name| body.get(*name).and_then(Value::as_array))
        .map(|paths| {
            paths
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

async fn create_transfer(
    State(state): State<AppState>,
    request: axum::extract::Request,
) -> Response {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if content_type.starts_with("application/json") {
        let body = match to_bytes(
            request.into_body(),
            state.max_upload_bytes.min(1024 * 1024) as usize,
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return bad_request(e.to_string()),
        };
        let request: DownloadRequest = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return bad_request(e.to_string()),
        };
        if request.direction != "download" {
            return bad_request("JSON transfer requests must be downloads".into());
        }
        if request.recursive {
            return bad_request(
                "recursive directory downloads are only supported by desktop clients".into(),
            );
        }
        let profile_id = match request.profile_id.parse() {
            Ok(v) => v,
            Err(_) => return bad_request("invalid profileId".into()),
        };
        let path = match temp_file_path() {
            Ok(v) => v,
            Err(e) => return internal(e.to_string()),
        };
        if let Err(e) = create_private_file(&path).await {
            return internal(e.to_string());
        }
        match state
            .core
            .enqueue_transfer(
                profile_id,
                path.clone(),
                RemotePath::new(request.remote_path),
                TransferDirection::Download,
                false,
            )
            .await
        {
            Ok(job) => {
                state.artifacts.lock().await.insert(
                    job.id,
                    Artifact {
                        path,
                        upload: false,
                        completed_at: None,
                    },
                );
                Json(job).into_response()
            }
            Err(e) => {
                let _ = fs::remove_file(path).await;
                core_error(e)
            }
        }
    } else if content_type.starts_with("multipart/form-data") {
        let mut multipart = match Multipart::from_request(request, &state).await {
            Ok(v) => v,
            Err(e) => return bad_request(e.to_string()),
        };
        multipart_upload(state, &mut multipart).await
    } else {
        (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({"error":"expected JSON or multipart/form-data"})),
        )
            .into_response()
    }
}

#[derive(Deserialize)]
struct DownloadRequest {
    #[serde(rename = "profileId", alias = "profile_id")]
    profile_id: String,
    direction: String,
    #[serde(rename = "remotePath", alias = "remote_path")]
    remote_path: String,
    #[serde(default)]
    recursive: bool,
}

async fn multipart_upload(state: AppState, multipart: &mut Multipart) -> Response {
    let mut profile_id = None;
    let mut direction = None;
    let mut remote_path = None;
    let mut spool_path = None;
    let mut file_seen = false;
    let mut total = 0u64;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(e) => {
                cleanup_spool(&mut spool_path).await;
                return bad_request(e.to_string());
            }
        };
        let name = field.name().unwrap_or("").to_owned();
        match name.as_str() {
            "profileId" => {
                profile_id = field
                    .text()
                    .await
                    .ok()
                    .and_then(|s| s.parse::<ProfileId>().ok())
            }
            "direction" => direction = field.text().await.ok(),
            "remotePath" => remote_path = field.text().await.ok(),
            "file" => {
                if file_seen {
                    if let Some(path) = spool_path.take() {
                        let _ = fs::remove_file(path).await;
                    }
                    return bad_request("only one file field is allowed".into());
                }
                file_seen = true;
                let path = match temp_file_path() {
                    Ok(v) => v,
                    Err(e) => return internal(e.to_string()),
                };
                let mut file = match create_private_file(&path).await {
                    Ok(v) => v,
                    Err(e) => return internal(e.to_string()),
                };
                let mut field = field;
                loop {
                    match field.chunk().await {
                        Ok(Some(chunk)) => {
                            total = total.saturating_add(chunk.len() as u64);
                            if total > state.max_upload_bytes {
                                let _ = fs::remove_file(&path).await;
                                return (
                                    StatusCode::PAYLOAD_TOO_LARGE,
                                    Json(json!({"error":"upload exceeds configured maximum"})),
                                )
                                    .into_response();
                            }
                            if let Err(e) = file.write_all(&chunk).await {
                                let _ = fs::remove_file(&path).await;
                                return internal(e.to_string());
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            let _ = fs::remove_file(&path).await;
                            return bad_request(e.to_string());
                        }
                    }
                }
                if let Err(e) = file.sync_all().await {
                    let _ = fs::remove_file(&path).await;
                    return internal(e.to_string());
                }
                spool_path = Some(path);
            }
            _ => {}
        }
    }
    if direction.as_deref() != Some("upload") {
        cleanup_spool(&mut spool_path).await;
        return bad_request("multipart direction must be upload".into());
    }
    if profile_id.is_none() || remote_path.is_none() || spool_path.is_none() {
        if let Some(path) = spool_path.take() {
            let _ = fs::remove_file(path).await;
        }
        return bad_request("profileId, remotePath and file are required".into());
    }
    let profile_id = profile_id.unwrap();
    let remote_path = remote_path.unwrap();
    let path = spool_path.unwrap();
    match state
        .core
        .enqueue_transfer(
            profile_id,
            path.clone(),
            RemotePath::new(remote_path),
            TransferDirection::Upload,
            false,
        )
        .await
    {
        Ok(job) => {
            state.artifacts.lock().await.insert(
                job.id,
                Artifact {
                    path,
                    upload: true,
                    completed_at: None,
                },
            );
            Json(job).into_response()
        }
        Err(e) => {
            let _ = fs::remove_file(path).await;
            core_error(e)
        }
    }
}

async fn cleanup_spool(spool_path: &mut Option<PathBuf>) {
    if let Some(path) = spool_path.take() {
        let _ = fs::remove_file(path).await;
    }
}

fn temp_file_path() -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join("quantaflow-service");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(format!("{}.spool", Uuid::new_v4())))
}

async fn create_private_file(path: &std::path::Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }
    options.open(path).await
}

async fn download(State(state): State<AppState>, Path(job_id): Path<String>) -> Response {
    let id = match job_id.parse::<JobId>() {
        Ok(v) => v,
        Err(_) => return bad_request("invalid job id".into()),
    };
    let jobs = match state.core.list_jobs().await {
        Ok(v) => v,
        Err(e) => return core_error(e),
    };
    let Some(job) = jobs.into_iter().find(|job| job.id == id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"job not found"})),
        )
            .into_response();
    };
    if job.request.direction != TransferDirection::Download
        || job.state != TransferJobState::Completed
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":"download is not complete"})),
        )
            .into_response();
    }
    let path = state
        .artifacts
        .lock()
        .await
        .get(&id)
        .map(|a| a.path.clone());
    let Some(path) = path else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"download output expired or unavailable"})),
        )
            .into_response();
    };
    match fs::File::open(path).await {
        Ok(file) => Response::builder()
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::from_stream(ReaderStream::new(file)))
            .unwrap_or_else(|e| internal(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"download output unavailable"})),
        )
            .into_response(),
        Err(e) => internal(e.to_string()),
    }
}

async fn reap_artifacts(state: AppState) {
    let mut ticker = interval(Duration::from_secs(1));
    loop {
        ticker.tick().await;
        let jobs = match state.core.list_jobs().await {
            Ok(v) => v,
            Err(_) => continue,
        };
        let job_states = jobs
            .into_iter()
            .map(|j| (j.id, j.state))
            .collect::<HashMap<_, _>>();
        let mut artifacts = state.artifacts.lock().await;
        let mut remove = Vec::new();
        for (id, artifact) in artifacts.iter_mut() {
            if let Some(job_state) = job_states.get(id) {
                match job_state {
                    TransferJobState::Completed if artifact.upload => remove.push(*id),
                    TransferJobState::Completed => {
                        artifact.completed_at.get_or_insert_with(Instant::now);
                    }
                    TransferJobState::Failed(_) | TransferJobState::Cancelled => remove.push(*id),
                    TransferJobState::Queued | TransferJobState::Running => {}
                }
            }
            if artifact
                .completed_at
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(3600))
            {
                remove.push(*id);
            }
        }
        for id in remove {
            if let Some(artifact) = artifacts.remove(&id) {
                let _ = fs::remove_file(artifact.path).await;
            }
        }
    }
}

fn bad_request(message: String) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error":message}))).into_response()
}
fn internal(message: String) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":message})),
    )
        .into_response()
}
fn core_error(error: CoreError) -> Response {
    let status = match error {
        CoreError::ProfileNotFound(_) | CoreError::JobNotFound(_) => StatusCode::NOT_FOUND,
        CoreError::InvalidProfile(_)
        | CoreError::InvalidQueueLimits(_)
        | CoreError::PrivateKeyPassphraseRequired => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({"error":error.to_string()}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use quantaflow_core::{
        InMemoryCore,
        model::{ConnectionProfile, Protocol},
    };
    use tower::ServiceExt;

    fn config() -> ServerConfig {
        ServerConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            bearer_token: None,
            allowed_origins: vec!["http://localhost:5173".into()],
            max_upload_bytes: 1024,
        }
    }

    #[tokio::test]
    async fn browser_core_contract_supports_profile_and_camel_case_remote_list() {
        let core = Arc::new(InMemoryCore::default());
        let app = router(core.clone(), config()).unwrap();
        let profile = ConnectionProfile::new("test", Protocol::Sftp, "host.test");
        let id = profile.id;
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/core/save_profile")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&json!({"profile":profile})).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&response.into_body().collect().await.unwrap().to_bytes())
        );
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/core/remote/list")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"profileId":id,"path":"/"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&response.into_body().collect().await.unwrap().to_bytes())
        );
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            "[]"
        );
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/core/set_credential")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"credential_id":"id","secret":"sensitive"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/core/discover_private_keys")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"extra_config_paths":[],"extra_key_paths":["/tmp/test-key"]})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            "[\"/tmp/test-key\"]"
        );
    }

    #[tokio::test]
    async fn browser_upload_spools_private_file_and_rejects_duplicate_file_fields() {
        let core = Arc::new(InMemoryCore::default());
        let profile = ConnectionProfile::new("test", Protocol::Sftp, "host.test");
        let id = profile.id;
        core.save_profile(profile).await.unwrap();
        let app = router(core.clone(), config()).unwrap();
        let boundary = "qf-test-boundary";
        let request = |file_fields: &str| {
            let body = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"profileId\"\r\n\r\n{id}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"direction\"\r\n\r\nupload\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"remotePath\"\r\n\r\n/remote.bin\r\n{file_fields}--{boundary}--\r\n"
            );
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/v1/transfers")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap()
        };
        let app_response = app.clone().oneshot(request(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x\"\r\nContent-Type: application/octet-stream\r\n\r\nhello\r\n"))).await.unwrap();
        assert_eq!(app_response.status(), StatusCode::OK);
        let job: quantaflow_core::model::TransferJob =
            serde_json::from_slice(&app_response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let upload_path = job.request.local_path;
        assert_eq!(fs::read(&upload_path).await.unwrap(), b"hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&upload_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let duplicate = app.oneshot(request(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a\"\r\n\r\na\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b\"\r\n\r\nb\r\n"))).await.unwrap();
        assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
        let _ = fs::remove_file(upload_path).await;
    }

    #[tokio::test]
    async fn non_loopback_requires_auth_and_bad_tokens_are_rejected() {
        let mut cfg = config();
        cfg.bind = "0.0.0.0:4179".parse().unwrap();
        assert!(router(Arc::new(InMemoryCore::default()), cfg.clone()).is_err());
        cfg.bearer_token = Some("secret".into());
        let app = router(Arc::new(InMemoryCore::default()), cfg).unwrap();
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/core/list_profiles")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
