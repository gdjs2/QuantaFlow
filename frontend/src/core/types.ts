export type Protocol = "sftp" | "ftp" | "ftps";
export type SftpBackend = "embedded" | "openssh";
export type FtpsMode = "explicit" | "implicit" | "auto";
export type TransferDirection = "upload" | "download";
export type TransferStatus = "queued" | "running" | "completed" | "failed" | "cancelled";

export interface ConnectionProfile {
  id: string;
  name: string;
  host: string;
  port: number | null;
  username: string | null;
  protocol: Protocol;
  /** Embedded SFTP is the default. OpenSSH is an explicit advanced option. */
  sftpBackend: SftpBackend;
  /** Auto mode negotiates TLS only; it must never retry as plain FTP. */
  ftpsMode: FtpsMode;
  authentication?: { kind: string; [key: string]: unknown } | null;
  initialRemoteDirectory?: string | null;
  discovered?: boolean;
}

export interface DiscoveredHost {
  alias: string;
  hostname: string;
  port: number | null;
  username: string | null;
  identityFiles: string[];
  sourceFile: string;
}

/** Extra local SSH inputs to include when discovering hosts. */
export interface DiscoveryOptions {
  extraConfigPaths: string[];
  extraKeyPaths: string[];
}

export interface RemoteEntry {
  name: string;
  path: string;
  kind: "file" | "directory" | "symlink" | "other";
  size?: number;
  modifiedAt?: string;
}

export interface TransferJob {
  id: string;
  profileId: string;
  direction: TransferDirection;
  source: string;
  destination: string;
  status: TransferStatus;
  bytesTransferred: number;
  totalBytes?: number;
  error?: string;
}

export interface TransferRequest {
  profileId: string;
  direction: TransferDirection;
  source: string;
  destination: string;
}

export type UploadSource = { kind: "browser-file"; file: File } | { kind: "local-path"; path: string };

export interface TransferClient {
  listProfiles(): Promise<ConnectionProfile[]>;
  saveProfile(profile: ConnectionProfile): Promise<void>;
  deleteProfile(profileId: string): Promise<void>;
  discoverHosts(options?: DiscoveryOptions): Promise<DiscoveredHost[]>;
  discoverPrivateKeys(options?: DiscoveryOptions): Promise<string[]>;
  listDirectory(profileId: string, path: string): Promise<RemoteEntry[]>;
  enqueueUpload(profileId: string, source: UploadSource, remotePath: string): Promise<TransferJob>;
  enqueueDownload(profileId: string, remotePath: string, localPath?: string): Promise<TransferJob>;
  listJobs(): Promise<TransferJob[]>;
  cancelJob(jobId: string): Promise<TransferJob>;
  setConcurrency(limit: number): Promise<TransferJob[]>;
}
