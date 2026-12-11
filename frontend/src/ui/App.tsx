import { useEffect, useMemo, useState, type FormEvent } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { ConnectionDialog, createDefaultConnectionProfile, type ConnectionDialogLabel, type ConnectionDialogSubmission } from "./ConnectionDialog";
import { FilePane, type FilePaneLabels } from "./FilePane";
import { SettingsDialog, type SettingsDialogLabel, type SettingsDialogValues } from "./SettingsDialog";
import { BROWSER_AUTH_CHANGED_EVENT, BROWSER_AUTH_REQUIRED_EVENT, cancelBrowserBearerPrompt, clearBrowserBearerToken, hasBrowserBearerToken, submitBrowserBearerToken } from "../core/browserAuth";
import { createTransferClient } from "../core/createClient";
import type { ConnectionProfile, RemoteEntry, SftpBackend, TransferClient, TransferDirection, TransferJob } from "../core/types";

const client: TransferClient = createTransferClient();

type AppSection = "home" | "connections" | "workspace" | "transfers";
type Appearance = "system" | "light" | "dark";
type LocalItem = { entry: RemoteEntry; source: string; file?: File };
type LocalPaneEntry = RemoteEntry & { source: string; file?: File };

function loadPreference<T extends string>(key: string, fallback: T, options: readonly T[]): T {
  try {
    const value = window.localStorage.getItem(key);
    return options.includes(value as T) ? value as T : fallback;
  } catch { return fallback; }
}

function loadRecentConnections(): string[] {
  try {
    const value: unknown = JSON.parse(window.localStorage.getItem("quantaflow-recent-connections") ?? "[]");
    return Array.isArray(value) && value.every((id) => typeof id === "string") ? value : [];
  } catch { return []; }
}

function loadConcurrency(): number {
  try {
    const value = Number(window.localStorage.getItem("quantaflow-transfer-concurrency"));
    return Number.isInteger(value) && value >= 1 && value <= 8 ? value : 2;
  } catch { return 2; }
}

function requiresPrivateKeyPassphrase(reason: unknown): boolean {
  const message = typeof reason === "string"
    ? reason
    : reason instanceof Error
      ? reason.message
      : reason && typeof reason === "object" && "message" in reason && typeof reason.message === "string"
        ? reason.message
        : "";
  const normalized = message.trim().replace(/^error:\s*/i, "").toLowerCase();
  return normalized.includes("sftp_private_key_passphrase_required")
    || normalized === "private key passphrase required";
}

function loadPaths(key: string): string[] {
  try {
    const value: unknown = JSON.parse(window.localStorage.getItem(key) ?? "[]");
    return Array.isArray(value) && value.every((path) => typeof path === "string") ? value : [];
  } catch {
    return [];
  }
}

function storePaths(key: string, paths: string[]) {
  try { window.localStorage.setItem(key, JSON.stringify(paths)); } catch { /* discovery paths remain available until this session ends */ }
}

