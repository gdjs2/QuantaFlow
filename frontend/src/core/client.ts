import { invoke } from "@tauri-apps/api/core";
import type { ConnectionProfile, DiscoveredHost, DiscoveryOptions, RemoteEntry, TransferClient, TransferDirection, TransferJob, UploadSource } from "./types";

/** Mirrors the serde-tagged request enum at the desktop IPC boundary. */
export type CoreRequest =
  | { operation: "list_profiles" }
  | { operation: "save_profile"; profile: WireProfile }
  | { operation: "delete_profile"; profile_id: string }
  | { operation: "set_credential"; credential_id: string; secret: string }
  | { operation: "delete_credential"; credential_id: string }
  | { operation: "discover_hosts" }
  | { operation: "set_discovery_sources"; sources: { additional_config_files: string[]; additional_key_files: string[] } }
  | { operation: "discover_private_keys" }
  | { operation: "list_directory"; profile_id: string; path: string }
  | { operation: "list_local_directory"; path: string }
  | { operation: "enqueue_transfer"; profile_id: string; local_path: string; remote_path: string; direction: TransferDirection; recursive?: boolean }
  | { operation: "list_jobs" }
  | { operation: "cancel_job"; job_id: string }
  | { operation: "set_concurrency"; limit: number };

interface WireProfile extends Omit<ConnectionProfile, "sftpBackend" | "ftpsMode" | "initialRemoteDirectory"> {
  sftp_backend: ConnectionProfile["sftpBackend"];
  ftps_mode: ConnectionProfile["ftpsMode"];
  initial_remote_directory: string | null;
}

interface WireHost {
  alias: string;
  hostname: string;
  port: number | null;
  username: string | null;
  identity_files: string[];
  source_file: string;
}

interface WireEntry {
  name: string;
  path: string;
  kind: RemoteEntry["kind"];
  size_bytes: number | null;
  modified_unix_seconds: number | null;
}

interface WireJob {
  id: string;
  request: { profile_id: string; direction: TransferDirection; local_path: string; remote_path: string; recursive?: boolean };
  state: { state: TransferJob["status"]; detail?: string };
  progress: { bytes_transferred: number; total_bytes: number | null };
}

const fromWireProfile = (profile: WireProfile): ConnectionProfile => ({
  ...profile,
  sftpBackend: profile.sftp_backend,
  ftpsMode: profile.ftps_mode,
  initialRemoteDirectory: profile.initial_remote_directory,
});

const fromWireJob = (job: WireJob): TransferJob => ({
  id: job.id,
  profileId: job.request.profile_id,
  direction: job.request.direction,
  source: job.request.direction === "upload" ? job.request.local_path : job.request.remote_path,
  destination: job.request.direction === "upload" ? job.request.remote_path : job.request.local_path,
  status: job.state.state,
  bytesTransferred: job.progress.bytes_transferred,
  totalBytes: job.progress.total_bytes ?? undefined,
  error: job.state.detail,
  recursive: job.request.recursive ?? false,
});

/** Calls Rust core commands in-process through Tauri IPC; it never launches the CLI. */
export class TauriTransferClient implements TransferClient {
  private request<T>(request: CoreRequest): Promise<T> {
    return invoke<T>("core_request", { request });
  }

  async listProfiles() {
    return (await this.request<WireProfile[]>({ operation: "list_profiles" })).map(fromWireProfile);
  }

  async saveProfile(profile: ConnectionProfile) {
    await this.request<void>({ operation: "save_profile", profile: {
      id: profile.id, name: profile.name, host: profile.host, port: profile.port,
      username: profile.username, protocol: profile.protocol, authentication: profile.authentication,
      sftp_backend: profile.sftpBackend, ftps_mode: profile.ftpsMode,
      initial_remote_directory: profile.initialRemoteDirectory ?? null,
    } as WireProfile });
  }

  async deleteProfile(profileId: string) {
    await this.request<void>({ operation: "delete_profile", profile_id: profileId });
  }

  setCredential(credentialId: string, secret: string) { return this.request<void>({ operation: "set_credential", credential_id: credentialId, secret }); }
  deleteCredential(credentialId: string) { return this.request<void>({ operation: "delete_credential", credential_id: credentialId }); }

  async discoverHosts(options?: DiscoveryOptions): Promise<DiscoveredHost[]> {
    await this.setDiscoveryOptions(options);
    return (await this.request<WireHost[]>({ operation: "discover_hosts" })).map((host) => ({
      alias: host.alias,
      hostname: host.hostname,
      port: host.port,
      username: host.username,
      identityFiles: host.identity_files,
      sourceFile: host.source_file,
    }));
  }

  async discoverPrivateKeys(options?: DiscoveryOptions) {
    await this.setDiscoveryOptions(options);
    return this.request<string[]>({ operation: "discover_private_keys" });
  }

  private async setDiscoveryOptions(options?: DiscoveryOptions) {
    if (!options) return;
    await this.request<void>({
      operation: "set_discovery_sources",
      sources: {
        additional_config_files: options.extraConfigPaths,
        additional_key_files: options.extraKeyPaths,
      },
    });
  }

  async listDirectory(profileId: string, path: string) {
    const items = await this.request<WireEntry[]>({ operation: "list_directory", profile_id: profileId, path });
    return items.map((item) => ({
      name: item.name,
      path: item.path,
      kind: item.kind,
      size: item.size_bytes ?? undefined,
      modifiedAt: item.modified_unix_seconds ? new Date(item.modified_unix_seconds * 1000).toISOString() : undefined,
    }));
  }

  async listLocalDirectory(path: string) {
    const items = await this.request<WireEntry[]>({ operation: "list_local_directory", path });
    return items.map((item) => ({
      name: item.name,
      path: item.path,
      kind: item.kind,
      size: item.size_bytes ?? undefined,
      modifiedAt: item.modified_unix_seconds != null ? new Date(item.modified_unix_seconds * 1000).toISOString() : undefined,
    }));
  }

  async enqueueUpload(profileId: string, source: UploadSource, remotePath: string, recursive = false) {
    if (source.kind !== "local-path") throw new Error("Desktop uploads require a local file path.");
    const job = await this.request<WireJob>({ operation: "enqueue_transfer", profile_id: profileId, local_path: source.path, remote_path: remotePath, direction: "upload", recursive });
    return fromWireJob(job);
  }

  async enqueueDownload(profileId: string, remotePath: string, localPath?: string, recursive = false) {
    if (!localPath) throw new Error("Desktop downloads require a local destination path.");
    const job = await this.request<WireJob>({ operation: "enqueue_transfer", profile_id: profileId, local_path: localPath, remote_path: remotePath, direction: "download", recursive });
    return fromWireJob(job);
  }

  async listJobs() {
    return (await this.request<WireJob[]>({ operation: "list_jobs" })).map(fromWireJob);
  }

  async cancelJob(jobId: string) {
    return fromWireJob(await this.request<WireJob>({ operation: "cancel_job", job_id: jobId }));
  }

  async setConcurrency(limit: number) {
    return (await this.request<WireJob[]>({ operation: "set_concurrency", limit })).map(fromWireJob);
  }
}
