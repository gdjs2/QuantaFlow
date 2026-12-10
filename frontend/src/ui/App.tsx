import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { createTransferClient } from "../core/createClient";
import type { ConnectionProfile, RemoteEntry, TransferClient, TransferJob } from "../core/types";

const client: TransferClient = createTransferClient();
type Translate = TFunction;

function formatBytes(bytes?: number): string {
  if (bytes === undefined) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index++;
  }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[index]}`;
}

function formatDate(value: string | undefined, language: string): string {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return new Intl.DateTimeFormat(language, { dateStyle: "medium" }).format(date);
}

function protocolLabel(profile: ConnectionProfile, t: Translate) {
  if (profile.protocol === "sftp") return `${t("protocol.sftp")} · ${t(profile.sftpBackend === "embedded" ? "protocol.builtInSsh" : "protocol.openssh")}`;
  if (profile.protocol === "ftps") return t("protocol.ftps", { mode: profile.ftpsMode });
  return t("protocol.ftp");
}

function StatusPill({ status }: { status: TransferJob["status"] }) {
  const { t } = useTranslation();
  return <span className={`status status-${status}`}>{t(`status.${status}`)}</span>;
}

export default function App() {
  const { t, i18n } = useTranslation();
  const [profiles, setProfiles] = useState<ConnectionProfile[]>([]);
  const [selectedId, setSelectedId] = useState("");
  const [entries, setEntries] = useState<RemoteEntry[]>([]);
  const [jobs, setJobs] = useState<TransferJob[]>([]);
  const [directory, setDirectory] = useState("/");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(true);
  const selectedProfile = useMemo(() => profiles.find((profile) => profile.id === selectedId), [profiles, selectedId]);

  async function refresh() {
    setBusy(true);
    try {
      const [savedProfiles, currentJobs] = await Promise.all([client.listProfiles(), client.listJobs()]);
      setProfiles(savedProfiles);
      setSelectedId((current) => current || savedProfiles[0]?.id || "");
      setJobs(currentJobs);
    } catch (error) {
      setNotice(error instanceof Error ? error.message : t("notice.loadFailed"));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    void refresh();
  }, []);

  useEffect(() => {
    if (!selectedId) return;
    let active = true;
    void client.listDirectory(selectedId, directory).then((items) => {
      if (active) setEntries(items);
    }).catch((error: unknown) => {
      if (active) setNotice(error instanceof Error ? error.message : t("notice.listFailed"));
    });
    return () => { active = false; };
  }, [selectedId, directory]);

  async function queueDemoTransfer(direction: "upload" | "download") {
    if (!selectedProfile) return;
    const localPath = direction === "download" ? "~/Downloads/quarterly-summary.csv" : "~/Documents/notes.txt";
    const remotePath = direction === "download" ? `${directory}quarterly-summary.csv` : `${directory}notes.txt`;
    try {
      await client.enqueueTransfer(selectedProfile.id, localPath, remotePath, direction);
      setJobs(await client.listJobs());
      setNotice(t("queue.added"));
    } catch (error) {
      setNotice(error instanceof Error ? error.message : t("notice.queueFailed"));
    }
  }

  async function cancelJob(jobId: string) {
    try {
      await client.cancelJob(jobId);
      setJobs(await client.listJobs());
    } catch (error) {
      setNotice(error instanceof Error ? error.message : t("notice.cancelFailed"));
    }
  }

  return (
    <main className="app-shell">
      <header className="topbar">
        <a className="brand" href="#workspace" aria-label={t("app.home")}>
          <span className="brand-mark" aria-hidden="true">Q</span>
          <span>{t("app.name")}</span>
        </a>
        <div className="topbar-right">
          <span className="connection-indicator"><span aria-hidden="true" /> {t("app.demo")}</span>
          <label className="language-control">
            <span className="sr-only">{t("app.language")}</span>
            <select aria-label={t("app.language")} value={i18n.resolvedLanguage === "zh-CN" ? "zh-CN" : "en"} onChange={(event) => void i18n.changeLanguage(event.target.value)}>
              <option value="en">English</option>
              <option value="zh-CN">简体中文</option>
            </select>
          </label>
          <button className="icon-button" type="button" aria-label={t("app.refresh")} onClick={() => void refresh()} title={t("app.refresh")}>↻</button>
          <button className="avatar" type="button" aria-label={t("app.account")}>A</button>
        </div>
      </header>

      <div className="workspace-layout" id="workspace">
        <aside className="sidebar" aria-label={t("connections.aria")}>
          <div className="sidebar-heading">
            <div>
                <p className="eyebrow">{t("connections.workspace")}</p>
                <h1>{t("connections.title")}</h1>
            </div>
              <button className="icon-button add-button" type="button" aria-label={t("connections.add")} onClick={() => setNotice(t("notice.connectionEditor"))}>+</button>
          </div>
          <button className="sidebar-action" type="button" onClick={() => void client.discoverHosts().then((hosts) => {
            setNotice(t("notice.discovered", { count: String(hosts.length) }));
          }).catch((error: unknown) => setNotice(error instanceof Error ? error.message : t("notice.discoveryFailed")))}>
            <span className="action-icon" aria-hidden="true">⌕</span> {t("connections.discover")}
          </button>
          <p className="section-label">{t("connections.section")}</p>
          <nav className="connection-list" aria-label={t("connections.savedAria")}>
            {profiles.map((profile) => (
              <button key={profile.id} className={`connection-item ${selectedId === profile.id ? "selected" : ""}`} type="button" onClick={() => { setSelectedId(profile.id); setDirectory("/"); }}>
                <span className={`protocol-icon protocol-${profile.protocol}`} aria-hidden="true">{profile.protocol === "sftp" ? "S" : profile.protocol === "ftps" ? "T" : "F"}</span>
                <span className="connection-copy">
                  <span className="connection-name">{profile.name}</span>
                  <span className="connection-host">{profile.username}@{profile.host}</span>
                </span>
                {"discovered" in profile && profile.discovered && <span className="discovered-dot" aria-label="Discovered host" title="Discovered host" />}
              </button>
            ))}
            {!profiles.length && !busy && <p className="empty-copy">{t("connections.empty")}</p>}
          </nav>
          <div className="sidebar-bottom">
            <div className="secure-note"><span aria-hidden="true">◆</span><p>{t("connections.secure")}<br /><span>{t("connections.secureDetail")}</span></p></div>
            <button className="sidebar-footer-button" type="button" onClick={() => setNotice(t("notice.settings"))}>⚙ <span>{t("connections.settings")}</span></button>
          </div>
        </aside>

        <section className="main-panel" aria-label={t("files.aria")}>
          <div className="page-heading">
            <div>
              <p className="eyebrow">{t("files.heading")}</p>
              <h2>{selectedProfile?.name ?? t("files.workspaceTitle")}</h2>
              <p className="muted">{selectedProfile ? `${selectedProfile.username ? `${selectedProfile.username}@` : ""}${selectedProfile.host} · ${protocolLabel(selectedProfile, t)}` : t("files.chooseConnection")}</p>
            </div>
            <div className="heading-actions">
              <button className="secondary-button" type="button" onClick={() => void queueDemoTransfer("upload")}>↑ <span>{t("files.upload")}</span></button>
              <button className="primary-button" type="button" onClick={() => void queueDemoTransfer("download")}>↓ <span>{t("files.download")}</span></button>
            </div>
          </div>

          <div className="browser-card">
            <div className="browser-toolbar">
              <div className="breadcrumbs" aria-label={t("files.remotePath")}>
                <button type="button" onClick={() => setDirectory("/")} aria-label={t("files.rootAria")}>⌂</button>
                <span aria-hidden="true">/</span>
                <span className="current-path">{directory === "/" ? t("files.root") : directory.split("/").filter(Boolean).at(-1)}</span>
              </div>
              <div className="file-tools">
                <label className="search-box"><span aria-hidden="true">⌕</span><input aria-label={t("files.filter")} placeholder={t("files.filter")} /></label>
                <button className="icon-button small" type="button" aria-label={t("files.more")} onClick={() => setNotice(t("notice.fileActions"))}>•••</button>
              </div>
            </div>
            <div className="file-table-wrap">
              <table className="file-table">
                <thead><tr><th scope="col">{t("files.name")}</th><th scope="col">{t("files.modified")}</th><th scope="col">{t("files.size")}</th><th scope="col"><span className="sr-only">{t("files.more")}</span></th></tr></thead>
                <tbody>
                  {entries.map((entry) => (
                    <tr key={entry.path}>
                      <td>
                        <button className="file-name" type="button" onClick={() => entry.kind === "directory" && setDirectory(entry.path)}>
                          <span className={`file-icon ${entry.kind}`} aria-hidden="true">{entry.kind === "directory" ? "▰" : "▤"}</span>
                          <span>{entry.name}</span>
                        </button>
                      </td>
                      <td className="table-muted">{formatDate(entry.modifiedAt, i18n.resolvedLanguage ?? "en")}</td>
                      <td className="table-muted">{entry.kind === "directory" ? "—" : formatBytes(entry.size)}</td>
                      <td><button className="row-menu" type="button" aria-label={t("files.actionsFor", { name: entry.name })} onClick={() => setNotice(t("files.actionsFor", { name: entry.name }))}>•••</button></td>
                    </tr>
                  ))}
                  {!entries.length && <tr><td colSpan={4} className="empty-table">{busy ? t("files.loading") : t("files.empty")}</td></tr>}
                </tbody>
              </table>
            </div>
            <div className="browser-footer"><span>{t("files.items", { count: entries.length })}</span><span>{t("files.remoteLocation")}</span></div>
          </div>

          <section className="queue-section" aria-labelledby="queue-heading">
            <div className="queue-heading">
              <div><h2 id="queue-heading">{t("queue.title")}</h2><p className="muted">{t("queue.active", { count: jobs.filter((job) => job.status === "running").length })} · {t("queue.limit", { count: 2 })}</p></div>
              <button className="text-button" type="button" onClick={() => setNotice(t("notice.queueSettings"))}>{t("queue.settings")} <span aria-hidden="true">›</span></button>
            </div>
            <div className="queue-card">
              {jobs.map((job) => {
                const percent = job.totalBytes ? Math.min(100, Math.round((job.bytesTransferred / job.totalBytes) * 100)) : 0;
                return <article className="job-row" key={job.id}>
                  <div className={`job-direction ${job.direction}`} aria-hidden="true">{job.direction === "upload" ? "↑" : "↓"}</div>
                  <div className="job-main">
                    <div className="job-title-line"><strong>{job.source.split("/").at(-1)}</strong><span className="job-destination">{job.direction === "upload" ? t("queue.uploadTo", { destination: job.destination }) : t("queue.downloadFrom", { source: job.source })}</span></div>
                    <div className="progress-track" role="progressbar" aria-label={t("queue.transferProgress", { name: job.source })} aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100}><span style={{ width: `${percent}%` }} /></div>
                    <div className="job-detail">{job.status === "running" ? t("queue.progress", { transferred: formatBytes(job.bytesTransferred), total: formatBytes(job.totalBytes), percent: String(percent) }) : job.status === "queued" ? t("queue.waiting") : job.error ?? t(`status.${job.status}`)}</div>
                  </div>
                  <StatusPill status={job.status} />
                  {(job.status === "running" || job.status === "queued") && <button className="cancel-button" type="button" onClick={() => void cancelJob(job.id)} aria-label={t("queue.cancel", { name: job.source })}>×</button>}
                </article>;
              })}
              {!jobs.length && <p className="empty-copy queue-empty">{t("queue.empty")}</p>}
            </div>
          </section>
          <footer className="content-footer"><span>{t("app.name")} <span className="version">{t("footer.version")}</span></span><span>{t("footer.encryption")}</span></footer>
        </section>
      </div>
      {notice && <div className="toast" role="status"><span>{notice}</span><button type="button" aria-label={t("app.dismiss")} onClick={() => setNotice("")}>×</button></div>}
    </main>
  );
}
