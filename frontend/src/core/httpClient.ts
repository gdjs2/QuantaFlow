import type { ConnectionProfile, DiscoveredHost, RemoteEntry, TransferClient, TransferDirection, TransferJob } from "./types";

interface WireProfile extends Omit<ConnectionProfile, "sftpBackend" | "ftpsMode" | "initialRemoteDirectory"> {
  sftp_backend: ConnectionProfile["sftpBackend"];
  ftps_mode: ConnectionProfile["ftpsMode"];
  initial_remote_directory: string | null;
}
interface WireEntry { name: string; path: string; kind: RemoteEntry["kind"]; size_bytes: number | null; modified_unix_seconds: number | null }
interface WireJob { id: string; request: { profile_id: string; direction: TransferDirection; local_path: string; remote_path: string }; state: { state: TransferJob["status"]; detail?: string }; progress: { bytes_transferred: number; total_bytes: number | null } }

const fromWireProfile = (profile: WireProfile): ConnectionProfile => ({ ...profile, sftpBackend: profile.sftp_backend, ftpsMode: profile.ftps_mode, initialRemoteDirectory: profile.initial_remote_directory });
const toWireProfile = (profile: ConnectionProfile): WireProfile => ({
  id: profile.id, name: profile.name, host: profile.host, port: profile.port, username: profile.username,
  protocol: profile.protocol, authentication: profile.authentication, sftp_backend: profile.sftpBackend,
  ftps_mode: profile.ftpsMode, initial_remote_directory: profile.initialRemoteDirectory ?? null,
});
const fromWireJob = (job: WireJob): TransferJob => ({
  id: job.id, profileId: job.request.profile_id, direction: job.request.direction,
  source: job.request.direction === "upload" ? job.request.local_path : job.request.remote_path,
  destination: job.request.direction === "upload" ? job.request.remote_path : job.request.local_path,
  status: job.state.state, bytesTransferred: job.progress.bytes_transferred,
  totalBytes: job.progress.total_bytes ?? undefined,
  error: job.state.state === "failed" ? job.state.detail : undefined,
});

/** Browser-mode adapter. The HTTP service calls the same Rust core in-process. */
export class HttpTransferClient implements TransferClient {
  constructor(private readonly baseUrl: string, private readonly token?: string) {}

  private async request<T>(operation: string, payload?: Record<string, unknown>): Promise<T> {
    const response = await fetch(`${this.baseUrl.replace(/\/$/, "")}/api/v1/core/${operation}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        ...(this.token ? { authorization: `Bearer ${this.token}` } : {}),
      },
      body: JSON.stringify(payload ?? {}),
    });
    if (!response.ok) throw new Error(`Service request failed (${response.status})`);
    return (await response.json()) as T;
  }

  listProfiles() {
    return this.request<WireProfile[]>("list_profiles").then((profiles) => profiles.map(fromWireProfile));
  }

  saveProfile(profile: ConnectionProfile) {
    return this.request<void>("save_profile", { profile: toWireProfile(profile) });
  }

  deleteProfile(profileId: string) {
    return this.request<void>("delete_profile", { profile_id: profileId });
  }

  discoverHosts() {
    return this.request<DiscoveredHost[]>("discover_hosts");
  }

  listDirectory(profileId: string, path: string) {
    return this.request<WireEntry[]>("remote/list", { profileId, path }).then((items) => items.map((item) => ({ name: item.name, path: item.path, kind: item.kind, size: item.size_bytes ?? undefined, modifiedAt: item.modified_unix_seconds ? new Date(item.modified_unix_seconds * 1000).toISOString() : undefined })));
  }

  enqueueTransfer(profileId: string, localPath: string, remotePath: string, direction: TransferDirection) {
    return this.request<WireJob>("enqueue_transfer", { profile_id: profileId, local_path: localPath, remote_path: remotePath, direction }).then(fromWireJob);
  }

  listJobs() {
    return this.request<WireJob[]>("list_jobs").then((jobs) => jobs.map(fromWireJob));
  }

  cancelJob(jobId: string) {
    return this.request<WireJob>("cancel_job", { job_id: jobId }).then(fromWireJob);
  }

  setConcurrency(limit: number) {
    return this.request<WireJob[]>("set_concurrency", { limit }).then((jobs) => jobs.map(fromWireJob));
  }
}
