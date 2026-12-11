import type {
  ConnectionProfile,
  DiscoveredHost,
  RemoteEntry,
  TransferClient,
  TransferJob,
} from "./types";

const profiles: ConnectionProfile[] = [
  {
    id: "demo-prod",
    name: "Production files",
    host: "files.example.net",
    username: "alex",
    protocol: "sftp",
    port: 22,
    sftpBackend: "embedded",
    ftpsMode: "explicit",
    authentication: { kind: "ssh_agent" },
    initialRemoteDirectory: "/",
  },
  {
    id: "demo-archive",
    name: "Archive server",
    host: "archive.example.net",
    username: "alex",
    protocol: "ftps",
    port: 21,
    sftpBackend: "embedded",
    ftpsMode: "auto",
    authentication: { kind: "anonymous" },
    initialRemoteDirectory: "/",
  },
];

const discovered: DiscoveredHost[] = [
  { alias: "build", hostname: "build.example.net", port: 22, username: "alex", identityFiles: ["~/.ssh/id_ed25519"], sourceFile: "~/.ssh/config" },
];

const entries: RemoteEntry[] = [
  { name: "..", path: "/", kind: "directory" },
  { name: "incoming", path: "/incoming", kind: "directory", modifiedAt: "2026-12-10T09:00:00.000Z" },
  { name: "reports", path: "/reports", kind: "directory", modifiedAt: "2026-12-09T09:00:00.000Z" },
  { name: "quarterly-summary.csv", path: "/quarterly-summary.csv", kind: "file", size: 245760, modifiedAt: "2026-12-08T09:00:00.000Z" },
  { name: "readme.txt", path: "/readme.txt", kind: "file", size: 1824, modifiedAt: "2026-12-04T09:00:00.000Z" },
];

const jobs: TransferJob[] = [
  {
    id: "job-01",
    profileId: "demo-prod",
    direction: "download",
    source: "/reports/monthly-report.pdf",
    destination: "~/Downloads/monthly-report.pdf",
    status: "running",
    bytesTransferred: 7_800_000,
    totalBytes: 12_000_000,
  },
  {
    id: "job-02",
    profileId: "demo-prod",
    direction: "upload",
    source: "~/Documents/backup.zip",
    destination: "/incoming/backup.zip",
    status: "queued",
    bytesTransferred: 0,
    totalBytes: 34_200_000,
  },
];

const delay = () => new Promise((resolve) => window.setTimeout(resolve, 100));

export const mockClient: TransferClient = {
  async listProfiles() {
    await delay();
    return structuredClone(profiles);
  },
  async saveProfile(profile) {
    await delay();
    const index = profiles.findIndex((candidate) => candidate.id === profile.id);
    if (index < 0) profiles.push(structuredClone(profile));
    else profiles[index] = structuredClone(profile);
  },
  async deleteProfile(profileId) {
    await delay();
    const index = profiles.findIndex((profile) => profile.id === profileId);
    if (index < 0) throw new Error(`Unknown connection profile: ${profileId}`);
    profiles.splice(index, 1);
  },
  async setCredential() { await delay(); },
  async deleteCredential() { await delay(); },
  async discoverHosts() {
    await delay();
    return structuredClone(discovered);
  },
  async discoverPrivateKeys(options) {
    await delay();
    return [...new Set([...discovered.flatMap((host) => host.identityFiles), ...(options?.extraKeyPaths ?? [])])];
  },
  async listDirectory() {
    await delay();
    return structuredClone(entries);
  },
  async listLocalDirectory(path) {
    await delay();
    const base = path.replace(/[\\/]+$/, "");
    const join = (name: string) => `${base}/${name}`;
    return [
      { name: "Documents", path: join("Documents"), kind: "directory" as const },
      { name: "example.txt", path: join("example.txt"), kind: "file" as const, size: 0 },
    ];
  },
  async enqueueUpload(profileId, source, remotePath) {
    await delay();
    const job: TransferJob = {
      id: crypto.randomUUID(),
      profileId,
      direction: "upload",
      source: source.kind === "local-path" ? source.path : source.file.name,
      destination: remotePath,
      status: "queued",
      bytesTransferred: 0,
    };
    jobs.unshift(job);
    return structuredClone(job);
  },
  async enqueueDownload(profileId, remotePath, localPath = remotePath.split("/").at(-1) ?? "download", recursive = false) {
    await delay();
    const job: TransferJob = {
      id: crypto.randomUUID(),
      profileId,
      direction: "download",
      source: remotePath,
      destination: localPath,
      status: "queued",
      bytesTransferred: 0,
      recursive,
    };
    jobs.unshift(job);
    return structuredClone(job);
  },
  async listJobs() {
    await delay();
    return structuredClone(jobs);
  },
  async cancelJob(jobId: string) {
    await delay();
    const job = jobs.find((candidate) => candidate.id === jobId);
    if (job && (job.status === "queued" || job.status === "running")) job.status = "cancelled";
    if (!job) throw new Error(`Unknown transfer job: ${jobId}`);
    return structuredClone(job);
  },
  async setConcurrency() {
    await delay();
    return structuredClone(jobs);
  },
};
