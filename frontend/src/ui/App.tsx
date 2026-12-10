import { useEffect, useMemo, useState, type FormEvent } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { BROWSER_AUTH_CHANGED_EVENT, BROWSER_AUTH_REQUIRED_EVENT, cancelBrowserBearerPrompt, clearBrowserBearerToken, hasBrowserBearerToken, submitBrowserBearerToken } from "../core/browserAuth";
import { createTransferClient } from "../core/createClient";
import type { Authentication, ConnectionProfile, Protocol, RemoteEntry, SftpBackend, FtpsMode, TransferClient, TransferDirection, TransferJob } from "../core/types";

const client: TransferClient = createTransferClient();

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

const blankProfile = (): ConnectionProfile => ({ id: crypto.randomUUID(), name: "", host: "", port: null, username: "", protocol: "sftp", sftpBackend: "embedded", ftpsMode: "auto", authentication: null, initialRemoteDirectory: "/" });

export default function App() {
  const { t, i18n } = useTranslation();
  const [profiles, setProfiles] = useState<ConnectionProfile[]>([]);
  const [selectedId, setSelectedId] = useState("");
  const [entries, setEntries] = useState<RemoteEntry[]>([]);
  const [jobs, setJobs] = useState<TransferJob[]>([]);
  const [directory, setDirectory] = useState("/");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(true);
  const [directoryBusy, setDirectoryBusy] = useState(false);
  const [directoryRevision, setDirectoryRevision] = useState(0);
  const [filter, setFilter] = useState("");
  const [profileForm, setProfileForm] = useState<ConnectionProfile | null>(null);
  const [credentialSecret, setCredentialSecret] = useState("");
  const [passphraseSecret, setPassphraseSecret] = useState("");
  const [deleteTarget, setDeleteTarget] = useState<ConnectionProfile | null>(null);
  const [transferDirection, setTransferDirection] = useState<TransferDirection | null>(null);
  const [localPath, setLocalPath] = useState("");
  const [uploadFile, setUploadFile] = useState<File | null>(null);
  const [discoveredHosts, setDiscoveredHosts] = useState<Awaited<ReturnType<TransferClient["discoverHosts"]>>>([]);
  const [discoveredKeys, setDiscoveredKeys] = useState<string[]>([]);
  const [hostKeySelections, setHostKeySelections] = useState<Record<string, string>>({});
  const [extraConfigPaths, setExtraConfigPaths] = useState<string[]>(() => loadPaths("quantaflow-extra-ssh-configs"));
  const [extraKeyPaths, setExtraKeyPaths] = useState<string[]>(() => loadPaths("quantaflow-extra-ssh-keys"));
  const [configPathDraft, setConfigPathDraft] = useState("");
  const [keyPathDraft, setKeyPathDraft] = useState("");
  const [remotePath, setRemotePath] = useState("");
  const [concurrency, setConcurrency] = useState(2);
  const [queueSettingsOpen, setQueueSettingsOpen] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [authPromptOpen, setAuthPromptOpen] = useState(false);
  const [authBearerInput, setAuthBearerInput] = useState("");
  const [authPromptError, setAuthPromptError] = useState("");
  const [hasAuthToken, setHasAuthToken] = useState(() => !isTauri() && hasBrowserBearerToken());
  const selectedProfile = useMemo(() => profiles.find((profile) => profile.id === selectedId), [profiles, selectedId]);
  const visibleEntries = useMemo(() => entries.filter((entry) => entry.name.toLocaleLowerCase().includes(filter.toLocaleLowerCase())), [entries, filter]);
  const runtimeLabel = isTauri() ? t("app.desktop") : import.meta.env.VITE_QUANTAFLOW_MODE === "mock" ? t("app.demo") : t("app.browser");

  async function refresh() {
    setBusy(true); setError("");
    try {
      const [savedProfiles, currentJobs] = await Promise.all([client.listProfiles(), client.listJobs()]);
      setProfiles(savedProfiles); setSelectedId((current) => savedProfiles.some((profile) => profile.id === current) ? current : savedProfiles[0]?.id ?? ""); setJobs(currentJobs);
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
    let active = true; setDirectoryBusy(true); setError("");
    void client.listDirectory(selectedProfile.id, directory).then((items) => { if (active) setEntries(items); }).catch((reason: unknown) => { if (active) setError(reason instanceof Error ? reason.message : t("notice.listFailed")); }).finally(() => { if (active) setDirectoryBusy(false); });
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

  function openTransfer(direction: TransferDirection, entry?: RemoteEntry) {
    setTransferDirection(direction);
    setRemotePath(direction === "download" && entry ? entry.path : joinRemote(directory, entry?.name ?? ""));
    setLocalPath("");
    setUploadFile(null);
  }

  async function chooseLocalPath() {
    if (!transferDirection) return;
    try {
      if (transferDirection === "upload") {
        const selected = await openFileDialog({ multiple: false, directory: false });
        if (typeof selected === "string") {
          const filename = selected.split(/[\\/]/).at(-1) ?? "";
          setLocalPath(selected);
          setRemotePath((path) => !path || path === directory ? joinRemote(directory, filename) : path);
        }
      } else {
        const selected = await saveFileDialog({ defaultPath: remotePath.split("/").filter(Boolean).at(-1) || undefined });
        if (selected) setLocalPath(selected);
      }
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.filePickerFailed")); }
  }

  async function saveProfile(event: FormEvent) {
    event.preventDefault(); if (!profileForm) return;
    setActionBusy(true); setError("");
    try {
      const auth = profileForm.authentication;
      if (auth?.kind === "password" && credentialSecret) await client.setCredential(auth.credential_id, credentialSecret);
      if (auth?.kind === "private_key" && auth.passphrase_credential_id && passphraseSecret) await client.setCredential(auth.passphrase_credential_id, passphraseSecret);
      if (auth?.kind === "password" && !credentialSecret && !profiles.some((p) => p.id === profileForm.id)) {
        throw new Error(t("connections.credentialRequired"));
      }
      await client.saveProfile({ ...profileForm, port: profileForm.port || null, username: profileForm.username?.trim() || null, initialRemoteDirectory: profileForm.initialRemoteDirectory?.trim() || "/" });
      setCredentialSecret(""); setPassphraseSecret(""); await refresh(); setSelectedId(profileForm.id); setDirectory(profileForm.initialRemoteDirectory || "/"); setProfileForm(null); setNotice(t("connections.saved"));
    } catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.saveProfileFailed")); }
    finally { setActionBusy(false); }
  }

  async function deleteProfile() {
    if (!deleteTarget) return;
    setActionBusy(true); setError("");
    try { await client.deleteProfile(deleteTarget.id); if (selectedId === deleteTarget.id) { setSelectedId(""); setDirectory("/"); } await refresh(); setDeleteTarget(null); setNotice(t("connections.deleted")); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.deleteProfileFailed")); }
    finally { setActionBusy(false); }
  }

  async function queueTransfer(event: FormEvent) {
    event.preventDefault(); if (!selectedProfile || !transferDirection) return;
    setActionBusy(true); setError("");
    try {
      if (transferDirection === "upload") {
        const source = isTauri() ? { kind: "local-path" as const, path: localPath.trim() } : uploadFile ? { kind: "browser-file" as const, file: uploadFile } : null;
        if (!source) throw new Error(t("files.selectUploadFile"));
        await client.enqueueUpload(selectedProfile.id, source, remotePath.trim());
      } else {
        await client.enqueueDownload(selectedProfile.id, remotePath.trim(), isTauri() ? localPath.trim() : undefined);
      }
      setJobs(await client.listJobs()); setTransferDirection(null); setNotice(t("queue.added"));
    }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.queueFailed")); }
    finally { setActionBusy(false); }
  }

  async function cancelJob(jobId: string) {
    setError("");
    try { await client.cancelJob(jobId); setJobs(await client.listJobs()); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.cancelFailed")); }
  }

  async function applyConcurrency(event: FormEvent) {
    event.preventDefault(); setActionBusy(true); setError("");
    try { setJobs(await client.setConcurrency(concurrency)); setQueueSettingsOpen(false); setNotice(t("queue.concurrencySaved", { count: concurrency })); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.concurrencyFailed")); }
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

  function addDiscoveryPath(kind: "config" | "key") {
    const value = (kind === "config" ? configPathDraft : keyPathDraft).trim();
    if (!value) return;
    if (kind === "config") { setExtraConfigPaths((paths) => paths.includes(value) ? paths : [...paths, value]); setConfigPathDraft(""); }
    else { setExtraKeyPaths((paths) => paths.includes(value) ? paths : [...paths, value]); setKeyPathDraft(""); }
  }

  async function saveDiscoveredHost(host: typeof discoveredHosts[number]) {
    const keyPath = Object.hasOwn(hostKeySelections, host.alias) ? hostKeySelections[host.alias] : host.identityFiles[0];
    const profile: ConnectionProfile = {
      id: crypto.randomUUID(), name: host.alias, host: host.hostname, port: host.port,
      username: host.username, protocol: "sftp", sftpBackend: "embedded", ftpsMode: "auto",
      authentication: keyPath ? { kind: "private_key", key_path: keyPath, passphrase_credential_id: null } : null,
      initialRemoteDirectory: "/", discovered: true,
    };
    setActionBusy(true); setError("");
    try { await client.saveProfile(profile); await refresh(); setSelectedId(profile.id); setDirectory("/"); setNotice(t("connections.discoveredSaved", { name: host.alias })); }
    catch (reason) { setError(reason instanceof Error ? reason.message : t("notice.saveProfileFailed")); }
    finally { setActionBusy(false); }
  }

  const protocolLabel = (profile: ConnectionProfile) => profile.protocol === "sftp" ? `${t("protocol.sftp")} · ${t(profile.sftpBackend === "embedded" ? "protocol.builtInSsh" : "protocol.openssh")}` : profile.protocol === "ftps" ? t("protocol.ftps", { mode: t(`protocol.${profile.ftpsMode}`) }) : t("protocol.ftp");

  return <main className="app-shell">
    <header className="topbar">
      <a className="brand" href="#workspace" aria-label={t("app.home")}><span className="brand-mark" aria-hidden="true">Q</span><span>{t("app.name")}</span></a>
      <div className="topbar-right"><span className="connection-indicator"><span aria-hidden="true" /> {runtimeLabel}</span>
        {!isTauri() && hasAuthToken && <button className="text-button auth-logout" type="button" aria-label={t("auth.logoutAria")} onClick={logOutOfBrowserService}>{t("auth.logout")}</button>}
        <label className="language-control"><span className="sr-only">{t("app.language")}</span><select aria-label={t("app.language")} value={i18n.resolvedLanguage === "zh-CN" ? "zh-CN" : "en"} onChange={(event) => void i18n.changeLanguage(event.target.value)}><option value="en">English</option><option value="zh-CN">简体中文</option></select></label>
        <button className="icon-button" type="button" aria-label={t("app.refresh")} onClick={() => void refresh()} disabled={busy}>↻</button>
      </div>
    </header>
    <div className="workspace-layout" id="workspace">
      <aside className="sidebar" aria-label={t("connections.aria")}>
        <div className="sidebar-heading"><div><p className="eyebrow">{t("connections.workspace")}</p><h1>{t("connections.title")}</h1></div><button className="icon-button add-button" type="button" aria-label={t("connections.add")} onClick={() => { setCredentialSecret(""); setPassphraseSecret(""); setProfileForm(blankProfile()); }}>+</button></div>
        <button className="sidebar-action" type="button" onClick={() => void discoverHosts()} disabled={actionBusy}><span className="action-icon" aria-hidden="true">⌕</span> {t("connections.discover")}</button>
        <section className="discovery-panel" aria-labelledby="discovery-heading">
          <h2 id="discovery-heading">{t("connections.discoveryPaths")}</h2>
          <p>{t("connections.discoveryPathsHelp")}</p>
          <div className="discovery-path-entry"><label htmlFor="ssh-config-path">{t("connections.sshConfigPath")}</label><div><input id="ssh-config-path" value={configPathDraft} onChange={(event) => setConfigPathDraft(event.target.value)} placeholder="~/.ssh/config" /><button type="button" aria-label={t("connections.addSshConfigPath")} onClick={() => addDiscoveryPath("config")}>+</button></div></div>
          <ul className="discovery-path-list">{extraConfigPaths.map((path) => <li key={path}><span>{path}</span><button type="button" aria-label={t("connections.removeSshConfigPath", { path })} onClick={() => setExtraConfigPaths((items) => items.filter((item) => item !== path))}>×</button></li>)}</ul>
          <div className="discovery-path-entry"><label htmlFor="ssh-key-path">{t("connections.sshKeyPath")}</label><div><input id="ssh-key-path" value={keyPathDraft} onChange={(event) => setKeyPathDraft(event.target.value)} placeholder="~/.ssh/id_ed25519" /><button type="button" aria-label={t("connections.addSshKeyPath")} onClick={() => addDiscoveryPath("key")}>+</button></div></div>
          <ul className="discovery-path-list">{extraKeyPaths.map((path) => <li key={path}><span>{path}</span><button type="button" aria-label={t("connections.removeSshKeyPath", { path })} onClick={() => setExtraKeyPaths((items) => items.filter((item) => item !== path))}>×</button></li>)}</ul>
          {discoveredKeys.length > 0 && <p className="discovered-key-summary" role="status">{t("connections.discoveredKeys", { count: discoveredKeys.length })}</p>}
          {discoveredHosts.length > 0 && <div className="discovered-hosts"><p className="section-label">{t("connections.discoveredHosts", { count: discoveredHosts.length })}</p>{discoveredHosts.map((host) => {
            const keyOptions = [...new Set([...host.identityFiles, ...discoveredKeys])];
            const selectedKey = hostKeySelections[host.alias] ?? host.identityFiles[0] ?? "";
            return <article key={`${host.alias}:${host.hostname}`}><strong>{host.alias}</strong><span>{host.username ? `${host.username}@` : ""}{host.hostname}{host.port ? `:${host.port}` : ""}</span>
              <label className="discovered-key-choice"><span>{t("connections.sshIdentity")}</span><select aria-label={t("connections.sshIdentityFor", { name: host.alias })} value={selectedKey} onChange={(event) => setHostKeySelections((selections) => ({ ...selections, [host.alias]: event.target.value }))}><option value="">{t("connections.useDefaultSshIdentity")}</option>{keyOptions.map((path) => <option key={path} value={path}>{path}</option>)}</select></label>
              <button className="text-button" type="button" disabled={actionBusy} onClick={() => void saveDiscoveredHost(host)}>{t("connections.saveDiscovered", { name: host.alias })}</button></article>;
          })}</div>}
        </section>
        <p className="section-label">{t("connections.section")}</p>
        <nav className="connection-list" aria-label={t("connections.savedAria")}>
          {profiles.map((profile) => <div className={`connection-item-wrap ${selectedId === profile.id ? "selected" : ""}`} key={profile.id}>
            <button className="connection-item" type="button" aria-current={selectedId === profile.id ? "page" : undefined} onClick={() => { setSelectedId(profile.id); setDirectory(profile.initialRemoteDirectory || "/"); }}>
              <span className={`protocol-icon protocol-${profile.protocol}`} aria-hidden="true">{profile.protocol === "sftp" ? "S" : profile.protocol === "ftps" ? "T" : "F"}</span><span className="connection-copy"><span className="connection-name">{profile.name}</span><span className="connection-host">{profile.username ? `${profile.username}@` : ""}{profile.host}</span></span>
            </button><div className="connection-actions"><button type="button" aria-label={t("connections.edit", { name: profile.name })} onClick={() => { setCredentialSecret(""); setPassphraseSecret(""); let authentication = profile.authentication; if (profile.protocol === "sftp" && profile.sftpBackend === "openssh") { if (authentication?.kind === "password") authentication = { kind: "ssh_agent" }; else if (authentication?.kind === "private_key") authentication = { ...authentication, passphrase_credential_id: null }; } setProfileForm({ ...profile, authentication }); }}>✎</button><button type="button" aria-label={t("connections.delete", { name: profile.name })} onClick={() => setDeleteTarget(profile)}>×</button></div>
          </div>)}
          {busy && !profiles.length && <p className="empty-copy" role="status">{t("connections.loading")}</p>}
          {!busy && !profiles.length && <p className="empty-copy">{t("connections.empty")}</p>}
        </nav>
        <div className="sidebar-bottom"><div className="secure-note"><span aria-hidden="true">◆</span><p>{t("connections.secure")}<br /><span>{t("connections.secureDetail")}</span></p></div></div>
      </aside>
      <section className="main-panel" aria-label={t("files.aria")}>
        <div className="page-heading"><div><p className="eyebrow">{t("files.heading")}</p><h2>{selectedProfile?.name ?? t("files.workspaceTitle")}</h2><p className="muted">{selectedProfile ? `${selectedProfile.username ? `${selectedProfile.username}@` : ""}${selectedProfile.host} · ${protocolLabel(selectedProfile)}` : t("files.chooseConnection")}</p></div>
          <div className="heading-actions"><button className="secondary-button" type="button" disabled={!selectedProfile} onClick={() => openTransfer("upload")}>↑ <span>{t("files.upload")}</span></button><button className="primary-button" type="button" disabled={!selectedProfile} onClick={() => openTransfer("download")}>↓ <span>{t("files.download")}</span></button></div>
        </div>
        {error && <div className="error-banner" role="alert"><span>{error}</span><button type="button" aria-label={t("app.dismiss")} onClick={() => setError("")}>×</button></div>}
        <div className="browser-card">
          <div className="browser-toolbar"><div className="breadcrumbs" aria-label={t("files.remotePath")}><button type="button" onClick={() => setDirectory("/")} disabled={!selectedProfile} aria-label={t("files.rootAria")}>⌂</button><span aria-hidden="true">/</span><span className="current-path">{directory === "/" ? t("files.root") : directory.split("/").filter(Boolean).at(-1)}</span></div>
            <div className="file-tools"><label className="search-box"><span aria-hidden="true">⌕</span><input aria-label={t("files.filter")} placeholder={t("files.filter")} value={filter} onChange={(event) => setFilter(event.target.value)} /></label><button className="icon-button small" type="button" aria-label={t("files.refresh")} disabled={!selectedProfile || directoryBusy} onClick={() => setDirectoryRevision((value) => value + 1)}>↻</button></div>
          </div>
          <div className="file-table-wrap"><table className="file-table"><thead><tr><th scope="col">{t("files.name")}</th><th scope="col">{t("files.modified")}</th><th scope="col">{t("files.size")}</th><th scope="col"><span className="sr-only">{t("files.actions")}</span></th></tr></thead><tbody>
            {visibleEntries.map((entry) => <tr key={entry.path}><td><button className="file-name" type="button" disabled={!selectedProfile} onClick={() => entry.kind === "directory" && setDirectory(entry.path)}><span className={`file-icon ${entry.kind}`} aria-hidden="true">{entry.kind === "directory" ? "▰" : "▤"}</span><span>{entry.name}</span></button></td><td className="table-muted">{entry.modifiedAt ? new Intl.DateTimeFormat(i18n.resolvedLanguage ?? "en", { dateStyle: "medium" }).format(new Date(entry.modifiedAt)) : "—"}</td><td className="table-muted">{entry.kind === "directory" ? "—" : formatBytes(entry.size)}</td><td>{entry.kind !== "directory" && <button className="row-menu" type="button" aria-label={t("files.downloadEntry", { name: entry.name })} onClick={() => openTransfer("download", entry)}>↓</button>}</td></tr>)}
            {directoryBusy && <tr><td colSpan={4} className="empty-table" role="status">{t("files.loading")}</td></tr>}
            {!directoryBusy && !selectedProfile && <tr><td colSpan={4} className="empty-table">{t("files.noConnection")}</td></tr>}
            {!directoryBusy && selectedProfile && !visibleEntries.length && <tr><td colSpan={4} className="empty-table">{filter ? t("files.noMatches") : t("files.empty")}</td></tr>}
          </tbody></table></div>
          <div className="browser-footer"><span>{t("files.items", { count: visibleEntries.length })}</span><span>{selectedProfile ? t("files.remoteLocation") : t("files.noConnection")}</span></div>
        </div>
        <section className="queue-section" aria-labelledby="queue-heading"><div className="queue-heading"><div><h2 id="queue-heading">{t("queue.title")}</h2><p className="muted">{t("queue.active", { count: jobs.filter((job) => job.status === "running").length })} · {t("queue.limit", { count: concurrency })}</p></div><button className="text-button" type="button" onClick={() => setQueueSettingsOpen(true)}>{t("queue.settings")} <span aria-hidden="true">›</span></button></div>
          <div className="queue-card">{jobs.map((job) => { const percent = job.totalBytes ? Math.min(100, Math.round((job.bytesTransferred / job.totalBytes) * 100)) : 0; return <article className="job-row" key={job.id}><div className={`job-direction ${job.direction}`} aria-hidden="true">{job.direction === "upload" ? "↑" : "↓"}</div><div className="job-main"><div className="job-title-line"><strong>{job.source.split("/").at(-1)}</strong><span className="job-destination">{job.direction === "upload" ? t("queue.uploadTo", { destination: job.destination }) : t("queue.downloadFrom", { source: job.source })}</span></div><div className="progress-track" role="progressbar" aria-label={t("queue.transferProgress", { name: job.source })} aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100}><span style={{ width: `${percent}%` }} /></div><div className="job-detail">{job.status === "running" ? t("queue.progress", { transferred: formatBytes(job.bytesTransferred), total: formatBytes(job.totalBytes), percent }) : job.status === "queued" ? t("queue.waiting") : job.error ?? t(`status.${job.status}`)}</div></div><StatusPill status={job.status} />{(job.status === "running" || job.status === "queued") && <button className="cancel-button" type="button" onClick={() => void cancelJob(job.id)} aria-label={t("queue.cancel", { name: job.source })}>×</button>}</article>; })}
            {busy && !jobs.length && <p className="empty-copy queue-empty" role="status">{t("queue.loading")}</p>}{!busy && !jobs.length && <p className="empty-copy queue-empty">{t("queue.empty")}</p>}
          </div>
        </section><footer className="content-footer"><span>{t("app.name")} <span className="version">{t("footer.version")}</span></span><span>{t("footer.encryption")}</span></footer>
      </section>
    </div>
    {profileForm && <div className="modal-backdrop" role="presentation"><form className="dialog" aria-labelledby="profile-dialog-title" onSubmit={(event) => void saveProfile(event)}><div className="dialog-heading"><h2 id="profile-dialog-title">{profiles.some((profile) => profile.id === profileForm.id) ? t("connections.editTitle") : t("connections.createTitle")}</h2><button type="button" className="dialog-close" aria-label={t("app.dismiss")} onClick={() => { setCredentialSecret(""); setPassphraseSecret(""); setProfileForm(null); }}>×</button></div>
      <div className="form-grid"><label>{t("connections.profileName")}<input required autoFocus value={profileForm.name} onChange={(event) => setProfileForm({ ...profileForm, name: event.target.value })} /></label><label>{t("connections.host")}<input required autoCapitalize="none" autoComplete="url" placeholder="files.example.com" value={profileForm.host} onChange={(event) => setProfileForm({ ...profileForm, host: event.target.value })} /></label><label>{t("connections.port")}<input type="number" min="1" max="65535" placeholder={String(profileForm.protocol === "sftp" ? 22 : profileForm.ftpsMode === "implicit" ? 990 : 21)} value={profileForm.port ?? ""} onChange={(event) => setProfileForm({ ...profileForm, port: event.target.value ? Number(event.target.value) : null })} /></label><label>{t("connections.username")}<input autoCapitalize="none" autoComplete="username" value={profileForm.username ?? ""} onChange={(event) => setProfileForm({ ...profileForm, username: event.target.value })} /></label>
      <label>{t("connections.protocol")}<select value={profileForm.protocol} onChange={(event) => { const protocol = event.target.value as Protocol; setProfileForm({ ...profileForm, protocol, authentication: protocol === "sftp" ? { kind: "ssh_agent" } : { kind: "anonymous" }, sftpBackend: "embedded", ftpsMode: "auto", port: null }); setCredentialSecret(""); setPassphraseSecret(""); }}><option value="sftp">SFTP</option><option value="ftp">FTP</option><option value="ftps">FTPS</option></select></label>
      {profileForm.protocol === "sftp" && <label>{t("connections.sftpBackend")}<select value={profileForm.sftpBackend} onChange={(event) => { const sftpBackend = event.target.value as SftpBackend; let authentication = profileForm.authentication; if (sftpBackend === "openssh") { if (authentication?.kind === "password") authentication = { kind: "ssh_agent" }; else if (authentication?.kind === "private_key") authentication = { ...authentication, passphrase_credential_id: null }; } setProfileForm({ ...profileForm, sftpBackend, authentication }); setCredentialSecret(""); setPassphraseSecret(""); }}><option value="embedded">{t("protocol.builtInSsh")}</option><option value="openssh">{t("protocol.openssh")}</option></select><small>{t("connections.opensshAdvanced")}</small></label>}
      {profileForm.protocol === "ftps" && <label>{t("connections.ftpsMode")}<select value={profileForm.ftpsMode} onChange={(event) => setProfileForm({ ...profileForm, ftpsMode: event.target.value as FtpsMode, port: null })}><option value="explicit">{t("protocol.explicit")}</option><option value="implicit">{t("protocol.implicit")}</option><option value="auto">{t("protocol.auto")}</option></select><small>{t("connections.noDowngrade")}</small></label>}
      <label>{t("connections.authentication")}<select value={profileForm.authentication?.kind ?? (profileForm.protocol === "sftp" ? "ssh_agent" : "anonymous")} onChange={(event) => {
        const kind = event.target.value;
        const authentication: Authentication | null = kind === "none" ? null : kind === "password" ? { kind, credential_id: profileForm.authentication?.kind === "password" ? profileForm.authentication.credential_id : crypto.randomUUID() } : kind === "private_key" ? { kind, key_path: profileForm.authentication?.kind === "private_key" ? profileForm.authentication.key_path : "", passphrase_credential_id: profileForm.authentication?.kind === "private_key" ? profileForm.authentication.passphrase_credential_id : null } : { kind } as Authentication;
        setProfileForm({ ...profileForm, authentication }); setCredentialSecret(""); setPassphraseSecret("");
      }}>{profileForm.protocol !== "sftp" && <option value="anonymous">{t("connections.anonymous")}</option>}{(profileForm.protocol !== "sftp" || profileForm.sftpBackend === "embedded") && <option value="password">{t("connections.password")}</option>}{profileForm.protocol === "sftp" && <><option value="private_key">{t("connections.privateKey")}</option><option value="ssh_agent">{t("connections.sshAgent")}</option></>}</select>{profileForm.protocol === "sftp" && profileForm.sftpBackend === "openssh" && <small>{t("connections.opensshAuthHelp")}</small>}</label>
      {profileForm.authentication?.kind === "password" && <label>{t("connections.passwordSecret")}<input type="password" autoComplete="new-password" value={credentialSecret} onChange={(event) => setCredentialSecret(event.target.value)} placeholder={profiles.some((p) => p.id === profileForm.id) ? t("connections.leaveBlank") : ""} /></label>}
      {profileForm.authentication?.kind === "private_key" && <><label>{t("connections.privateKeyPath")}<input required value={profileForm.authentication.key_path} onChange={(event) => setProfileForm({ ...profileForm, authentication: { ...profileForm.authentication as Extract<Authentication, {kind:"private_key"}>, key_path: event.target.value } })} /></label>{profileForm.sftpBackend === "embedded" ? <label>{t("connections.passphrase")}<input type="password" autoComplete="new-password" value={passphraseSecret} onChange={(event) => { const secret = event.target.value; setPassphraseSecret(secret); if (secret && profileForm.authentication?.kind === "private_key" && !profileForm.authentication.passphrase_credential_id) setProfileForm({ ...profileForm, authentication: { ...profileForm.authentication, passphrase_credential_id: crypto.randomUUID() } }); }} placeholder={t("connections.optionalPassphrase")} /></label> : <p className="span-two muted">{t("connections.opensshAuthHelp")}</p>}</>}
      <label className="span-two">{t("connections.remoteDirectory")}<input value={profileForm.initialRemoteDirectory ?? "/"} onChange={(event) => setProfileForm({ ...profileForm, initialRemoteDirectory: event.target.value })} /></label></div>
      {error && <p className="form-error" role="alert">{error}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={() => { setCredentialSecret(""); setPassphraseSecret(""); setProfileForm(null); }}>{t("app.cancel")}</button><button className="primary-button" type="submit" disabled={actionBusy}>{actionBusy ? t("app.saving") : t("app.save")}</button></div>
    </form></div>}
    {deleteTarget && <div className="modal-backdrop" role="presentation"><section className="dialog compact-dialog" role="alertdialog" aria-labelledby="delete-dialog-title" aria-describedby="delete-dialog-description"><h2 id="delete-dialog-title">{t("connections.deleteTitle")}</h2><p id="delete-dialog-description">{t("connections.deleteConfirm", { name: deleteTarget.name })}</p>{error && <p className="form-error" role="alert">{error}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={() => setDeleteTarget(null)}>{t("app.cancel")}</button><button className="danger-button" type="button" disabled={actionBusy} onClick={() => void deleteProfile()}>{t("app.delete")}</button></div></section></div>}
    {transferDirection && <div className="modal-backdrop" role="presentation"><form className="dialog" aria-labelledby="transfer-dialog-title" onSubmit={(event) => void queueTransfer(event)}><div className="dialog-heading"><h2 id="transfer-dialog-title">{t(transferDirection === "upload" ? "files.uploadTitle" : "files.downloadTitle")}</h2><button type="button" className="dialog-close" aria-label={t("app.dismiss")} onClick={() => setTransferDirection(null)}>×</button></div><p className="muted">{t(isTauri() ? "files.desktopPathHelp" : "files.browserPathHelp")}</p>
      {transferDirection === "upload" && (isTauri() ? <div className="path-picker"><label htmlFor="local-upload-path">{t("files.localPath")}</label><div><input id="local-upload-path" required readOnly autoFocus value={localPath} placeholder={t("files.noFileSelected")} /><button className="secondary-button" type="button" aria-label={t("files.chooseUploadFile")} onClick={() => void chooseLocalPath()}>{t("files.chooseFile")}</button></div></div> : <label>{t("files.localFile")}<input type="file" required autoFocus aria-label={t("files.localFile")} onChange={(event) => { const file = event.currentTarget.files?.[0] ?? null; setUploadFile(file); if (file) setRemotePath((path) => !path || path === directory ? joinRemote(directory, file.name) : path); }} /></label>)}
      {transferDirection === "download" && isTauri() && <div className="path-picker"><label htmlFor="local-download-path">{t("files.localPath")}</label><div><input id="local-download-path" required readOnly autoFocus value={localPath} placeholder={t("files.noSaveLocation")} /><button className="secondary-button" type="button" aria-label={t("files.chooseSaveLocation")} onClick={() => void chooseLocalPath()}>{t("files.chooseLocation")}</button></div></div>}
      <label>{t("files.remotePath")}<input required value={remotePath} onChange={(event) => setRemotePath(event.target.value)} /></label>{error && <p className="form-error" role="alert">{error}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={() => setTransferDirection(null)}>{t("app.cancel")}</button><button className="primary-button" type="submit" disabled={actionBusy}>{actionBusy ? t("queue.adding") : t("queue.addTransfer")}</button></div>
    </form></div>}
    {queueSettingsOpen && <div className="modal-backdrop" role="presentation"><form className="dialog compact-dialog" aria-labelledby="queue-settings-title" onSubmit={(event) => void applyConcurrency(event)}><div className="dialog-heading"><h2 id="queue-settings-title">{t("queue.settings")}</h2><button type="button" className="dialog-close" aria-label={t("app.dismiss")} onClick={() => setQueueSettingsOpen(false)}>×</button></div><label>{t("queue.concurrency")}<select value={concurrency} onChange={(event) => setConcurrency(Number(event.target.value))}>{[1, 2, 3, 4, 5, 6, 7, 8].map((value) => <option value={value} key={value}>{value}</option>)}</select></label>{error && <p className="form-error" role="alert">{error}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={() => setQueueSettingsOpen(false)}>{t("app.cancel")}</button><button className="primary-button" type="submit" disabled={actionBusy}>{actionBusy ? t("app.saving") : t("app.save")}</button></div></form></div>}
    {!isTauri() && authPromptOpen && <div className="modal-backdrop auth-backdrop" role="presentation"><form className="dialog compact-dialog auth-dialog" role="dialog" aria-modal="true" aria-labelledby="browser-auth-title" onSubmit={submitBearerToken}><div className="dialog-heading"><h2 id="browser-auth-title">{t("auth.title")}</h2></div><p className="muted">{t("auth.description")}</p><label>{t("auth.tokenLabel")}<input type="password" autoFocus autoComplete="off" required value={authBearerInput} onChange={(event) => setAuthBearerInput(event.target.value)} aria-label={t("auth.tokenAria")} /></label>{authPromptError && <p className="form-error" role="alert">{authPromptError}</p>}<div className="dialog-actions"><button className="secondary-button" type="button" onClick={cancelBearerPrompt}>{t("app.cancel")}</button><button className="primary-button" type="submit">{t("auth.continue")}</button></div></form></div>}
    {notice && <div className="toast" role="status"><span>{notice}</span><button type="button" aria-label={t("app.dismiss")} onClick={() => setNotice("")}>×</button></div>}
  </main>;
}

function joinRemote(directory: string, name: string) { if (!name) return directory; return `${directory === "/" ? "" : directory}/${name}`; }
