use std::collections::BTreeMap;

use crate::model::{
    JobId, QueueLimits, QueueValidationError, TransferJob, TransferJobState, TransferProgress,
    TransferRequest,
};

#[derive(Debug)]
pub struct TransferQueue {
    limits: QueueLimits,
    jobs: BTreeMap<JobId, TransferJob>,
    sequence: Vec<JobId>,
}

impl TransferQueue {
    pub fn new(limits: QueueLimits) -> Result<Self, QueueValidationError> {
        Ok(Self {
            limits: limits.validate()?,
            jobs: BTreeMap::new(),
            sequence: Vec::new(),
        })
    }

    pub fn limits(&self) -> QueueLimits {
        self.limits
    }

    pub fn set_limits(&mut self, limits: QueueLimits) -> Result<(), QueueValidationError> {
        self.limits = limits.validate()?;
        self.schedule();
        Ok(())
    }

    pub fn enqueue(&mut self, request: TransferRequest) -> TransferJob {
        let id = JobId::new_v4();
        let job = TransferJob {
            id,
            request,
            state: TransferJobState::Queued,
            progress: TransferProgress {
                bytes_transferred: 0,
                total_bytes: None,
                bytes_per_second: None,
            },
        };
        self.sequence.push(id);
        self.jobs.insert(id, job);
        self.schedule();
        self.jobs[&id].clone()
    }

    pub fn get(&self, job_id: JobId) -> Option<TransferJob> {
        self.jobs.get(&job_id).cloned()
    }

    pub fn list(&self) -> Vec<TransferJob> {
        self.sequence
            .iter()
            .filter_map(|id| self.jobs.get(id).cloned())
            .collect()
    }

    pub fn cancel(&mut self, job_id: JobId) -> Option<TransferJob> {
        let job = self.jobs.get_mut(&job_id)?;
        if job.state == TransferJobState::Queued {
            job.state = TransferJobState::Cancelled;
        }
        self.schedule();
        self.get(job_id)
    }

    /// Complete a job and start the next queued job(s) allowed by current limits.
    pub fn complete(&mut self, job_id: JobId) -> Option<TransferJob> {
        let job = self.jobs.get_mut(&job_id)?;
        if job.state == TransferJobState::Running {
            job.state = TransferJobState::Completed;
        }
        self.schedule();
        self.get(job_id)
    }

    pub fn fail(&mut self, job_id: JobId, reason: impl Into<String>) -> Option<TransferJob> {
        let job = self.jobs.get_mut(&job_id)?;
        if job.state == TransferJobState::Running {
            job.state = TransferJobState::Failed(reason.into());
        }
        self.schedule();
        self.get(job_id)
    }

    pub fn cancel_running(&mut self, job_id: JobId) -> Option<TransferJob> {
        let job = self.jobs.get_mut(&job_id)?;
        if job.state == TransferJobState::Running {
            job.state = TransferJobState::Cancelled;
            self.schedule();
        }
        self.get(job_id)
    }

    pub fn progress(&mut self, job_id: JobId, bytes: u64, total: Option<u64>, rate: Option<u64>) {
        if let Some(job) = self.jobs.get_mut(&job_id) {
            if job.state == TransferJobState::Running {
                job.progress.bytes_transferred = bytes;
                job.progress.total_bytes = total;
                job.progress.bytes_per_second = rate;
            }
        }
    }

    fn schedule(&mut self) {
        loop {
            let running_global = self.running_count();
            if running_global >= self.limits.global_concurrency {
                return;
            }

            let next = self.sequence.iter().find_map(|id| {
                let job = self.jobs.get(id)?;
                if job.state != TransferJobState::Queued {
                    return None;
                }
                let profile_running = self
                    .jobs
                    .values()
                    .filter(|other| {
                        other.request.profile_id == job.request.profile_id
                            && other.state == TransferJobState::Running
                    })
                    .count();
                let per_profile_at_limit = self
                    .limits
                    .per_profile_concurrency
                    .is_some_and(|limit| profile_running >= limit);
                (!per_profile_at_limit).then_some(*id)
            });

            let Some(id) = next else { return };
            if let Some(job) = self.jobs.get_mut(&id) {
                job.state = TransferJobState::Running;
            }
        }
    }

    fn running_count(&self) -> usize {
        self.jobs
            .values()
            .filter(|job| job.state == TransferJobState::Running)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::model::{
        ConflictPolicy, ProfileId, QueueLimits, RemotePath, TransferDirection, TransferJobState,
        TransferRequest,
    };

    use super::TransferQueue;

    fn request(profile_id: ProfileId, name: &str) -> TransferRequest {
        TransferRequest {
            profile_id,
            direction: TransferDirection::Upload,
            recursive: false,
            local_path: PathBuf::from(name),
            remote_path: RemotePath::from(format!("/{name}")),
            conflict_policy: ConflictPolicy::Ask,
        }
    }

    #[test]
    fn queue_respects_global_concurrency_and_promotes_fifo() {
        let profile_id = ProfileId::new_v4();
        let mut queue = TransferQueue::new(QueueLimits {
            global_concurrency: 1,
            per_profile_concurrency: None,
        })
        .unwrap();

        let first = queue.enqueue(request(profile_id, "first"));
        let second = queue.enqueue(request(profile_id, "second"));
        assert_eq!(first.state, TransferJobState::Running);
        assert_eq!(second.state, TransferJobState::Queued);

        queue.complete(first.id).unwrap();
        assert_eq!(
            queue.get(second.id).unwrap().state,
            TransferJobState::Running
        );
    }

    #[test]
    fn cancelling_queued_job_does_not_consume_a_slot() {
        let profile_id = ProfileId::new_v4();
        let mut queue = TransferQueue::new(QueueLimits {
            global_concurrency: 1,
            per_profile_concurrency: Some(1),
        })
        .unwrap();
        let running = queue.enqueue(request(profile_id, "running"));
        let queued = queue.enqueue(request(profile_id, "queued"));

        assert_eq!(
            queue.cancel(queued.id).unwrap().state,
            TransferJobState::Cancelled
        );
        assert_eq!(
            queue.get(running.id).unwrap().state,
            TransferJobState::Running
        );
    }

    #[test]
    fn rejects_zero_concurrency() {
        assert!(
            TransferQueue::new(QueueLimits {
                global_concurrency: 0,
                per_profile_concurrency: None
            })
            .is_err()
        );
    }
}
