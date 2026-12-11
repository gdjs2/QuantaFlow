//! Concrete runtime composing profiles, discovery, protocol backends and transfer workers.
use std::time::UNIX_EPOCH;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use tokio::sync::{Mutex as AsyncMutex, Notify, RwLock};

use crate::{
    api::{CoreApi, CoreError, CoreResult},
    credentials::{
        CredentialStore, CredentialStoreError, SystemCredentialStore, provider_adapters,
    },
    discovery::{HostDiscovery, OpenSshDiscovery},
    model::{
        ConflictPolicy, ConnectionProfile, DiscoveredHost, DiscoverySources, JobId, ProfileId,
        QueueLimits, RemoteEntry, RemotePath, TransferDirection, TransferJob, TransferJobState,
        TransferRequest,
    },
    profile_store::{JsonProfileStore, ProfileStore},
    protocols::{BackendRegistry, ProtocolError, TransferContext},
    queue::TransferQueue,
};

pub struct CoreConfig {
    pub backends: BackendRegistry,
    pub profile_store: Arc<dyn ProfileStore>,
    pub discovery: Arc<dyn HostDiscovery>,
    pub queue_limits: QueueLimits,
    pub discovery_sources: DiscoverySources,
    pub credential_store: Arc<dyn CredentialStore>,
}
impl CoreConfig {
    /// Shared constructor for desktop, service, and CLI runtimes. Callers may
    /// replace the store/discovery implementation or supply extra SSH inputs.
    pub fn new(backends: BackendRegistry) -> Result<Self, String> {
        Ok(Self {
            backends,
            profile_store: Arc::new(JsonProfileStore::in_app_config_dir("quantaflow")?),
            discovery: Arc::new(OpenSshDiscovery),
            queue_limits: QueueLimits::default(),
            discovery_sources: DiscoverySources::default(),
            credential_store: Arc::new(SystemCredentialStore),
        })
    }
    /// Construct the built-in FTP/FTPS and both SFTP backends with injected
    /// credential resolvers. The same config can be used by desktop, CLI, or
    /// a long-running HTTP service.
    pub fn with_system_backends() -> Result<Self, String> {
        Self::with_credential_backends(Arc::new(SystemCredentialStore))
    }
    /// Construct the built-in backends around an injected, testable vault.
    pub fn with_credential_backends(store: Arc<dyn CredentialStore>) -> Result<Self, String> {
        let (ftp_credentials, sftp_credentials) = provider_adapters(store.clone());
        let mut backends = BackendRegistry::default();
        let ftp = Arc::new(crate::protocols::ftp::FtpBackend::new(ftp_credentials));
        for protocol in [crate::model::Protocol::Ftp, crate::model::Protocol::Ftps] {
            backends.register(
                crate::protocols::BackendKey {
                    protocol,
                    sftp_backend: None,
                },
                ftp.clone(),
            );
        }
        crate::protocols::register_sftp_backends(&mut backends, Some(sftp_credentials));
        let mut config = Self::new(backends)?;
        config.credential_store = store;
        Ok(config)
    }
    pub fn with_profile_store(mut self, store: Arc<dyn ProfileStore>) -> Self {
        self.profile_store = store;
        self
    }
    pub fn with_credential_store(mut self, store: Arc<dyn CredentialStore>) -> Self {
        self.credential_store = store;
        self
    }
    pub fn with_discovery(mut self, discovery: Arc<dyn HostDiscovery>) -> Self {
        self.discovery = discovery;
        self
    }
    pub fn with_discovery_sources(mut self, sources: DiscoverySources) -> Self {
        self.discovery_sources = sources;
        self
    }
    pub fn with_queue_limits(mut self, limits: QueueLimits) -> Self {
        self.queue_limits = limits;
        self
    }
}

