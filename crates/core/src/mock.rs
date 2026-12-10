use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use async_trait::async_trait;

use crate::{
    TransferQueue,
    api::{CoreApi, CoreError, CoreResult},
    model::{
        ConflictPolicy, ConnectionProfile, DiscoveredHost, JobId, ProfileId, QueueLimits,
        RemoteEntry, RemotePath, TransferDirection, TransferJob, TransferRequest,
    },
};

/// A deterministic in-memory core implementation for UI development and tests.
/// It does not connect to servers or perform file I/O.
pub struct InMemoryCore {
    profiles: Mutex<HashMap<ProfileId, ConnectionProfile>>,
    queue: Mutex<TransferQueue>,
}

impl Default for InMemoryCore {
    fn default() -> Self {
        Self::new(QueueLimits::default())
    }
}

impl InMemoryCore {
    pub fn new(limits: QueueLimits) -> Self {
        Self {
            profiles: Mutex::new(HashMap::new()),
            queue: Mutex::new(TransferQueue::new(limits).expect("default limits are valid")),
        }
    }
}

#[async_trait]
impl CoreApi for InMemoryCore {
    async fn list_profiles(&self) -> CoreResult<Vec<ConnectionProfile>> {
        let mut profiles = self
            .profiles
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .values()
            .cloned()
            .collect::<Vec<_>>();
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(profiles)
    }

    async fn save_profile(&self, profile: ConnectionProfile) -> CoreResult<()> {
        profile
            .validate()
            .map_err(|e| CoreError::InvalidProfile(e.to_string()))?;
        self.profiles
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .insert(profile.id, profile);
        Ok(())
    }

    async fn delete_profile(&self, profile_id: ProfileId) -> CoreResult<()> {
        let removed = self
            .profiles
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .remove(&profile_id);
        removed
            .map(|_| ())
            .ok_or(CoreError::ProfileNotFound(profile_id))
    }

    async fn list_directory(
        &self,
        profile_id: ProfileId,
        _path: RemotePath,
    ) -> CoreResult<Vec<RemoteEntry>> {
        if !self
            .profiles
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .contains_key(&profile_id)
        {
            return Err(CoreError::ProfileNotFound(profile_id));
        }
        Ok(Vec::new())
    }

    async fn discover_hosts(&self) -> CoreResult<Vec<DiscoveredHost>> {
        Ok(Vec::new())
    }

    async fn enqueue_transfer(
        &self,
        profile_id: ProfileId,
        local_path: PathBuf,
        remote_path: RemotePath,
        direction: TransferDirection,
    ) -> CoreResult<TransferJob> {
        if !self
            .profiles
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .contains_key(&profile_id)
        {
            return Err(CoreError::ProfileNotFound(profile_id));
        }
        let request = TransferRequest {
            profile_id,
            direction,
            local_path,
            remote_path,
            conflict_policy: ConflictPolicy::Ask,
        };
        Ok(self
            .queue
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .enqueue(request))
    }

    async fn list_jobs(&self) -> CoreResult<Vec<TransferJob>> {
        Ok(self
            .queue
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .list())
    }

    async fn cancel_job(&self, job_id: JobId) -> CoreResult<TransferJob> {
        self.queue
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .cancel(job_id)
            .ok_or(CoreError::JobNotFound(job_id))
    }

    async fn queue_limits(&self) -> CoreResult<QueueLimits> {
        Ok(self
            .queue
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .limits())
    }

    async fn set_queue_limits(&self, limits: QueueLimits) -> CoreResult<Vec<TransferJob>> {
        self.queue
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .set_limits(limits)
            .map_err(|e| CoreError::InvalidQueueLimits(e.to_string()))?;
        Ok(self
            .queue
            .lock()
            .map_err(|e| CoreError::Internal(e.to_string()))?
            .list())
    }

    async fn set_concurrency(&self, limit: usize) -> CoreResult<Vec<TransferJob>> {
        self.set_queue_limits(QueueLimits {
            global_concurrency: limit,
            per_profile_concurrency: None,
        })
        .await
    }
}
