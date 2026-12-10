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

export interface TransferClient {
  listProfiles(): Promise<ConnectionProfile[]>;
  saveProfile(profile: ConnectionProfile): Promise<void>;
  deleteProfile(profileId: string): Promise<void>;
  discoverHosts(): Promise<DiscoveredHost[]>;
  listDirectory(profileId: string, path: string): Promise<RemoteEntry[]>;
  enqueueTransfer(profileId: string, localPath: string, remotePath: string, direction: TransferDirection): Promise<TransferJob>;
  listJobs(): Promise<TransferJob[]>;
  cancelJob(jobId: string): Promise<TransferJob>;
  setConcurrency(limit: number): Promise<TransferJob[]>;
}