function formatBytes(bytes?: number): string {
  if (bytes === undefined) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024; let index = 0;
  while (value >= 1024 && index < units.length - 1) { value /= 1024; index++; }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[index]}`;
}

function StatusPill({ status }: { status: TransferJob["status"] }) {
  const { t } = useTranslation();
  return <span className={`status status-${status}`}>{t(`status.${status}`)}</span>;
}

const paneLabels = (t: ReturnType<typeof useTranslation>["t"]): FilePaneLabels => ({
  ariaLabel: t("files.aria"), currentDirectory: t("files.currentDirectory"), name: t("files.name"), modified: t("files.modified"), size: t("files.size"), kind: t("files.kind"), search: t("files.filter"), searchPlaceholder: t("files.filter"),
  listView: t("files.listView"), gridView: t("files.gridView"), loading: t("files.loading"), noMatches: t("files.noMatches"),
  actions: t("files.actions"), closeActions: t("files.closeActions"), folder: t("files.folder"), file: t("files.file"),
  item: t("files.item"), items: t("files.itemsWord"), noActions: t("files.noActions"), download: t("files.download"), upload: t("files.upload"), viewMode: t("files.viewMode"), filesAndFolders: t("files.filesAndFolders"),
});

export default function App() {
  const { t, i18n } = useTranslation();
  const [profiles, setProfiles] = useState<ConnectionProfile[]>([]);
  const [selectedId, setSelectedId] = useState("");
  const [section, setSection] = useState<AppSection>("home");
  const [recentIds, setRecentIds] = useState<string[]>(loadRecentConnections);
  const [appearance, setAppearance] = useState<Appearance>(() => loadPreference<Appearance>("quantaflow-appearance", "system", ["system", "light", "dark"]));
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsDraft, setSettingsDraft] = useState<SettingsDialogValues | null>(null);
  const [settingsBaseline, setSettingsBaseline] = useState<SettingsDialogValues | null>(null);
  const [queueExpanded, setQueueExpanded] = useState(true);
  const [queueTab, setQueueTab] = useState<"active" | "completed" | "failed">("active");
  const [localDirectoryPath, setLocalDirectoryPath] = useState("");
  const [localItems, setLocalItems] = useState<LocalItem[]>([]);
  const [entries, setEntries] = useState<RemoteEntry[]>([]);
  const [selectedRemoteEntry, setSelectedRemoteEntry] = useState<RemoteEntry | null>(null);
  const [jobs, setJobs] = useState<TransferJob[]>([]);
  const [directory, setDirectory] = useState("/");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(true);
  const [directoryBusy, setDirectoryBusy] = useState(false);
  const [localDirectoryBusy, setLocalDirectoryBusy] = useState(false);
  const [directoryRevision, setDirectoryRevision] = useState(0);
  const [profileForm, setProfileForm] = useState<ConnectionProfile | null>(null);
  const [credentialSecret, setCredentialSecret] = useState("");
  const [passphraseSecret, setPassphraseSecret] = useState("");
  const [storePassphrase, setStorePassphrase] = useState(false);
  const [passphrasePromptProfile, setPassphrasePromptProfile] = useState<ConnectionProfile | null>(null);
  const [passphrasePromptInput, setPassphrasePromptInput] = useState("");
  const [storePromptPassphrase, setStorePromptPassphrase] = useState(false);
  const [passphrasePromptError, setPassphrasePromptError] = useState("");
  const [deleteTarget, setDeleteTarget] = useState<ConnectionProfile | null>(null);
  const [transferDirection, setTransferDirection] = useState<TransferDirection | null>(null);
  const [transferIsDirectory, setTransferIsDirectory] = useState(false);
  const [conflictTarget, setConflictTarget] = useState<RemoteEntry | null>(null);
  const [localPath, setLocalPath] = useState("");
  const [uploadFile, setUploadFile] = useState<File | null>(null);
  const [discoveredHosts, setDiscoveredHosts] = useState<Awaited<ReturnType<TransferClient["discoverHosts"]>>>([]);
  const [discoveredKeys, setDiscoveredKeys] = useState<string[]>([]);
  const [hostKeySelections, setHostKeySelections] = useState<Record<string, string>>({});
  const [extraConfigPaths, setExtraConfigPaths] = useState<string[]>(() => loadPaths("quantaflow-extra-ssh-configs"));
  const [extraKeyPaths, setExtraKeyPaths] = useState<string[]>(() => loadPaths("quantaflow-extra-ssh-keys"));
  const [remotePath, setRemotePath] = useState("");
  const [concurrency, setConcurrency] = useState(loadConcurrency);
  const [defaultSftpBackend, setDefaultSftpBackend] = useState<SftpBackend>(() => loadPreference<SftpBackend>("quantaflow-default-sftp-backend", "embedded", ["embedded", "openssh"]));
  const [askReplace, setAskReplace] = useState(() => { try { return window.localStorage.getItem("quantaflow-ask-replace") !== "false"; } catch { return true; } });
  const [preserveModificationTime, setPreserveModificationTime] = useState(() => { try { return window.localStorage.getItem("quantaflow-preserve-time") === "true"; } catch { return false; } });
  const [actionBusy, setActionBusy] = useState(false);
  const [authPromptOpen, setAuthPromptOpen] = useState(false);
  const [authBearerInput, setAuthBearerInput] = useState("");
  const [authPromptError, setAuthPromptError] = useState("");
  const [hasAuthToken, setHasAuthToken] = useState(() => !isTauri() && hasBrowserBearerToken());
  const selectedProfile = useMemo(() => profiles.find((profile) => profile.id === selectedId), [profiles, selectedId]);
  const localPaneEntries = useMemo<LocalPaneEntry[]>(() => localItems.map(({ entry, source, file }) => ({ ...entry, source, file })), [localItems]);
  const remotePaneEntries = entries;
  const recentProfiles = useMemo(() => recentIds.map((id) => profiles.find((profile) => profile.id === id)).filter((profile): profile is ConnectionProfile => Boolean(profile)), [profiles, recentIds]);
  const queuedJobs = useMemo(() => jobs.filter((job) => queueTab === "active" ? job.status === "queued" || job.status === "running" : queueTab === "completed" ? job.status === "completed" || job.status === "cancelled" : job.status === "failed"), [jobs, queueTab]);
  const runtimeLabel = isTauri() ? t("app.desktop") : import.meta.env.VITE_QUANTAFLOW_MODE === "mock" ? t("app.demo") : t("app.browser");

  useEffect(() => {
    document.documentElement.dataset.theme = settingsOpen && settingsDraft ? settingsDraft.appearance : appearance;
    try { window.localStorage.setItem("quantaflow-appearance", appearance); } catch { /* theme remains active for this window */ }
  }, [appearance, settingsOpen, settingsDraft]);
  useEffect(() => {
    const agent = navigator.userAgent.toLowerCase();
    const tauriPlatform = import.meta.env.TAURI_ENV_PLATFORM?.toLowerCase();
    document.documentElement.dataset.platform = tauriPlatform === "windows"
      ? "windows"
      : tauriPlatform === "macos" || tauriPlatform === "darwin"
        ? "macos"
        : tauriPlatform === "linux"
          ? "linux"
          : /macintosh|mac os/.test(agent) ? "macos" : /windows/.test(agent) ? "windows" : "linux";
  }, []);
  useEffect(() => { try { window.localStorage.setItem("quantaflow-recent-connections", JSON.stringify(recentIds)); } catch { /* recent connections are an optional convenience */ } }, [recentIds]);
  useEffect(() => { try { window.localStorage.setItem("quantaflow-default-sftp-backend", defaultSftpBackend); } catch { /* session default remains active */ } }, [defaultSftpBackend]);
  useEffect(() => { try { window.localStorage.setItem("quantaflow-ask-replace", String(askReplace)); } catch { /* session preference remains active */ } }, [askReplace]);
  useEffect(() => { try { window.localStorage.setItem("quantaflow-preserve-time", String(preserveModificationTime)); } catch { /* session preference remains active */ } }, [preserveModificationTime]);
  useEffect(() => { try { window.localStorage.setItem("quantaflow-transfer-concurrency", String(concurrency)); } catch { /* session preference remains active */ } }, [concurrency]);

  async function refresh() {
    setBusy(true); setError("");
    try {
      const [savedProfiles, currentJobs] = await Promise.all([client.listProfiles(), client.listJobs()]);
      setProfiles(savedProfiles); setSelectedId((current) => savedProfiles.some((profile) => profile.id === current) ? current : ""); setJobs(currentJobs);
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.loadFailed")); }
    finally { setBusy(false); }
  }

  useEffect(() => { void refresh(); }, []);
  useEffect(() => {
    if (isTauri()) return;
    const onAuthRequired = () => { setAuthPromptOpen(true); setAuthBearerInput(""); setAuthPromptError(""); };
    const onAuthChanged = () => setHasAuthToken(hasBrowserBearerToken());
    window.addEventListener(BROWSER_AUTH_REQUIRED_EVENT, onAuthRequired);
    window.addEventListener(BROWSER_AUTH_CHANGED_EVENT, onAuthChanged);
    return () => {
      window.removeEventListener(BROWSER_AUTH_REQUIRED_EVENT, onAuthRequired);
      window.removeEventListener(BROWSER_AUTH_CHANGED_EVENT, onAuthChanged);
      cancelBrowserBearerPrompt();
    };
  }, []);
  useEffect(() => { storePaths("quantaflow-extra-ssh-configs", extraConfigPaths); }, [extraConfigPaths]);
  useEffect(() => { storePaths("quantaflow-extra-ssh-keys", extraKeyPaths); }, [extraKeyPaths]);
  useEffect(() => {
    if (!selectedProfile) { setEntries([]); return; }
    let active = true; setEntries([]); setDirectoryBusy(true); setError("");
    void client.listDirectory(selectedProfile.id, directory).then((items) => { if (active) setEntries(items); }).catch((reason: unknown) => {
      if (!active) return;
      if (requiresPrivateKeyPassphrase(reason) && selectedProfile.protocol === "sftp" && selectedProfile.sftpBackend === "embedded" && selectedProfile.authentication?.kind === "private_key") {
        setPassphrasePromptProfile(selectedProfile); setPassphrasePromptInput(""); setStorePromptPassphrase(Boolean(selectedProfile.authentication?.kind === "private_key" && selectedProfile.authentication.passphrase_credential_id && !selectedProfile.authentication.passphrase_credential_id.startsWith("session:"))); setPassphrasePromptError("");
      } else {
        setError(reason instanceof Error ? reason.message : t("notice.listFailed"));
      }
    }).finally(() => { if (active) setDirectoryBusy(false); });
    return () => { active = false; };
  }, [selectedId, directory, directoryRevision]);
  useEffect(() => {
    if (!jobs.some((job) => job.status === "queued" || job.status === "running")) return;
    let active = true;
    const timer = window.setInterval(() => {
      void client.listJobs().then((currentJobs) => { if (active) setJobs(currentJobs); }).catch((reason: unknown) => { if (active) setError(reason instanceof Error ? reason.message : t("notice.loadFailed")); });
    }, 1500);
    return () => { active = false; window.clearInterval(timer); };
  }, [jobs]);

  function connectProfile(profile: ConnectionProfile) {
    setSelectedRemoteEntry(null);
    setSelectedId(profile.id);
    setDirectory(profile.initialRemoteDirectory || "/");
    setDirectoryRevision((value) => value + 1);
    setSection("workspace");
    setRecentIds((ids) => [profile.id, ...ids.filter((id) => id !== profile.id)].slice(0, 8));
  }

  function beginNewProfile() {
    setCredentialSecret(""); setPassphraseSecret(""); setStorePassphrase(false);
    setProfileForm({ ...createDefaultConnectionProfile(), sftpBackend: defaultSftpBackend });
  }

  function openSettings() {
    const values: SettingsDialogValues = { appearance, language: i18n.resolvedLanguage === "zh-CN" ? "zh-CN" : "en", transfer: { concurrency, overwrite: askReplace, preserveTime: preserveModificationTime }, sftpBackend: defaultSftpBackend, extraConfigPaths, extraKeyPaths };
    setSettingsBaseline(values); setSettingsDraft(values);
    setSettingsOpen(true);
  }

  function closeSettings() {
    if (settingsBaseline) { setAppearance(settingsBaseline.appearance); void i18n.changeLanguage(settingsBaseline.language); }
    setSettingsOpen(false); setSettingsDraft(null); setSettingsBaseline(null);
  }

  function addSettingsPath(kind: "config" | "key", path: string) {
    setSettingsDraft((values) => {
      if (!values) return values;
      return kind === "config"
        ? { ...values, extraConfigPaths: [...new Set([...values.extraConfigPaths, path])] }
        : { ...values, extraKeyPaths: [...new Set([...values.extraKeyPaths, path])] };
    });
  }

  function removeSettingsPath(kind: "config" | "key", path: string) {
    setSettingsDraft((values) => {
      if (!values) return values;
      return kind === "config"
        ? { ...values, extraConfigPaths: values.extraConfigPaths.filter((item) => item !== path) }
        : { ...values, extraKeyPaths: values.extraKeyPaths.filter((item) => item !== path) };
    });
  }

  async function saveSettings(values: SettingsDialogValues) {
    setActionBusy(true); setError("");
    try {
      setJobs(await client.setConcurrency(values.transfer.concurrency));
      setConcurrency(values.transfer.concurrency); setAskReplace(values.transfer.overwrite); setPreserveModificationTime(values.transfer.preserveTime);
      setDefaultSftpBackend(values.sftpBackend); setAppearance(values.appearance); setExtraConfigPaths(values.extraConfigPaths); setExtraKeyPaths(values.extraKeyPaths);
      await i18n.changeLanguage(values.language);
      setSettingsOpen(false); setSettingsDraft(null); setSettingsBaseline(null); setNotice(t("settings.saved"));
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.settingsFailed")); }
    finally { setActionBusy(false); }
  }

  async function chooseLocalFiles() {
    if (!isTauri()) return;
    try {
      const selected = await openFileDialog({ multiple: true, directory: false });
      const paths = typeof selected === "string" ? [selected] : selected ?? [];
      const items = paths.map((path): LocalItem => {
        const name = path.split(/[\\/]/).at(-1) || path;
        return { source: path, entry: { name, path, kind: "file" } };
      });
      if (items.length) {
        setLocalItems((current) => [...items, ...current.filter((item) => !paths.includes(item.source))]);
        const firstParent = paths[0].replace(/[\\/][^\\/]+$/, "");
        setLocalDirectoryPath(firstParent);
      }
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.filePickerFailed")); }
  }

  async function navigateLocalDirectory(path: string) {
    if (!isTauri()) { setLocalDirectoryPath(path); return; }
    setLocalDirectoryBusy(true); setError("");
    try {
      const localEntries = await client.listLocalDirectory(path || "/");
      setLocalDirectoryPath(path || "/");
      setLocalItems(localEntries.map((entry) => ({ entry, source: entry.path })));
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.localListFailed")); }
    finally { setLocalDirectoryBusy(false); }
  }

  async function chooseLocalFolder() {
    if (!isTauri()) { setNotice(t("files.browserFolderAccess")); return; }
    try { const selected = await openFileDialog({ directory: true, multiple: false }); if (typeof selected === "string") await navigateLocalDirectory(selected); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.filePickerFailed")); }
  }

  function addBrowserFiles(files: FileList | null) {
    if (!files?.length) return;
    const items = Array.from(files).map((file): LocalItem => ({
      source: file.name,
      file,
      entry: { name: file.name, path: file.name, kind: "file", size: file.size, modifiedAt: new Date(file.lastModified).toISOString() },
    }));
    setLocalItems((current) => [...items, ...current.filter((item) => !items.some((next) => next.source === item.source))]);
    setLocalDirectoryPath(t("files.browserLocalFiles"));
  }

  function openTransfer(direction: TransferDirection, entry?: RemoteEntry, localItem?: LocalItem) {
    setTransferDirection(direction);
    setTransferIsDirectory(entry?.kind === "directory");
    setRemotePath(direction === "download" && entry ? entry.path : joinRemote(directory, entry?.name ?? ""));
    setLocalPath(direction === "upload" && localItem && isTauri() ? localItem.source : "");
    setUploadFile(direction === "upload" ? localItem?.file ?? null : null);
  }

  async function chooseLocalPath() {
    if (!transferDirection) return;
    try {
      if (transferDirection === "upload") {
        if (transferIsDirectory) {
          const selected = await openFileDialog({ multiple: false, directory: true });
          if (typeof selected === "string") {
            setLocalPath(selected);
            const folderName = selected.replace(/[\\/]+$/, "").split(/[\\/]/).at(-1) || "";
            setRemotePath((path) => !path || path === directory ? joinRemote(directory, folderName) : path);
          }
          return;
        }
        const selected = await openFileDialog({ multiple: false, directory: false });
        if (typeof selected === "string") {
          const filename = selected.split(/[\\/]/).at(-1) ?? "";
          setLocalPath(selected);
          setRemotePath((path) => !path || path === directory ? joinRemote(directory, filename) : path);
        }
      } else if (transferIsDirectory) {
        const selected = await openFileDialog({ directory: true, multiple: false });
        if (typeof selected === "string") setLocalPath(selected);
      } else {
        const selected = await saveFileDialog({ defaultPath: remotePath.split("/").filter(Boolean).at(-1) || undefined });
        if (selected) setLocalPath(selected);
      }
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.filePickerFailed")); }
  }

  async function saveProfile(submission: ConnectionDialogSubmission) {
    if (!profileForm) return;
    setActionBusy(true); setError("");
    try {
      const auth = submission.profile.authentication;
      if (auth?.kind === "password" && submission.secrets.password) await client.setCredential(auth.credential_id, submission.secrets.password);
      if (auth?.kind === "private_key" && auth.passphrase_credential_id && submission.secrets.passphrase) await client.setCredential(auth.passphrase_credential_id, submission.secrets.passphrase);
      if (auth?.kind === "password" && !submission.secrets.password) {
        const existing = profiles.find((profile) => profile.id === profileForm.id)?.authentication;
        if (existing?.kind !== "password" || existing.credential_id !== auth.credential_id) throw new Error(t("connections.credentialRequired"));
      }
      const savedProfile = { ...submission.profile, port: submission.profile.port || null, username: submission.profile.username?.trim() || null, initialRemoteDirectory: submission.profile.initialRemoteDirectory?.trim() || "/" };
      await client.saveProfile(savedProfile);
      setCredentialSecret(""); setPassphraseSecret(""); await refresh(); connectProfile(savedProfile); setProfileForm(null); setNotice(t("connections.saved"));
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.saveProfileFailed")); }
    finally { setActionBusy(false); }
  }

  async function saveConnectionPassphrase(event: FormEvent) {
    event.preventDefault();
    const profile = passphrasePromptProfile;
    if (!profile || profile.authentication?.kind !== "private_key" || !passphrasePromptInput) return;
    setActionBusy(true); setPassphrasePromptError("");
    const credentialId = `${storePromptPassphrase ? "" : "session:"}${crypto.randomUUID()}`;
    const updated: ConnectionProfile = {
      ...profile,
      authentication: { ...profile.authentication, passphrase_credential_id: credentialId },
    };
    try {
      await client.setCredential(credentialId, passphrasePromptInput);
      await client.saveProfile(updated);
      setProfiles((current) => current.map((item) => item.id === updated.id ? updated : item));
      setPassphrasePromptProfile(null); setPassphrasePromptInput(""); setPassphrasePromptError("");
      connectProfile(updated);
      setNotice(t(storePromptPassphrase ? "connections.passphraseSaved" : "connections.passphraseUsedOnce"));
    } catch (reason) {
      setPassphrasePromptError(reason instanceof Error ? reason.message : t("connections.passphraseSaveFailed"));
    } finally { setActionBusy(false); }
  }

  async function deleteProfile() {
    if (!deleteTarget) return;
    setActionBusy(true); setError("");
    try { await client.deleteProfile(deleteTarget.id); setRecentIds((ids) => ids.filter((id) => id !== deleteTarget.id)); if (selectedId === deleteTarget.id) { setSelectedId(""); setDirectory("/"); if (section === "workspace") setSection("connections"); } await refresh(); setDeleteTarget(null); setNotice(t("connections.deleted")); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.deleteProfileFailed")); }
    finally { setActionBusy(false); }
  }

  async function queueTransfer(event?: FormEvent, allowReplace = false) {
    event?.preventDefault(); if (!selectedProfile || !transferDirection) return;
    if (!allowReplace && askReplace && transferDirection === "upload") {
      const normalizedRemotePath = remotePath.trim().replace(/\\/g, "/");
      const existing = entries.find((entry) => entry.kind !== "directory" && (entry.path === normalizedRemotePath || joinRemote(directory, entry.name) === normalizedRemotePath));
      if (existing) { setConflictTarget(existing); return; }
    }
    setActionBusy(true); setError("");
    try {
      if (transferDirection === "upload") {
        const source = isTauri() ? localPath.trim() ? { kind: "local-path" as const, path: localPath.trim() } : null : uploadFile ? { kind: "browser-file" as const, file: uploadFile } : null;
        if (!source) throw new Error(t("files.selectUploadFile"));
        await client.enqueueUpload(selectedProfile.id, source, remotePath.trim(), transferIsDirectory);
      } else {
        const remoteEntry = entries.find((entry) => entry.path === remotePath.trim());
        const recursiveDownload = transferIsDirectory || remoteEntry?.kind === "directory";
        await client.enqueueDownload(selectedProfile.id, remotePath.trim(), isTauri() ? localPath.trim() : undefined, recursiveDownload);
      }
      setJobs(await client.listJobs()); setTransferDirection(null); setConflictTarget(null); setNotice(t("queue.added"));
    }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.queueFailed")); }
    finally { setActionBusy(false); }
  }

  async function cancelJob(jobId: string) {
    setError("");
    try { await client.cancelJob(jobId); setJobs(await client.listJobs()); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.cancelFailed")); }
  }

  async function retryJob(job: TransferJob) {
    setError(""); setActionBusy(true);
    try {
      if (job.direction === "upload") {
        const local = localItems.find((item) => item.source === job.source || item.entry.name === job.source.split(/[\\/]/).at(-1));
        const source = isTauri() ? { kind: "local-path" as const, path: job.source } : local?.file ? { kind: "browser-file" as const, file: local.file } : null;
        if (!source) {
          const profile = profiles.find((candidate) => candidate.id === job.profileId);
          if (profile) connectProfile(profile);
          setTransferDirection("upload"); setRemotePath(job.destination); setLocalPath(""); setUploadFile(null); setSection("workspace"); setNotice(t("files.retryChooseFile"));
          return;
        }
        await client.enqueueUpload(job.profileId, source, job.destination);
      } else {
        const remoteEntry = entries.find((entry) => entry.path === job.source);
        await client.enqueueDownload(job.profileId, job.source, isTauri() ? job.destination : undefined, job.recursive === true || remoteEntry?.kind === "directory");
      }
      setJobs(await client.listJobs()); setQueueTab("active"); setNotice(t("queue.retryAdded"));
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.queueFailed")); }
    finally { setActionBusy(false); }
  }

  function submitBearerToken(event: FormEvent) {
    event.preventDefault();
    try {
      submitBrowserBearerToken(authBearerInput);
      setAuthPromptOpen(false); setAuthBearerInput(""); setAuthPromptError("");
    } catch {
      setAuthPromptError(t("auth.storeFailed"));
    }
  }

  function cancelBearerPrompt() {
    cancelBrowserBearerPrompt();
    setAuthPromptOpen(false); setAuthBearerInput(""); setAuthPromptError("");
  }

  function logOutOfBrowserService() {
    clearBrowserBearerToken();
    setHasAuthToken(false);
    setNotice(t("auth.loggedOut"));
  }

  async function discoverHosts() {
    setActionBusy(true); setError("");
    try {
      const options = { extraConfigPaths, extraKeyPaths };
      const [hosts, keys] = await Promise.all([client.discoverHosts(options), client.discoverPrivateKeys(options)]);
      setDiscoveredHosts(hosts);
      setDiscoveredKeys(keys);
      setNotice(t("notice.discovered", { count: hosts.length }));
    }
    catch (reason) { setError(reason instanceof Error && reason.message === "DISCOVERY_EXTRA_PATHS_UNSUPPORTED" ? t("notice.discoveryExtraPathsUnsupported") : reason instanceof Error ? reason.message : t("notice.discoveryFailed")); }
    finally { setActionBusy(false); }
  }

  async function saveDiscoveredHost(host: typeof discoveredHosts[number]) {
    const keyPath = Object.hasOwn(hostKeySelections, host.alias) ? hostKeySelections[host.alias] : host.identityFiles[0];
    const profile: ConnectionProfile = {
      id: crypto.randomUUID(), name: host.alias, host: host.hostname, port: host.port,
      username: host.username, protocol: "sftp", sftpBackend: defaultSftpBackend, ftpsMode: "auto",
      authentication: keyPath ? { kind: "private_key", key_path: keyPath, passphrase_credential_id: null } : null,
      initialRemoteDirectory: "/", discovered: true,
    };
    setActionBusy(true); setError("");
    try { await client.saveProfile(profile); await refresh(); connectProfile(profile); setNotice(t("connections.discoveredSaved", { name: host.alias })); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.saveProfileFailed")); }
    finally { setActionBusy(false); }
  }

  const protocolLabel = (profile: ConnectionProfile) => profile.protocol === "sftp" ? `${t("protocol.sftp")} · ${t(profile.sftpBackend === "embedded" ? "protocol.builtInSsh" : "protocol.openssh")}` : profile.protocol === "ftps" ? t("protocol.ftps", { mode: t(`protocol.${profile.ftpsMode}`) }) : t("protocol.ftp");
  const connectionDialogLabels: Record<ConnectionDialogLabel, string> = {
    title: t(profiles.some((profile) => profile.id === profileForm?.id) ? "connections.editTitle" : "connections.createTitle"), close: t("app.dismiss"),
    name: t("connections.profileName"), host: t("connections.host"), port: t("connections.port"), username: t("connections.username"), protocol: t("connections.protocol"),
    sftp: t("protocol.sftp"), ftp: t("protocol.ftp"), ftps: t("protocol.ftps", { mode: t("protocol.auto") }), authentication: t("connections.authentication"),
    password: t("connections.password"), privateKey: t("connections.privateKey"), sshAgent: t("connections.sshAgent"), anonymous: t("connections.anonymous"),
    passwordValue: t("connections.passwordSecret"), privateKeyPath: t("connections.privateKeyPath"), browseKey: t("connections.browseKey"), passphrase: t("connections.passphrase"),
    rememberPassphrase: t("connections.rememberPassphrase"), rememberPassphraseHelp: t("connections.rememberPassphraseHelp"),
    advanced: t("connections.advancedOptions"), remoteDirectory: t("connections.remoteDirectory"), sftpBackend: t("connections.sftpBackend"), embedded: t("protocol.builtInSsh"), openssh: t("protocol.openssh"),
    ftpsMode: t("connections.ftpsMode"), auto: t("protocol.auto"), explicit: t("protocol.explicit"), implicit: t("protocol.implicit"), noDowngrade: t("connections.noDowngrade"),
    opensshHelp: t("connections.opensshAuthHelp"), requiredName: t("connections.requiredName"), requiredHost: t("connections.requiredHost"), invalidPort: t("connections.invalidPort"),
    requiredKeyPath: t("connections.requiredKeyPath"), discoverKeys: t("connections.discoverKeys"), cancel: t("app.cancel"), save: t("app.save"), saving: t("app.saving"),
  };
  const settingsDialogLabels: Record<SettingsDialogLabel, string> = {
    title: t("settings.title"), close: t("app.dismiss"), appearance: t("settings.appearance"), system: t("settings.system"), light: t("settings.light"), dark: t("settings.dark"),
    language: t("app.language"), english: t("settings.english"), chinese: t("settings.chinese"), transfer: t("settings.transfer"), concurrency: t("queue.concurrency"),
    overwrite: t("settings.overwrite"), preserveTime: t("settings.preserveTime"), advanced: t("connections.advancedOptions"), sftpBackend: t("connections.sftpBackend"),
    embedded: t("protocol.builtInSsh"), openssh: t("protocol.openssh"), discoveryPaths: t("connections.discoveryPaths"), discoveryHelp: t("connections.discoveryPathsHelp"),
    configPaths: t("connections.sshConfigPath"), keyPaths: t("connections.sshKeyPath"), pathPlaceholder: t("settings.pathPlaceholder"), addPath: t("settings.addPath"),
    removePath: t("settings.removePath"), cancel: t("app.cancel"), save: t("app.save"),
  };
  const labels = paneLabels(t);
  const securityError = /(certificate|tls|ssl|host.?key|fingerprint)/i.test(error);
  const authenticationError = /(auth|password|credential|permission|login)/i.test(error);

  const editProfile = (profile: ConnectionProfile) => {
    setCredentialSecret(""); setPassphraseSecret("");
    setStorePassphrase(Boolean(profile.authentication?.kind === "private_key" && profile.authentication.passphrase_credential_id && !profile.authentication.passphrase_credential_id.startsWith("session:")));
    let authentication = profile.authentication;
    if (profile.protocol === "sftp" && profile.sftpBackend === "openssh") {
      if (authentication?.kind === "password") authentication = { kind: "ssh_agent" };
      else if (authentication?.kind === "private_key") authentication = { ...authentication, passphrase_credential_id: null };
    }
    setProfileForm({ ...profile, authentication });
  };
  const profileCard = (profile: ConnectionProfile, recent = false) => <article className={`connection-card ${recent ? "recent-card" : ""}`} key={profile.id}>
    <div className={`protocol-icon protocol-${profile.protocol}`} aria-hidden="true">{profile.protocol === "sftp" ? "S" : profile.protocol === "ftps" ? "T" : "F"}</div>
    <div className="connection-card-copy"><strong>{profile.name}</strong><span>{profile.username ? `${profile.username}@` : ""}{profile.host}</span><small>{protocolLabel(profile)}{recent && <>{" · "}{t("connections.recent")}</>}</small></div>
    <div className="connection-card-actions"><button className="secondary-button" type="button" onClick={() => connectProfile(profile)}>{recent ? t("connections.reconnect") : t("connections.connect")}</button><button className="icon-button" type="button" aria-label={t("connections.edit", { name: profile.name })} onClick={() => editProfile(profile)}>✎</button><button className="icon-button delete-card-action" type="button" aria-label={t("connections.delete", { name: profile.name })} onClick={() => setDeleteTarget(profile)}>×</button></div>
  </article>;
  const transferList = <div className="transfer-list">{queuedJobs.map((job) => {
    const percent = job.totalBytes ? Math.min(100, Math.round((job.bytesTransferred / job.totalBytes) * 100)) : null;
    return <article className="transfer-row" key={job.id}>
      <span className={`transfer-direction ${job.direction}`} aria-hidden="true">{job.direction === "upload" ? "↑" : "↓"}</span>
      <div className="transfer-main"><div className="transfer-title"><strong>{job.source.split(/[\\/]/).at(-1)}</strong><span>{job.direction === "upload" ? t("queue.uploadTo", { destination: job.destination }) : t("queue.downloadFrom", { source: job.source })}</span></div>
        {(job.status === "queued" || job.status === "running") && <div className={`transfer-progress ${job.status === "running" && percent === null ? "indeterminate" : ""}`} role="progressbar" aria-label={t("queue.transferProgress", { name: job.source })} aria-valuemin={0} aria-valuemax={100} {...(percent === null ? {} : { "aria-valuenow": percent })}><span style={percent === null ? undefined : { width: `${percent}%` }} /></div>}
        <p>{job.status === "running" ? percent === null ? t("queue.progressUnknown", { transferred: formatBytes(job.bytesTransferred) }) : t("queue.progress", { transferred: formatBytes(job.bytesTransferred), total: formatBytes(job.totalBytes), percent }) : job.status === "queued" ? t("queue.waiting") : job.status === "failed" ? t("status.failed") : job.status === "cancelled" ? t("status.cancelled") : t("status.completed")}</p>
        {job.error && <details className="technical-details"><summary>{t("queue.technicalDetails")}</summary><pre>{job.error}</pre></details>}
      </div><StatusPill status={job.status} />
      {(job.status === "running" || job.status === "queued") && <button className="icon-button" type="button" onClick={() => void cancelJob(job.id)} aria-label={t("queue.cancel", { name: job.source })}>×</button>}
      {job.status === "failed" && <button className="secondary-button" type="button" disabled={actionBusy} onClick={() => void retryJob(job)}>{t("queue.retry")}</button>}
    </article>;
  })}{!queuedJobs.length && <div className="queue-empty-state"><span aria-hidden="true">↕</span><p>{busy && !jobs.length ? t("queue.loading") : t(queueTab === "active" ? "queue.empty" : queueTab === "completed" ? "queue.noCompleted" : "queue.noFailed")}</p></div>}</div>;
  const transferQueue = <section className={`queue-drawer ${queueExpanded ? "expanded" : "collapsed"}`} aria-labelledby="queue-heading">
    <header className="queue-drawer-header"><button className="queue-toggle" type="button" aria-expanded={queueExpanded} onClick={() => setQueueExpanded((open) => !open)}><span className="queue-chevron" aria-hidden="true">{queueExpanded ? "⌄" : "⌃"}</span><strong id="queue-heading">{t("queue.title")}</strong><span className="queue-count">{t("queue.active", { count: jobs.filter((job) => job.status === "queued" || job.status === "running").length })}</span></button>
      {queueExpanded && <div className="queue-tabs" role="tablist" aria-label={t("queue.title")}><button type="button" role="tab" aria-selected={queueTab === "active"} onClick={() => setQueueTab("active")}>{t("queue.activeTab")}</button><button type="button" role="tab" aria-selected={queueTab === "completed"} onClick={() => setQueueTab("completed")}>{t("queue.completedTab")}</button><button type="button" role="tab" aria-selected={queueTab === "failed"} onClick={() => setQueueTab("failed")}>{t("queue.failedTab")}</button></div>}
    </header>{queueExpanded && transferList}
  </section>;

  const discoveryResults = (discoveredHosts.length > 0 || discoveredKeys.length > 0) && <section className="discovery-results">
    <div className="section-heading"><div><p className="eyebrow">{t("connections.discovered")}</p><h2>{t("connections.discoveredHosts", { count: discoveredHosts.length })}</h2></div><span className="subtle-chip">{t("connections.discoveredKeys", { count: discoveredKeys.length })}</span></div>
    {discoveredHosts.map((host) => <article className="discovered-card" key={`${host.alias}:${host.hostname}`}><div><strong>{host.alias}</strong><span>{host.username ? `${host.username}@` : ""}{host.hostname}{host.port ? `:${host.port}` : ""}</span><small>{host.sourceFile}</small></div><label><span>{t("connections.sshIdentity")}</span><select aria-label={t("connections.sshIdentityFor", { name: host.alias })} value={hostKeySelections[host.alias] ?? host.identityFiles[0] ?? ""} onChange={(event) => setHostKeySelections((selections) => ({ ...selections, [host.alias]: event.target.value }))}><option value="">{t("connections.useDefaultSshIdentity")}</option>{[...new Set([...host.identityFiles, ...discoveredKeys])].map((path) => <option key={path} value={path}>{path}</option>)}</select></label><button className="secondary-button" type="button" disabled={actionBusy} onClick={() => void saveDiscoveredHost(host)}>{t("connections.saveDiscovered", { name: host.alias })}</button></article>)}
  </section>;

  return <main className="app-shell redesigned-shell" data-runtime={isTauri() ? "desktop" : "browser"}>
    <header className="topbar app-titlebar">
      <a className="brand" href="#home" aria-label={t("app.home")} onClick={(event) => { event.preventDefault(); setSection("home"); }}><span className="brand-mark" aria-hidden="true">Q</span><span>{t("app.name")}</span></a>
      <div className="window-title">{section === "workspace" && selectedProfile ? selectedProfile.name : t(`navigation.${section}`)}</div>
      <div className="topbar-right"><span className="connection-indicator"><span aria-hidden="true" /> {runtimeLabel}</span>
        {!isTauri() && hasAuthToken && <button className="text-button auth-logout" type="button" aria-label={t("auth.logoutAria")} onClick={logOutOfBrowserService}>{t("auth.logout")}</button>}
        <button className="icon-button" type="button" aria-label={t("app.refresh")} onClick={() => void refresh()} disabled={busy}>↻</button>
      </div>
    </header>
    <div className="workspace-layout app-frame" id="workspace">
      <aside className="sidebar app-sidebar" aria-label={t("navigation.primary")}>
        <nav className="primary-navigation">
          {(["home", "connections", "workspace", "transfers"] as const).map((item) => <button key={item} className={`navigation-item ${section === item ? "active" : ""}`} type="button" aria-current={section === item ? "page" : undefined} onClick={() => setSection(item)}><span className="navigation-glyph" aria-hidden="true">{{ home: "⌂", connections: "▤", workspace: "▥", transfers: "↕" }[item]}</span><span>{t(`navigation.${item}`)}</span>{item === "transfers" && jobs.some((job) => job.status === "running" || job.status === "queued") && <span className="nav-badge">{jobs.filter((job) => job.status === "running" || job.status === "queued").length}</span>}</button>)}
        </nav>
        <div className="sidebar-section-heading"><span>{t("connections.section")}</span><button className="icon-button small" type="button" aria-label={t("connections.add")} onClick={beginNewProfile}>+</button></div>
        <nav className="connection-list sidebar-connection-list" aria-label={t("connections.savedAria")}>
          {profiles.map((profile) => <div className={`connection-item-wrap ${selectedId === profile.id ? "selected" : ""}`} key={profile.id}><button className="connection-item" type="button" aria-current={selectedId === profile.id ? "true" : undefined} onClick={() => connectProfile(profile)}><span className={`protocol-icon protocol-${profile.protocol}`} aria-hidden="true">{profile.protocol === "sftp" ? "S" : profile.protocol === "ftps" ? "T" : "F"}</span><span className="connection-copy"><span className="connection-name">{profile.name}</span><span className="connection-host">{profile.host}</span></span></button><div className="connection-actions"><button type="button" aria-label={t("connections.edit", { name: profile.name })} onClick={() => editProfile(profile)}>✎</button><button type="button" aria-label={t("connections.delete", { name: profile.name })} onClick={() => setDeleteTarget(profile)}>×</button></div></div>)}
          {busy && !profiles.length && <p className="empty-copy" role="status">{t("connections.loading")}</p>}
          {!busy && !profiles.length && <p className="empty-copy">{t("connections.empty")}</p>}
        </nav>
        <div className="sidebar-bottom"><div className="secure-note"><span aria-hidden="true">◆</span><p>{t("connections.secure")}<br /><span>{t("connections.secureDetail")}</span></p></div><button className="settings-nav-button" type="button" onClick={openSettings}><span aria-hidden="true">⚙</span>{t("connections.settings")}</button></div>
      </aside>

      <section className={`main-panel app-content page-${section}`} aria-label={t(section === "workspace" ? "files.aria" : `navigation.${section}`)}>
        {error && <div className="error-banner" role="alert"><div><strong>{t(securityError ? "notice.secureConnectionIssue" : authenticationError ? "notice.authenticationIssue" : "notice.actionNeeded")}</strong><span>{error}</span>{securityError && <p>{t("notice.verifyServerIdentity")}</p>}<div className="error-actions">{authenticationError && selectedProfile && <button className="text-button" type="button" onClick={() => editProfile(selectedProfile)}>{t("notice.editConnection")}</button>}{selectedProfile && <button className="text-button" type="button" onClick={() => { setError(""); setDirectoryRevision((value) => value + 1); }}>{t("notice.retry")}</button>}</div><details><summary>{t("notice.technicalDetails")}</summary><pre>{error}</pre></details></div><button type="button" aria-label={t("app.dismiss")} onClick={() => setError("")}>×</button></div>}

        {section === "home" && <div className="home-page">
          <div className="welcome-panel"><div><p className="eyebrow">{t("home.eyebrow")}</p><h1>{t("home.title")}</h1><p>{t("home.subtitle")}</p></div><button className="primary-button" type="button" onClick={beginNewProfile}>＋ {t("connections.add")}</button></div>
          <section className="home-section"><div className="section-heading"><div><p className="eyebrow">{t("home.recentEyebrow")}</p><h2>{t("home.recentTitle")}</h2></div><button className="text-button" type="button" onClick={() => setSection("connections")}>{t("home.viewAll")} <span aria-hidden="true">→</span></button></div>
            {recentProfiles.length ? <div className="connection-card-list">{recentProfiles.map((profile) => profileCard(profile, true))}</div> : <div className="empty-card"><span aria-hidden="true">⌁</span><div><strong>{t("home.noRecent")}</strong><p>{profiles.length ? t("home.noRecentHelp") : t("home.noConnectionsHelp")}</p></div><button className="secondary-button" type="button" onClick={() => profiles.length ? setSection("connections") : beginNewProfile()}>{profiles.length ? t("home.browseConnections") : t("connections.add")}</button></div>}
          </section>
          <section className="home-section"><div className="section-heading"><div><p className="eyebrow">{t("home.savedEyebrow")}</p><h2>{t("connections.title")}</h2></div><button className="secondary-button" type="button" onClick={() => void discoverHosts()} disabled={actionBusy}>{actionBusy ? t("connections.discovering") : t("connections.discover")}</button></div>
            {profiles.length ? <div className="connection-card-list">{profiles.slice(0, 4).map((profile) => profileCard(profile))}</div> : <div className="empty-card"><span aria-hidden="true">▤</span><div><strong>{t("connections.empty")}</strong><p>{t("home.noConnectionsHelp")}</p></div><button className="primary-button" type="button" onClick={beginNewProfile}>{t("connections.add")}</button></div>}{discoveryResults}
          </section>
        </div>}

        {section === "connections" && <div className="connections-page">
          <div className="page-heading"><div><p className="eyebrow">{t("connections.workspace")}</p><h1>{t("connections.title")}</h1><p className="muted">{t("connections.pageDescription")}</p></div><div className="heading-actions"><button className="secondary-button" type="button" onClick={() => void discoverHosts()} disabled={actionBusy}>{actionBusy ? t("connections.discovering") : "⌕ " + t("connections.discover")}</button><button className="primary-button" type="button" onClick={beginNewProfile}>＋ {t("connections.add")}</button></div></div>
          {profiles.length ? <div className="connection-card-list">{profiles.map((profile) => profileCard(profile))}</div> : <div className="empty-card"><span aria-hidden="true">▤</span><div><strong>{t("connections.empty")}</strong><p>{t("home.noConnectionsHelp")}</p></div><button className="primary-button" type="button" onClick={beginNewProfile}>{t("connections.add")}</button></div>}
          {discoveryResults}
          <div className="discovery-callout"><span aria-hidden="true">⌕</span><div><strong>{t("connections.discoveryReady")}</strong><p>{t("connections.discoverySettingsHelp")}</p></div></div>
        </div>}

        {section === "workspace" && <>
          <div className="file-toolbar"><div className="file-title-group"><p className="eyebrow">{t("files.heading")}</p><h1>{selectedProfile?.name ?? t("files.workspaceTitle")}</h1><p className="muted">{selectedProfile ? <><span className="connected-dot" /> {t("connections.connected")} · {protocolLabel(selectedProfile)} · {selectedProfile.host}</> : t("files.chooseConnection")}</p></div>
            <div className="toolbar-actions"><button className="secondary-button" type="button" disabled={!selectedProfile} onClick={() => setDirectoryRevision((value) => value + 1)}>{t("files.refresh")}</button><button className="secondary-button" type="button" onClick={() => { if (isTauri()) void chooseLocalFiles(); else document.getElementById("browser-file-input")?.click(); }}>{t("files.upload")} ↑</button><button className="primary-button" type="button" disabled={!selectedProfile} onClick={() => openTransfer("download", selectedRemoteEntry ?? { name: directory.split("/").filter(Boolean).at(-1) ?? "/", path: directory || "/", kind: "directory" })}>{t("files.download")} ↓</button></div>
          </div>
          {selectedProfile && <div className="workspace-status"><span className="connected-dot" />{t("connections.connected")}<span>·</span>{protocolLabel(selectedProfile)}<span className="status-path">{directory}</span><button className="text-button" type="button" onClick={() => editProfile(selectedProfile)}>{t("connections.trustSettings")}</button></div>}
          <div className="pane-grid">
            <section className="pane-column local-pane" aria-labelledby="local-pane-heading"><header className="pane-column-heading"><span className="pane-column-icon" aria-hidden="true">▱</span><div><h2 id="local-pane-heading">{t("files.local")}</h2><span>{t("files.thisDevice")}</span></div></header>
              <FilePane<LocalPaneEntry> className="local-file-browser" entries={localPaneEntries} currentPath={localDirectoryPath || t("files.browserLocalFiles")} onPathChange={(path) => void navigateLocalDirectory(path)} onNavigate={(entry) => void navigateLocalDirectory(entry.path)} onUpload={() => { if (isTauri()) void chooseLocalFiles(); else document.getElementById("browser-file-input")?.click(); }} dragSource="local" dragDirectories={isTauri()} onDropEntry={(dragged) => { if (dragged.source !== "remote") return; const remote = entries.find((entry) => entry.path === dragged.path); if (remote) openTransfer("download", remote); }} toolbarActions={[{ id: "choose-folder", label: t("files.chooseLocalFolder") }]} onAction={(action, entry) => { if (action === "choose-folder") { void chooseLocalFolder(); return; } if (action !== "upload" || !entry) return; const local = localItems.find((item) => item.source === entry.source); if (local) openTransfer("upload", local.entry, local); }} rowActions={[{ id: "upload", label: t("files.upload"), disabled: (entry) => entry.kind !== "file" }]} loading={localDirectoryBusy} emptyMessage={t("files.localEmptyHelp")} labels={labels} />
              <input id="browser-file-input" className="visually-hidden-input" type="file" multiple aria-label={t("files.chooseFiles")} onChange={(event) => { addBrowserFiles(event.currentTarget.files); event.currentTarget.value = ""; }} />
            </section>
            <section className="pane-column remote-pane" aria-labelledby="remote-pane-heading"><header className="pane-column-heading"><span className="pane-column-icon remote" aria-hidden="true">▤</span><div><h2 id="remote-pane-heading">{t("files.remote")}</h2><span>{selectedProfile?.host ?? t("files.noConnection")}</span></div><button className="icon-button" type="button" aria-label={t("files.refresh")} disabled={!selectedProfile || directoryBusy} onClick={() => setDirectoryRevision((value) => value + 1)}>↻</button></header>
              <FilePane<RemoteEntry> className="remote-file-browser" entries={remotePaneEntries} currentPath={directory} selectedPath={selectedRemoteEntry?.path ?? null} onSelectionChange={setSelectedRemoteEntry} onPathChange={(path) => { setSelectedRemoteEntry(null); setDirectory(path || "/"); }} onNavigate={(entry) => { if (entry.kind === "directory") { setSelectedRemoteEntry(null); setDirectory(entry.path); } }} onDownload={(entry) => openTransfer("download", entry)} dragSource="remote" dragDirectories={isTauri()} onDropEntry={(dragged) => { if (dragged.source !== "local") return; const local = localItems.find((item) => item.source === dragged.path || item.entry.path === dragged.path); if (local) openTransfer("upload", local.entry, local); }} rowActions={[{ id: "download-directory", label: t("files.downloadDirectory"), disabled: (entry) => !isTauri() || entry.kind !== "directory" }]} onAction={(action, entry) => { if (action === "download-directory" && entry?.kind === "directory") openTransfer("download", entry); }} loading={directoryBusy} emptyMessage={selectedProfile ? t("files.empty") : t("files.noConnection")} labels={labels} />
            </section>
          </div>
          <div className="drop-hint">{t("files.dragHint")}</div>
          {transferQueue}
        </>}

        {section === "transfers" && <div className="transfers-page"><div className="page-heading"><div><p className="eyebrow">{t("navigation.transfers")}</p><h1>{t("queue.title")}</h1><p className="muted">{t("queue.pageDescription")}</p></div></div><div className="queue-full-tabs" role="tablist" aria-label={t("queue.title")}><button role="tab" aria-selected={queueTab === "active"} type="button" onClick={() => setQueueTab("active")}>{t("queue.activeTab")}</button><button role="tab" aria-selected={queueTab === "completed"} type="button" onClick={() => setQueueTab("completed")}>{t("queue.completedTab")}</button><button role="tab" aria-selected={queueTab === "failed"} type="button" onClick={() => setQueueTab("failed")}>{t("queue.failedTab")}</button></div>{transferList}</div>}
      </section>
    </div>
    {profileForm && <ConnectionDialog open value={profileForm} defaultSftpBackend={defaultSftpBackend} secrets={{ password: credentialSecret, passphrase: passphraseSecret, storePassphrase }} keyPaths={discoveredKeys} error={error} busy={actionBusy} labels={connectionDialogLabels}
      onChange={setProfileForm}
      onSecretChange={(field, value) => field === "password" ? setCredentialSecret(value) : setPassphraseSecret(value)}
      onStorePassphraseChange={(store) => {
        setStorePassphrase(store);
        setProfileForm((current) => {
          if (!current || current.authentication?.kind !== "private_key") return current;
          const id = current.authentication.passphrase_credential_id;
          const isPersistent = Boolean(id && !id.startsWith("session:"));
          if (isPersistent !== store && !passphraseSecret) return { ...current, authentication: { ...current.authentication, passphrase_credential_id: null } };
          return current;
        });
      }}
      onSubmit={(submission) => void saveProfile(submission)}
      onCancel={() => { setCredentialSecret(""); setPassphraseSecret(""); setProfileForm(null); setError(""); }}
      onDiscoverKeyPaths={() => discoverHosts()}
      onRequestKeyPath={async () => { if (!isTauri()) return null; try { const selected = await openFileDialog({ multiple: false, directory: false }); return typeof selected === "string" ? selected : null; } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.filePickerFailed")); return null; } }} />}
    {passphrasePromptProfile && <div className="modal-backdrop" role="presentation"><form className="dialog compact-dialog" role="dialog" aria-modal="true" aria-labelledby="key-passphrase-title" onSubmit={(event) => void saveConnectionPassphrase(event)} onKeyDown={(event) => { if (event.key === "Escape" && !actionBusy) { setPassphrasePromptProfile(null); setPassphrasePromptInput(""); setError(t("connections.passphraseNeeded")); } }}>
      <div className="dialog-heading"><h2 id="key-passphrase-title">{t("connections.passphrasePromptTitle")}</h2><button type="button" className="dialog-close" aria-label={t("app.dismiss")} disabled={actionBusy} onClick={() => { setPassphrasePromptProfile(null); setPassphrasePromptInput(""); setError(t("connections.passphraseNeeded")); }}>×</button></div>
      <p className="muted">{t("connections.passphrasePrompt", { name: passphrasePromptProfile.name })}</p>
      <label>{t("connections.passphrase")}<input type="password" autoFocus autoComplete="off" required value={passphrasePromptInput} onChange={(event) => setPassphrasePromptInput(event.target.value)} /></label>
      <label className="connection-dialog__check"><input type="checkbox" checked={storePromptPassphrase} onChange={(event) => setStorePromptPassphrase(event.target.checked)} /><span><strong>{t("connections.rememberPassphrase")}</strong><small>{t("connections.rememberPassphraseHelp")}</small></span></label>
      <p className="dialog-help-note">{t(storePromptPassphrase ? isTauri() ? "connections.passphraseVaultNote" : "connections.passphraseServiceVaultNote" : "connections.passphraseMemoryNote")}</p>
      {passphrasePromptError && <p className="form-error" role="alert">{passphrasePromptError}</p>}
      <div className="dialog-actions"><button className="secondary-button" type="button" disabled={actionBusy} onClick={() => { setPassphrasePromptProfile(null); setPassphrasePromptInput(""); setError(t("connections.passphraseNeeded")); }}>{t("app.cancel")}</button><button className="primary-button" type="submit" disabled={actionBusy}>{actionBusy ? t("connections.unlocking") : t("connections.unlockAndConnect")}</button></div>
    </form></div>}
    {deleteTarget && <div className="modal-backdrop" role="presentation"><section className="dialog compact-dialog" role="alertdialog" aria-labelledby="delete-dialog-title" aria-describedby="delete-dialog-description"><h2 id="delete-dialog-title">{t("connections.deleteTitle")}</h2><p id="delete-dialog-description">{t("connections.deleteConfirm", { name: deleteTarget.name })}</p>{error && <p className="form-error" role="alert">{error}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={() => setDeleteTarget(null)}>{t("app.cancel")}</button><button className="danger-button" type="button" disabled={actionBusy} onClick={() => void deleteProfile()}>{t("app.delete")}</button></div></section></div>}
    {transferDirection && <div className="modal-backdrop" role="presentation"><form className="dialog" aria-labelledby="transfer-dialog-title" onSubmit={(event) => void queueTransfer(event)}><div className="dialog-heading"><h2 id="transfer-dialog-title">{t(transferDirection === "upload" ? "files.uploadTitle" : transferIsDirectory ? "files.downloadDirectoryTitle" : "files.downloadTitle")}</h2><button type="button" className="dialog-close" aria-label={t("app.dismiss")} onClick={() => { setTransferDirection(null); setTransferIsDirectory(false); }}>×</button></div><p className="muted">{t(isTauri() ? transferIsDirectory ? "files.desktopDirectoryPathHelp" : "files.desktopPathHelp" : "files.browserPathHelp")}</p>
      {transferDirection === "upload" && (isTauri() ? <div className="path-picker"><label htmlFor="local-upload-path">{t(transferIsDirectory ? "files.localFolder" : "files.localPath")}</label><div><input id="local-upload-path" required readOnly autoFocus value={localPath} placeholder={t(transferIsDirectory ? "files.noFolderSelected" : "files.noFileSelected")} /><button className="secondary-button" type="button" aria-label={t(transferIsDirectory ? "files.chooseFolder" : "files.chooseUploadFile")} onClick={() => void chooseLocalPath()}>{t(transferIsDirectory ? "files.chooseFolder" : "files.chooseFile")}</button></div></div> : <label>{t("files.localFile")}<input type="file" required={!uploadFile} autoFocus aria-label={t("files.localFile")} onChange={(event) => { const file = event.currentTarget.files?.[0] ?? null; setUploadFile(file); if (file) setRemotePath((path) => !path || path === directory ? joinRemote(directory, file.name) : path); }} /></label>)}
      {transferDirection === "download" && isTauri() && <div className="path-picker"><label htmlFor="local-download-path">{t(transferIsDirectory ? "files.localFolder" : "files.localPath")}</label><div><input id="local-download-path" required readOnly autoFocus value={localPath} placeholder={t(transferIsDirectory ? "files.noFolderSelected" : "files.noSaveLocation")} /><button className="secondary-button" type="button" aria-label={t(transferIsDirectory ? "files.chooseFolder" : "files.chooseSaveLocation")} onClick={() => void chooseLocalPath()}>{t(transferIsDirectory ? "files.chooseFolder" : "files.chooseLocation")}</button></div></div>}
      <label>{t("files.remotePath")}<input required value={remotePath} onChange={(event) => setRemotePath(event.target.value)} /></label>{error && <p className="form-error" role="alert">{error}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={() => { setTransferDirection(null); setTransferIsDirectory(false); }}>{t("app.cancel")}</button><button className="primary-button" type="submit" disabled={actionBusy}>{actionBusy ? t("queue.adding") : t("queue.addTransfer")}</button></div>
    </form></div>}
    {conflictTarget && <div className="modal-backdrop conflict-backdrop" role="presentation"><section className="dialog compact-dialog" role="alertdialog" aria-labelledby="file-conflict-title" aria-describedby="file-conflict-description"><h2 id="file-conflict-title">{t("queue.conflictTitle")}</h2><p id="file-conflict-description">{t("queue.conflictMessage", { name: conflictTarget.name })}</p><div className="dialog-actions"><button className="secondary-button" type="button" onClick={() => setConflictTarget(null)}>{t("app.cancel")}</button><button className="primary-button" type="button" disabled={actionBusy} onClick={() => void queueTransfer(undefined, true)}>{t("queue.replace")}</button></div></section></div>}
    {settingsOpen && settingsDraft && <SettingsDialog open values={settingsDraft} labels={settingsDialogLabels} onChange={(values) => { setSettingsDraft(values); void i18n.changeLanguage(values.language); }} onSubmit={(values) => void saveSettings(values)} onCancel={closeSettings} onAddDiscoveryPath={addSettingsPath} onRemoveDiscoveryPath={removeSettingsPath} />}
    {!isTauri() && authPromptOpen && <div className="modal-backdrop auth-backdrop" role="presentation"><form className="dialog compact-dialog auth-dialog" role="dialog" aria-modal="true" aria-labelledby="browser-auth-title" onSubmit={submitBearerToken}><div className="dialog-heading"><h2 id="browser-auth-title">{t("auth.title")}</h2></div><p className="muted">{t("auth.description")}</p><label>{t("auth.tokenLabel")}<input type="password" autoFocus autoComplete="off" required value={authBearerInput} onChange={(event) => setAuthBearerInput(event.target.value)} aria-label={t("auth.tokenAria")} /></label>{authPromptError && <p className="form-error" role="alert">{authPromptError}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={cancelBearerPrompt}>{t("app.cancel")}</button><button className="primary-button" type="submit">{t("auth.continue")}</button></div></form></div>}
    {notice && <div className="toast" role="status"><span>{notice}</span><button type="button" aria-label={t("app.dismiss")} onClick={() => setNotice("")}>×</button></div>}
  </main>;
}

function joinRemote(directory: string, name: string) { if (!name) return directory; return `${directory === "/" ? "" : directory}/${name}`; }
