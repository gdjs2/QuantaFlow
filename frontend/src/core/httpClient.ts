import type { ConnectionProfile, DiscoveredHost, RemoteEntry, TransferClient, TransferDirection, TransferJob } from "./types";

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
    return this.request<ConnectionProfile[]>("list_profiles");
  }

  discoverHosts() {
    return this.request<DiscoveredHost[]>("discover_hosts");
  }

  listDirectory(profileId: string, path: string) {
    return this.request<RemoteEntry[]>("remote/list", { profileId, path });
  }

  enqueueTransfer(profileId: string, localPath: string, remotePath: string, direction: TransferDirection) {
    return this.request<TransferJob>("enqueue_transfer", { profile_id: profileId, local_path: localPath, remote_path: remotePath, direction });
  }

  listJobs() {
    return this.request<TransferJob[]>("list_jobs");
  }

  cancelJob(jobId: string) {
    return this.request<TransferJob>("cancel_job", { job_id: jobId });
  }

  setConcurrency(limit: number) {
    return this.request<TransferJob[]>("set_concurrency", { limit });
  }
}
