import type { ConnectionProfile, DiscoveryOptions, RemoteEntry, TransferClient, TransferDirection, TransferJob, UploadSource } from "./types";
import { clearBrowserBearerToken, getBrowserBearerToken, requestBrowserBearerToken } from "./browserAuth";

interface WireProfile extends Omit<ConnectionProfile, "sftpBackend" | "ftpsMode" | "initialRemoteDirectory"> {
  sftp_backend: ConnectionProfile["sftpBackend"];
  ftps_mode: ConnectionProfile["ftpsMode"];
  initial_remote_directory: string | null;
}
interface WireEntry { name: string; path: string; kind: RemoteEntry["kind"]; size_bytes: number | null; modified_unix_seconds: number | null }
interface WireJob { id: string; request: { profile_id: string; direction: TransferDirection; local_path: string; remote_path: string; recursive?: boolean }; state: { state: TransferJob["status"]; detail?: string }; progress: { bytes_transferred: number; total_bytes: number | null } }
interface WireHost { alias: string; hostname: string; port: number | null; username: string | null; identity_files?: string[]; identityFiles?: string[]; source_file?: string; sourceFile?: string }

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
  recursive: job.request.recursive ?? false,
});

/** Browser-mode adapter. The HTTP service calls the same Rust core in-process. */
export class HttpTransferClient implements TransferClient {
  private readonly scheduledDownloads = new Set<string>();
  private readonly savedDownloads = new Set<string>();
  private readonly pendingDownloads = new Set<string>();
  constructor(private readonly baseUrl: string) {}

  private async fetchAuthorized(url: string, init: RequestInit): Promise<Response> {
    for (;;) {
      // Read the session token for every attempt so login/logout takes effect immediately.
      const token = getBrowserBearerToken();
      const headers = new Headers(init.headers);
      if (token) headers.set("authorization", `Bearer ${token}`);
      else headers.delete("authorization");
      const response = await fetch(url, { ...init, headers });
      if (response.status !== 401) return response;

      // A concurrent request may already have replaced this rejected token.
      if (getBrowserBearerToken() === token) clearBrowserBearerToken();
      const newerToken = getBrowserBearerToken();
      if (newerToken && newerToken !== token) continue;

      const submittedToken = await requestBrowserBearerToken();
      if (!submittedToken) return response;
    }
  }

  private async request<T>(operation: string, payload?: Record<string, unknown>): Promise<T> {
    const response = await this.fetchAuthorized(`${this.baseUrl.replace(/\/$/, "")}/api/v1/core/${operation}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(payload ?? {}),
    });
    if (!response.ok) {
      const body = await response.json().catch(() => null) as { error?: unknown } | null;
      if (body?.error === "private key passphrase required") {
        throw new Error("SFTP_PRIVATE_KEY_PASSPHRASE_REQUIRED");
      }
      throw new Error(`Service request failed (${response.status})`);
    }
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

  setCredential(credentialId: string, secret: string) { return this.request<void>("set_credential", { credential_id: credentialId, secret }); }
  deleteCredential(credentialId: string) { return this.request<void>("delete_credential", { credential_id: credentialId }); }

  discoverHosts(options?: DiscoveryOptions) {
    return this.request<WireHost[]>("discover_hosts", options ? {
      extra_config_paths: options.extraConfigPaths, extra_key_paths: options.extraKeyPaths,
    } : {}).then((hosts) => hosts.map((host) => ({
      alias: host.alias, hostname: host.hostname, port: host.port, username: host.username,
      identityFiles: host.identity_files ?? host.identityFiles ?? [], sourceFile: host.source_file ?? host.sourceFile ?? "",
    })));
  }

  discoverPrivateKeys(options?: DiscoveryOptions) {
    return this.request<string[]>("discover_private_keys", options ? {
      extra_config_paths: options.extraConfigPaths,
      extra_key_paths: options.extraKeyPaths,
    } : {});
  }

  listDirectory(profileId: string, path: string) {
    return this.request<WireEntry[]>("remote/list", { profileId, path }).then((items) => items.map((item) => ({ name: item.name, path: item.path, kind: item.kind, size: item.size_bytes ?? undefined, modifiedAt: item.modified_unix_seconds ? new Date(item.modified_unix_seconds * 1000).toISOString() : undefined })));
  }

  async listLocalDirectory(_path: string): Promise<RemoteEntry[]> {
    throw new Error("Local directory listing is available only in the desktop app.");
  }

  async enqueueUpload(profileId: string, source: UploadSource, remotePath: string, recursive = false) {
    if (recursive) throw new Error("Recursive local folder uploads are available only in the desktop app.");
    if (source.kind !== "browser-file") throw new Error("Browser uploads require a selected file.");
    // Browser service transfer contract: multipart POST /api/v1/transfers with
    // profileId, direction=upload, remotePath and the selected browser file.
    const body = new FormData();
    body.set("profileId", profileId);
    body.set("direction", "upload");
    body.set("remotePath", remotePath);
    body.set("file", source.file, source.file.name);
    const response = await this.fetchAuthorized(`${this.baseUrl.replace(/\/$/, "")}/api/v1/transfers`, {
      method: "POST", body,
    });
    if (!response.ok) throw new Error(`Service request failed (${response.status})`);
    return fromWireJob(await response.json() as WireJob);
  }

  async enqueueDownload(profileId: string, remotePath: string, _localPath?: string, recursive = false) {
    if (recursive) throw new Error("Directory downloads are available only in the desktop app.");
    // Browser downloads omit a local path; the completed job is fetched as a
    // Blob from GET /api/v1/transfers/{jobId}/download and saved by the browser.
    const response = await this.fetchAuthorized(`${this.baseUrl.replace(/\/$/, "")}/api/v1/transfers`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ profileId, direction: "download", remotePath }),
    });
    if (!response.ok) throw new Error(`Service request failed (${response.status})`);
    const job = fromWireJob(await response.json() as WireJob);
    this.scheduledDownloads.add(job.id);
    return job;
  }

  async listJobs() {
    const jobs = (await this.request<WireJob[]>("list_jobs")).map(fromWireJob);
    await Promise.all(jobs.filter((job) => this.scheduledDownloads.has(job.id) && job.direction === "download" && job.status === "completed").map((job) => this.saveCompletedDownload(job)));
    return jobs;
  }

  private async saveCompletedDownload(job: TransferJob) {
    if (this.savedDownloads.has(job.id) || this.pendingDownloads.has(job.id)) return;
    this.pendingDownloads.add(job.id);
    try {
      const response = await this.fetchAuthorized(`${this.baseUrl.replace(/\/$/, "")}/api/v1/transfers/${encodeURIComponent(job.id)}/download`, {});
      if (!response.ok) throw new Error(`Download failed (${response.status})`);
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = job.source.split("/").filter(Boolean).at(-1) || "download";
      anchor.style.display = "none";
      document.body.append(anchor);
      anchor.click();
      anchor.remove();
      URL.revokeObjectURL(url);
      this.savedDownloads.add(job.id);
    } finally {
      this.pendingDownloads.delete(job.id);
    }
  }

  cancelJob(jobId: string) {
    return this.request<WireJob>("cancel_job", { job_id: jobId }).then(fromWireJob);
  }

  setConcurrency(limit: number) {
    return this.request<WireJob[]>("set_concurrency", { limit }).then((jobs) => jobs.map(fromWireJob));
  }
}
