import { useState, type FormEvent } from "react";
import type { SftpBackend } from "../core/types";
import "./settings-dialog.css";

export type AppearancePreference = "system" | "light" | "dark";
export type LanguagePreference = "en" | "zh-CN";

export interface TransferPreferences {
  concurrency: number;
  overwrite: boolean;
  preserveTime: boolean;
}

export interface SettingsDialogValues {
  appearance: AppearancePreference;
  language: LanguagePreference;
  transfer: TransferPreferences;
  sftpBackend: SftpBackend;
  extraConfigPaths: string[];
  extraKeyPaths: string[];
}

export type SettingsDialogLabel =
  | "title" | "close" | "appearance" | "system" | "light" | "dark" | "language" | "english" | "chinese"
  | "transfer" | "concurrency" | "overwrite" | "preserveTime" | "advanced" | "sftpBackend" | "embedded" | "openssh"
  | "discoveryPaths" | "discoveryHelp" | "configPaths" | "keyPaths" | "pathPlaceholder" | "addPath" | "removePath"
  | "cancel" | "save";

export interface SettingsDialogProps {
  open: boolean;
  values: SettingsDialogValues;
  onChange: (values: SettingsDialogValues) => void;
  onSubmit: (values: SettingsDialogValues) => void;
  onCancel: () => void;
  onAddDiscoveryPath: (kind: "config" | "key", path: string) => void;
  onRemoveDiscoveryPath: (kind: "config" | "key", path: string) => void;
  labels: Record<SettingsDialogLabel, string>;
}

export function SettingsDialog({ open, values, onChange, onSubmit, onCancel, onAddDiscoveryPath, onRemoveDiscoveryPath, labels }: SettingsDialogProps) {
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [configDraft, setConfigDraft] = useState("");
  const [keyDraft, setKeyDraft] = useState("");

  if (!open) return null;

  const update = (next: Partial<SettingsDialogValues>) => onChange({ ...values, ...next });
  const updateTransfer = (next: Partial<TransferPreferences>) => update({ transfer: { ...values.transfer, ...next } });
  const addPath = (kind: "config" | "key") => {
    const draft = kind === "config" ? configDraft : keyDraft;
    const path = draft.trim();
    if (!path) return;
    onAddDiscoveryPath(kind, path);
    if (kind === "config") setConfigDraft(""); else setKeyDraft("");
  };
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    onSubmit(values);
  };

  return <div className="settings-dialog-backdrop" onMouseDown={(event) => { if (event.target === event.currentTarget) onCancel(); }}>
    <form className="settings-dialog" role="dialog" aria-modal="true" aria-labelledby="settings-dialog-title" onSubmit={submit} onKeyDown={(event) => { if (event.key === "Escape") onCancel(); }}>
      <header className="settings-dialog__heading">
        <h2 id="settings-dialog-title">{labels.title}</h2>
        <button className="settings-dialog__close" type="button" aria-label={labels.close} onClick={onCancel}>×</button>
      </header>

      <section className="settings-dialog__section" aria-label={labels.appearance}>
        <label className="settings-dialog__field"><span>{labels.appearance}</span>
          <select value={values.appearance} onChange={(event) => update({ appearance: event.target.value as AppearancePreference })}>
            <option value="system">{labels.system}</option><option value="light">{labels.light}</option><option value="dark">{labels.dark}</option>
          </select>
        </label>
        <label className="settings-dialog__field"><span>{labels.language}</span>
          <select value={values.language} onChange={(event) => update({ language: event.target.value as LanguagePreference })}>
            <option value="en">{labels.english}</option><option value="zh-CN">{labels.chinese}</option>
          </select>
        </label>
      </section>

      <section className="settings-dialog__section" aria-labelledby="settings-transfer-heading">
        <h3 id="settings-transfer-heading">{labels.transfer}</h3>
        <label className="settings-dialog__field"><span>{labels.concurrency}</span>
          <input type="number" min={1} max={8} step={1} value={values.transfer.concurrency} onChange={(event) => updateTransfer({ concurrency: Number(event.target.value) })} />
        </label>
        <label className="settings-dialog__check"><input type="checkbox" checked={values.transfer.overwrite} onChange={(event) => updateTransfer({ overwrite: event.target.checked })} /><span>{labels.overwrite}</span></label>
        <label className="settings-dialog__check"><input type="checkbox" checked={values.transfer.preserveTime} onChange={(event) => updateTransfer({ preserveTime: event.target.checked })} /><span>{labels.preserveTime}</span></label>
      </section>

      <section className="settings-dialog__section settings-dialog__advanced">
        <button className="settings-dialog__disclosure" type="button" aria-expanded={advancedOpen} onClick={() => setAdvancedOpen((current) => !current)}>
          <span aria-hidden="true">{advancedOpen ? "▾" : "▸"}</span>{labels.advanced}
        </button>
        {advancedOpen && <div className="settings-dialog__advanced-content">
          <label className="settings-dialog__field"><span>{labels.sftpBackend}</span>
            <select value={values.sftpBackend} onChange={(event) => update({ sftpBackend: event.target.value as SftpBackend })}>
              <option value="embedded">{labels.embedded}</option><option value="openssh">{labels.openssh}</option>
            </select>
          </label>
          <div className="settings-dialog__paths">
            <h3>{labels.discoveryPaths}</h3><p>{labels.discoveryHelp}</p>
            <PathList kind="config" title={labels.configPaths} paths={values.extraConfigPaths} draft={configDraft} onDraftChange={setConfigDraft} onAdd={addPath} onRemove={onRemoveDiscoveryPath} labels={labels} />
            <PathList kind="key" title={labels.keyPaths} paths={values.extraKeyPaths} draft={keyDraft} onDraftChange={setKeyDraft} onAdd={addPath} onRemove={onRemoveDiscoveryPath} labels={labels} />
          </div>
        </div>}
      </section>

      <footer className="settings-dialog__actions">
        <button className="settings-dialog__secondary" type="button" onClick={onCancel}>{labels.cancel}</button>
        <button className="settings-dialog__primary" type="submit">{labels.save}</button>
      </footer>
    </form>
  </div>;
}

interface PathListProps {
  kind: "config" | "key";
  title: string;
  paths: string[];
  draft: string;
  onDraftChange: (value: string) => void;
  onAdd: (kind: "config" | "key") => void;
  onRemove: (kind: "config" | "key", path: string) => void;
  labels: Record<SettingsDialogLabel, string>;
}

function PathList({ kind, title, paths, draft, onDraftChange, onAdd, onRemove, labels }: PathListProps) {
  return <div className="settings-dialog__path-group">
    <label className="settings-dialog__field"><span>{title}</span>
      <span className="settings-dialog__path-entry"><input value={draft} onChange={(event) => onDraftChange(event.target.value)} placeholder={labels.pathPlaceholder} />
        <button type="button" aria-label={`${labels.addPath}: ${title}`} onClick={() => onAdd(kind)}>+</button></span>
    </label>
    <ul className="settings-dialog__path-list">{paths.map((path) => <li key={path}><span>{path}</span><button type="button" aria-label={`${labels.removePath}: ${path}`} onClick={() => onRemove(kind, path)}>×</button></li>)}</ul>
  </div>;
}