struct Inner {
    profiles: Arc<dyn ProfileStore>,
    credentials: Arc<dyn CredentialStore>,
    credential_cleanup: AsyncMutex<()>,
    backends: BackendRegistry,
    discovery: Arc<dyn HostDiscovery>,
    sources: RwLock<DiscoverySources>,
    queue: AsyncMutex<TransferQueue>,
    workers: Mutex<WorkerState>,
    notify: Notify,
    dispatcher_started: AtomicBool,
}
#[derive(Default)]
struct WorkerState {
    contexts: HashMap<JobId, TransferContext>,
    pending_cancellations: HashSet<JobId>,
}
#[derive(Clone)]
pub struct CoreEngine {
    inner: Arc<Inner>,
}
impl CoreEngine {
    pub fn new(config: CoreConfig) -> Result<Self, String> {
        let queue = TransferQueue::new(config.queue_limits).map_err(|e| e.to_string())?;
        Ok(Self {
            inner: Arc::new(Inner {
                profiles: config.profile_store,
                credentials: config.credential_store,
                credential_cleanup: AsyncMutex::new(()),
                backends: config.backends,
                discovery: config.discovery,
                sources: RwLock::new(config.discovery_sources),
                queue: AsyncMutex::new(queue),
                workers: Mutex::new(WorkerState::default()),
                notify: Notify::new(),
                dispatcher_started: AtomicBool::new(false),
            }),
        })
    }
    async fn profile(&self, id: ProfileId) -> CoreResult<ConnectionProfile> {
        self.inner
            .profiles
            .load()
            .map_err(CoreError::Internal)?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or(CoreError::ProfileNotFound(id))
    }
    async fn launch_workers(&self) {
        if !self.inner.dispatcher_started.swap(true, Ordering::AcqRel) {
            let engine = self.clone();
            tokio::spawn(async move {
                loop {
                    engine.inner.notify.notified().await;
                    engine.dispatch_once().await;
                }
            });
        }
        self.inner.notify.notify_one();
    }
    async fn dispatch_once(&self) {
        let jobs = self.inner.queue.lock().await.list();
        for job in jobs
            .into_iter()
            .filter(|j| j.state == TransferJobState::Running)
        {
            let context = {
                let mut workers = match self.inner.workers.lock() {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if workers.contexts.contains_key(&job.id) {
                    continue;
                }
                let total = if job.request.direction == TransferDirection::Upload {
                    std::fs::metadata(&job.request.local_path)
                        .ok()
                        .map(|m| m.len())
                } else {
                    None
                };
                let context = TransferContext::new(total);
                if workers.pending_cancellations.remove(&job.id) {
                    context.cancel();
                }
                workers.contexts.insert(job.id, context.clone());
                context
            };
            let engine = self.clone();
            tokio::spawn(async move {
                engine.run_worker(job, context).await;
            });
        }
    }
    async fn run_worker(&self, job: TransferJob, context: TransferContext) {
        let started = tokio::time::Instant::now();
        let request = job.request.clone();
        let profile = self.profile(request.profile_id).await;
        let operation = async {
            let profile = profile?;
            let session = self
                .inner
                .backends
                .connect(&profile)
                .await
                .map_err(map_protocol)?;
            match request.direction {
                TransferDirection::Upload => session
                    .upload_with_context(&request.local_path, &request.remote_path, &context)
                    .await
                    .map_err(map_protocol),
                TransferDirection::Download => session
                    .download_with_context(&request.remote_path, &request.local_path, &context)
                    .await
                    .map_err(map_protocol),
            }
        };
        tokio::pin!(operation);
        let result = loop {
            tokio::select! {
                result = &mut operation => break result,
                _ = tokio::time::sleep(std::time::Duration::from_millis(40)) => {
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    let bytes = context.bytes_transferred();
                    self.inner.queue.lock().await.progress(job.id, bytes, context.total_bytes(), Some((bytes as f64 / elapsed) as u64));
                    if context.is_cancelled() { break Err(CoreError::Internal("cancelled".into())); }
                }
            }
        };
        let cancelled = context.is_cancelled();
        if let Ok(mut workers) = self.inner.workers.lock() {
            workers.contexts.remove(&job.id);
            workers.pending_cancellations.remove(&job.id);
        }
        let mut queue = self.inner.queue.lock().await;
        if cancelled {
            queue.cancel_running(job.id);
        } else {
            match result {
                Ok(()) => {
                    queue.progress(
                        job.id,
                        context.bytes_transferred(),
                        context.total_bytes(),
                        None,
                    );
                    queue.complete(job.id);
                }
                Err(error) => {
                    queue.fail(job.id, error.to_string());
                }
            }
        }
        drop(queue);
        self.inner.notify.notify_one();
    }
}

fn map_protocol(error: ProtocolError) -> CoreError {
    match error {
        ProtocolError::PrivateKeyPassphraseRequired => CoreError::PrivateKeyPassphraseRequired,
        other => CoreError::Internal(other.to_string()),
    }
}

fn map_credential_error(error: CredentialStoreError) -> CoreError {
    match error {
        CredentialStoreError::Unavailable => {
            CoreError::Internal("credential vault is unavailable".into())
        }
        CredentialStoreError::NotFound => CoreError::Internal("credential is not available".into()),
    }
}

fn credential_ids(profile: &ConnectionProfile) -> Vec<String> {
    match profile.authentication.as_ref() {
        Some(crate::model::Authentication::Password { credential_id }) => {
            vec![credential_id.clone()]
        }
        Some(crate::model::Authentication::PrivateKey {
            passphrase_credential_id: Some(id),
            ..
        }) => vec![id.clone()],
        _ => Vec::new(),
    }
}

fn cleanup_unreferenced_credentials(
    profiles: &[ConnectionProfile],
    candidates: impl IntoIterator<Item = String>,
    store: &dyn CredentialStore,
) {
    for id in candidates {
        if !profiles
            .iter()
            .any(|profile| credential_ids(profile).iter().any(|saved| saved == &id))
        {
            // Profile operations have already succeeded. A vault outage must
            // not roll them back; the sanitized vault error is intentionally
            // not logged because backend errors can contain platform details.
            let _ = store.delete(&id);
        }
    }
}

/// Read only directory-entry metadata. `symlink_metadata` intentionally avoids
/// following child symlinks, so a link to a directory is never made navigable.
fn list_local_directory_entries(path: &std::path::Path) -> CoreResult<Vec<RemoteEntry>> {
    if path.as_os_str().is_empty() {
        return Err(CoreError::InvalidLocalDirectory);
    }

    let root_metadata = fs::symlink_metadata(path).map_err(|_| CoreError::InvalidLocalDirectory)?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(CoreError::InvalidLocalDirectory);
    }

    let entries = fs::read_dir(path).map_err(|_| CoreError::InvalidLocalDirectory)?;
    let mut result = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| CoreError::InvalidLocalDirectory)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| CoreError::InvalidLocalDirectory)?;
        let entry_path = entry
            .path()
            .into_os_string()
            .into_string()
            .map_err(|_| CoreError::InvalidLocalDirectory)?;
        let metadata =
            fs::symlink_metadata(entry.path()).map_err(|_| CoreError::InvalidLocalDirectory)?;
        let kind = if metadata.file_type().is_symlink() {
            crate::model::RemoteEntryKind::Symlink
        } else if metadata.is_dir() {
            crate::model::RemoteEntryKind::Directory
        } else if metadata.is_file() {
            crate::model::RemoteEntryKind::File
        } else {
            crate::model::RemoteEntryKind::Other
        };
        let modified_unix_seconds =
            metadata
                .modified()
                .ok()
                .map(|modified| match modified.duration_since(UNIX_EPOCH) {
                    Ok(duration) => duration.as_secs().min(i64::MAX as u64) as i64,
                    Err(error) => -(error.duration().as_secs().min(i64::MAX as u64) as i64),
                });
        result.push(RemoteEntry {
            name,
            path: entry_path.into(),
            kind,
            size_bytes: (kind != crate::model::RemoteEntryKind::Directory)
                .then_some(metadata.len()),
            modified_unix_seconds,
            permissions: None,
        });
    }
    result.sort_by(|left, right| {
        let left_is_directory = left.kind == crate::model::RemoteEntryKind::Directory;
        let right_is_directory = right.kind == crate::model::RemoteEntryKind::Directory;
        right_is_directory
            .cmp(&left_is_directory)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(result)
}

#[async_trait]
impl CoreApi for CoreEngine {
    async fn list_profiles(&self) -> CoreResult<Vec<ConnectionProfile>> {
        let mut profiles = self.inner.profiles.load().map_err(CoreError::Internal)?;
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(profiles)
    }
    async fn save_profile(&self, profile: ConnectionProfile) -> CoreResult<()> {
        let _guard = self.inner.credential_cleanup.lock().await;
        profile
            .validate()
            .map_err(|e| CoreError::InvalidProfile(e.to_string()))?;
        let previous = self
            .inner
            .profiles
            .load()
            .map_err(CoreError::Internal)?
            .into_iter()
            .find(|saved| saved.id == profile.id);
        self.inner
            .profiles
            .save(&profile)
            .map_err(CoreError::Internal)?;
        if let Some(previous) = previous {
            let old = credential_ids(&previous);
            let current = credential_ids(&profile);
            let candidates = old.into_iter().filter(|id| !current.contains(id));
            let saved = self.inner.profiles.load().map_err(CoreError::Internal)?;
            cleanup_unreferenced_credentials(&saved, candidates, self.inner.credentials.as_ref());
        }
        Ok(())
    }
    async fn delete_profile(&self, profile_id: ProfileId) -> CoreResult<()> {
        let _guard = self.inner.credential_cleanup.lock().await;
        let previous = self
            .inner
            .profiles
            .load()
            .map_err(CoreError::Internal)?
            .into_iter()
            .find(|profile| profile.id == profile_id);
        if self
            .inner
            .profiles
            .delete(profile_id)
            .map_err(CoreError::Internal)?
        {
            if let Some(previous) = previous {
                let remaining = self.inner.profiles.load().map_err(CoreError::Internal)?;
                cleanup_unreferenced_credentials(
                    &remaining,
                    credential_ids(&previous),
                    self.inner.credentials.as_ref(),
                );
            }
            Ok(())
        } else {
            Err(CoreError::ProfileNotFound(profile_id))
        }
    }
    async fn set_credential(&self, credential_id: String, secret: String) -> CoreResult<()> {
        if credential_id.trim().is_empty() || secret.is_empty() {
            return Err(CoreError::InvalidProfile(
                "credential ID and secret are required".into(),
            ));
        }
        self.inner
            .credentials
            .set(&credential_id, &secret)
            .map_err(map_credential_error)
    }
    async fn delete_credential(&self, credential_id: String) -> CoreResult<()> {
        let _guard = self.inner.credential_cleanup.lock().await;
        let profiles = self.inner.profiles.load().map_err(CoreError::Internal)?;
        if profiles
            .iter()
            .any(|profile| credential_ids(profile).contains(&credential_id))
        {
            return Ok(());
        }
        self.inner
            .credentials
            .delete(&credential_id)
            .map_err(map_credential_error)
    }
    async fn list_directory(
        &self,
        profile_id: ProfileId,
        path: RemotePath,
    ) -> CoreResult<Vec<RemoteEntry>> {
        let profile = self.profile(profile_id).await?;
        self.inner
            .backends
            .connect(&profile)
            .await
            .map_err(map_protocol)?
            .list(&path)
            .await
            .map_err(map_protocol)
    }
    async fn list_local_directory(&self, path: PathBuf) -> CoreResult<Vec<RemoteEntry>> {
        list_local_directory_entries(&path)
    }
    async fn create_directory(&self, profile_id: ProfileId, path: RemotePath) -> CoreResult<()> {
        let profile = self.profile(profile_id).await?;
        self.inner
            .backends
            .connect(&profile)
            .await
            .map_err(map_protocol)?
            .create_directory(&path)
            .await
            .map_err(map_protocol)
    }
    async fn rename(
        &self,
        profile_id: ProfileId,
        from: RemotePath,
        to: RemotePath,
    ) -> CoreResult<()> {
        let profile = self.profile(profile_id).await?;
        self.inner
            .backends
            .connect(&profile)
            .await
            .map_err(map_protocol)?
            .rename(&from, &to)
            .await
            .map_err(map_protocol)
    }
    async fn delete(&self, profile_id: ProfileId, path: RemotePath) -> CoreResult<()> {
        let profile = self.profile(profile_id).await?;
        self.inner
            .backends
            .connect(&profile)
            .await
            .map_err(map_protocol)?
            .delete(&path)
            .await
            .map_err(map_protocol)
    }
    async fn discover_hosts(&self) -> CoreResult<Vec<DiscoveredHost>> {
        let sources = self.inner.sources.read().await.clone();
        self.inner
            .discovery
            .discover_hosts(&sources.additional_config_files)
            .await
            .map_err(|e| CoreError::Discovery(e.to_string()))
    }
    async fn discovery_sources(&self) -> CoreResult<DiscoverySources> {
        Ok(self.inner.sources.read().await.clone())
    }
    async fn set_discovery_sources(&self, sources: DiscoverySources) -> CoreResult<()> {
        *self.inner.sources.write().await = sources;
        Ok(())
    }
    async fn discover_private_keys(&self) -> CoreResult<Vec<PathBuf>> {
        let sources = self.inner.sources.read().await.clone();
        self.inner
            .discovery
            .discover_private_keys(&sources.additional_key_files)
            .await
            .map_err(|e| CoreError::Discovery(e.to_string()))
    }
    async fn enqueue_transfer(
        &self,
        profile_id: ProfileId,
        local_path: PathBuf,
        remote_path: RemotePath,
        direction: TransferDirection,
    ) -> CoreResult<TransferJob> {
        self.profile(profile_id).await?;
        let request = TransferRequest {
            profile_id,
            direction,
            local_path,
            remote_path,
            conflict_policy: ConflictPolicy::Ask,
        };
        let result = self.inner.queue.lock().await.enqueue(request);
        self.launch_workers().await;
        Ok(result)
    }
    async fn list_jobs(&self) -> CoreResult<Vec<TransferJob>> {
        Ok(self.inner.queue.lock().await.list())
    }
    async fn cancel_job(&self, job_id: JobId) -> CoreResult<TransferJob> {
        let job = self
            .inner
            .queue
            .lock()
            .await
            .get(job_id)
            .ok_or(CoreError::JobNotFound(job_id))?;
        if job.state == TransferJobState::Running {
            if let Ok(mut workers) = self.inner.workers.lock() {
                if let Some(context) = workers.contexts.get(&job_id) {
                    context.cancel();
                } else {
                    workers.pending_cancellations.insert(job_id);
                }
            }
        } else {
            self.inner.queue.lock().await.cancel(job_id);
        }
        let result = self
            .inner
            .queue
            .lock()
            .await
            .get(job_id)
            .ok_or(CoreError::JobNotFound(job_id))?;
        if result.state == TransferJobState::Cancelled {
            self.launch_workers().await;
        }
        Ok(result)
    }
    async fn queue_limits(&self) -> CoreResult<QueueLimits> {
        Ok(self.inner.queue.lock().await.limits())
    }
    async fn set_queue_limits(&self, limits: QueueLimits) -> CoreResult<Vec<TransferJob>> {
        self.inner
            .queue
            .lock()
            .await
            .set_limits(limits)
            .map_err(|e| CoreError::InvalidQueueLimits(e.to_string()))?;
        self.launch_workers().await;
        Ok(self.inner.queue.lock().await.list())
    }
    async fn set_concurrency(&self, limit: usize) -> CoreResult<Vec<TransferJob>> {
        self.set_queue_limits(QueueLimits {
            global_concurrency: limit,
            per_profile_concurrency: None,
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{DiscoveryResult, HostDiscovery};
    use crate::{
        model::{Protocol, SftpBackend},
        protocols::{BackendKey, ProtocolBackend, ProtocolSession},
    };
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn lists_local_directory_metadata_with_directories_first_and_symlinks_unfollowed() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("folder")).unwrap();
        std::fs::write(temp.path().join("file.txt"), b"payload").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(temp.path().join("folder"), temp.path().join("folder-link"))
            .unwrap();

        let engine = CoreEngine::new(config(Arc::new(Calls::default()))).unwrap();
        let entries = engine
            .list_local_directory(temp.path().to_path_buf())
            .await
            .unwrap();
        let names = entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>();
        #[cfg(unix)]
        assert_eq!(names, ["folder", "file.txt", "folder-link"]);
        #[cfg(not(unix))]
        assert_eq!(names, ["folder", "file.txt"]);
        assert_eq!(entries[0].kind, crate::model::RemoteEntryKind::Directory);
        assert_eq!(entries[1].kind, crate::model::RemoteEntryKind::File);
        assert_eq!(entries[1].size_bytes, Some(7));
        #[cfg(unix)]
        assert_eq!(entries[2].kind, crate::model::RemoteEntryKind::Symlink);
    }

    #[tokio::test]
    async fn local_directory_listing_rejects_files_missing_paths_and_symlink_roots() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("file.txt");
        std::fs::write(&file, b"not a directory").unwrap();
        let engine = CoreEngine::new(config(Arc::new(Calls::default()))).unwrap();

        assert_eq!(
            engine.list_local_directory(file).await.unwrap_err(),
            CoreError::InvalidLocalDirectory
        );
        assert_eq!(
            engine
                .list_local_directory(temp.path().join("missing"))
                .await
                .unwrap_err(),
            CoreError::InvalidLocalDirectory
        );
        #[cfg(unix)]
        {
            let link = temp.path().join("directory-link");
            std::os::unix::fs::symlink(temp.path(), &link).unwrap();
            assert_eq!(
                engine.list_local_directory(link).await.unwrap_err(),
                CoreError::InvalidLocalDirectory
            );
        }
        assert_eq!(
            engine
                .list_local_directory(PathBuf::new())
                .await
                .unwrap_err(),
            CoreError::InvalidLocalDirectory
        );
    }

    #[tokio::test]
    async fn credentials_stay_out_of_profiles_and_cleanup_respects_shared_references() {
        let profiles = Arc::new(crate::profile_store::MemoryProfileStore::default());
        let vault = Arc::new(crate::credentials::MemoryCredentialStore::default());
        let engine = CoreEngine::new(
            CoreConfig::new(BackendRegistry::default())
                .unwrap()
                .with_profile_store(profiles.clone())
                .with_credential_store(vault.clone()),
        )
        .unwrap();
        let secret = "sensitive-example-secret";
        engine
            .set_credential("shared".into(), secret.into())
            .await
            .unwrap();
        let mut one = ConnectionProfile::new("one", Protocol::Ftp, "one.test");
        one.authentication = Some(crate::model::Authentication::Password {
            credential_id: "shared".into(),
        });
        let mut two = ConnectionProfile::new("two", Protocol::Ftp, "two.test");
        two.authentication = one.authentication.clone();
        engine.save_profile(one.clone()).await.unwrap();
        engine.save_profile(two.clone()).await.unwrap();
        let serialized = serde_json::to_string(&engine.list_profiles().await.unwrap()).unwrap();
        assert!(!serialized.contains(secret));
        assert!(serialized.contains("shared"));
        engine.delete_profile(one.id).await.unwrap();
        assert_eq!(vault.get("shared").unwrap(), secret);
        engine.delete_credential("shared".into()).await.unwrap();
        assert_eq!(vault.get("shared").unwrap(), secret);
        engine.delete_profile(two.id).await.unwrap();
        assert!(matches!(
            vault.get("shared"),
            Err(CredentialStoreError::NotFound)
        ));
    }

    #[tokio::test]
    async fn credential_vault_errors_never_include_secrets() {
        struct FailingVault;
        impl CredentialStore for FailingVault {
            fn set(&self, _id: &str, _secret: &str) -> Result<(), CredentialStoreError> {
                Err(CredentialStoreError::Unavailable)
            }
            fn get(&self, _id: &str) -> Result<String, CredentialStoreError> {
                Err(CredentialStoreError::Unavailable)
            }
            fn delete(&self, _id: &str) -> Result<(), CredentialStoreError> {
                Err(CredentialStoreError::Unavailable)
            }
        }
        let engine = CoreEngine::new(
            CoreConfig::new(BackendRegistry::default())
                .unwrap()
                .with_credential_store(Arc::new(FailingVault)),
        )
        .unwrap();
        let error = engine
            .set_credential("id".into(), "must-not-leak".into())
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("must-not-leak"));
    }

    #[derive(Default)]
    struct Calls {
        dirs: AtomicUsize,
        renames: AtomicUsize,
        deletes: AtomicUsize,
        uploads_started: AtomicUsize,
        active: AtomicUsize,
        open_backend: AtomicUsize,
    }
    struct MockBackend {
        calls: Arc<Calls>,
        backend_id: usize,
    }
    struct MockSession {
        calls: Arc<Calls>,
    }
    #[derive(Default)]
    struct RecordingDiscovery(std::sync::Mutex<DiscoverySources>);
    #[async_trait]
    impl HostDiscovery for RecordingDiscovery {
        async fn discover_hosts(&self, files: &[PathBuf]) -> DiscoveryResult<Vec<DiscoveredHost>> {
            self.0.lock().unwrap().additional_config_files = files.to_vec();
            Ok(Vec::new())
        }
        async fn discover_private_keys(&self, files: &[PathBuf]) -> DiscoveryResult<Vec<PathBuf>> {
            self.0.lock().unwrap().additional_key_files = files.to_vec();
            Ok(files.to_vec())
        }
    }
    #[async_trait]
    impl ProtocolBackend for MockBackend {
        async fn connect(
            &self,
            _: &ConnectionProfile,
        ) -> Result<Box<dyn ProtocolSession>, ProtocolError> {
            if self.backend_id == 1 {
                self.calls.open_backend.fetch_add(1, Ordering::SeqCst);
            }
            Ok(Box::new(MockSession {
                calls: self.calls.clone(),
            }))
        }
    }
    #[async_trait]
    impl ProtocolSession for MockSession {
        async fn list(&self, path: &RemotePath) -> Result<Vec<RemoteEntry>, ProtocolError> {
            Ok(vec![RemoteEntry {
                name: "listed".into(),
                path: path.clone(),
                kind: crate::model::RemoteEntryKind::File,
                size_bytes: Some(1),
                modified_unix_seconds: None,
                permissions: None,
            }])
        }
        async fn create_directory(&self, _: &RemotePath) -> Result<(), ProtocolError> {
            self.calls.dirs.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn rename(&self, _: &RemotePath, _: &RemotePath) -> Result<(), ProtocolError> {
            self.calls.renames.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn delete(&self, _: &RemotePath) -> Result<(), ProtocolError> {
            self.calls.deletes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn upload(&self, _: &std::path::Path, _: &RemotePath) -> Result<(), ProtocolError> {
            Ok(())
        }
        async fn download(&self, _: &RemotePath, _: &std::path::Path) -> Result<(), ProtocolError> {
            Ok(())
        }
        async fn upload_with_context(
            &self,
            _: &std::path::Path,
            _: &RemotePath,
            context: &TransferContext,
        ) -> Result<(), ProtocolError> {
            self.calls.uploads_started.fetch_add(1, Ordering::SeqCst);
            self.calls.active.fetch_add(1, Ordering::SeqCst);
            let result = async {
                for n in 1..=20 {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    context.check_cancelled()?;
                    context.report(n * 100);
                }
                Ok(())
            }
            .await;
            self.calls.active.fetch_sub(1, Ordering::SeqCst);
            result
        }
    }

    fn config(calls: Arc<Calls>) -> CoreConfig {
        let mut backends = BackendRegistry::default();
        for backend in [SftpBackend::Embedded, SftpBackend::OpenSsh] {
            backends.register(
                BackendKey {
                    protocol: Protocol::Sftp,
                    sftp_backend: Some(backend),
                },
                Arc::new(MockBackend {
                    calls: calls.clone(),
                    backend_id: if backend == SftpBackend::OpenSsh {
                        1
                    } else {
                        0
                    },
                }),
            );
        }
        backends.register(
            BackendKey {
                protocol: Protocol::Ftp,
                sftp_backend: None,
            },
            Arc::new(MockBackend {
                calls,
                backend_id: 0,
            }),
        );
        CoreConfig::new(backends)
            .unwrap()
            .with_profile_store(Arc::new(crate::profile_store::MemoryProfileStore::default()))
    }
    async fn wait_until(mut predicate: impl FnMut() -> bool) {
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !predicate() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn routes_protocol_neutral_operations_and_configured_sftp_backend() {
        let calls = Arc::new(Calls::default());
        let engine = CoreEngine::new(config(calls.clone())).unwrap();
        let mut profile = ConnectionProfile::new("host", Protocol::Sftp, "example.test");
        profile.sftp_backend = SftpBackend::OpenSsh;
        let id = profile.id;
        engine.save_profile(profile).await.unwrap();
        assert_eq!(
            engine
                .list_directory(id, RemotePath::from("/"))
                .await
                .unwrap()[0]
                .name,
            "listed"
        );
        engine
            .create_directory(id, RemotePath::from("/dir"))
            .await
            .unwrap();
        engine
            .rename(id, RemotePath::from("/a"), RemotePath::from("/b"))
            .await
            .unwrap();
        engine.delete(id, RemotePath::from("/b")).await.unwrap();
        assert_eq!(calls.open_backend.load(Ordering::SeqCst), 4);
        assert_eq!(calls.dirs.load(Ordering::SeqCst), 1);
        assert_eq!(calls.renames.load(Ordering::SeqCst), 1);
        assert_eq!(calls.deletes.load(Ordering::SeqCst), 1);
        engine.delete_profile(id).await.unwrap();
        assert!(engine.list_profiles().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn manual_discovery_sources_are_configurable_and_used() {
        let calls = Arc::new(Calls::default());
        let discovery = Arc::new(RecordingDiscovery::default());
        let engine = CoreEngine::new(config(calls).with_discovery(discovery.clone())).unwrap();
        let sources = DiscoverySources {
            additional_config_files: vec!["/manual/ssh_config".into()],
            additional_key_files: vec!["/manual/id_ed25519".into()],
        };
        engine.set_discovery_sources(sources.clone()).await.unwrap();
        assert_eq!(engine.discovery_sources().await.unwrap(), sources);
        engine.discover_hosts().await.unwrap();
        assert_eq!(
            engine.discover_private_keys().await.unwrap(),
            sources.additional_key_files
        );
        assert_eq!(*discovery.0.lock().unwrap(), sources);
    }

    #[tokio::test]
    async fn cancellation_keeps_running_slot_until_worker_stops_and_reports_progress() {
        let calls = Arc::new(Calls::default());
        let engine = CoreEngine::new(config(calls.clone()).with_queue_limits(QueueLimits {
            global_concurrency: 1,
            per_profile_concurrency: None,
        }))
        .unwrap();
        let profile = ConnectionProfile::new("host", Protocol::Ftp, "example.test");
        let id = profile.id;
        engine.save_profile(profile).await.unwrap();
        let first = engine
            .enqueue_transfer(
                id,
                "first".into(),
                RemotePath::from("/first"),
                TransferDirection::Upload,
            )
            .await
            .unwrap();
        wait_until(|| calls.uploads_started.load(Ordering::SeqCst) == 1).await;
        let second = engine
            .enqueue_transfer(
                id,
                "second".into(),
                RemotePath::from("/second"),
                TransferDirection::Upload,
            )
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(
            engine
                .list_jobs()
                .await
                .unwrap()
                .iter()
                .find(|j| j.id == second.id)
                .unwrap()
                .state,
            TransferJobState::Queued
        );
        engine.cancel_job(first.id).await.unwrap();
        assert_eq!(
            engine
                .list_jobs()
                .await
                .unwrap()
                .iter()
                .find(|j| j.id == first.id)
                .unwrap()
                .state,
            TransferJobState::Running
        );
        assert_eq!(
            engine
                .list_jobs()
                .await
                .unwrap()
                .iter()
                .find(|j| j.id == second.id)
                .unwrap()
                .state,
            TransferJobState::Queued
        );
        wait_until(|| calls.uploads_started.load(Ordering::SeqCst) == 2).await;
        wait_until(|| {
            engine
                .inner
                .queue
                .try_lock()
                .ok()
                .and_then(|queue| queue.get(second.id))
                .is_some_and(|job| job.progress.bytes_transferred > 0)
        })
        .await;
        let jobs = engine.list_jobs().await.unwrap();
        assert_eq!(
            jobs.iter().find(|j| j.id == first.id).unwrap().state,
            TransferJobState::Cancelled
        );
        assert!(
            jobs.iter()
                .find(|j| j.id == second.id)
                .unwrap()
                .progress
                .bytes_transferred
                > 0
        );
    }
}
