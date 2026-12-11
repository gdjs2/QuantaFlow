import { useState, type FormEvent } from "react";
import type { Authentication, ConnectionProfile, FtpsMode, Protocol, SftpBackend } from "../core/types";
import "./connection-dialog.css";

export function createDefaultConnectionProfile(id = crypto.randomUUID()): ConnectionProfile {
  return { id, name: "", host: "", port: null, username: "", protocol: "sftp", sftpBackend: "embedded", ftpsMode: "auto", authentication: { kind: "ssh_agent" }, initialRemoteDirectory: "/" };
}

export interface ConnectionDialogSecrets {
  password: string;
  passphrase: string;
  storePassphrase: boolean;
}

export interface ConnectionDialogSubmission {
  profile: ConnectionProfile;
  /** Ephemeral form values; consumers should hand them to secure credential storage and clear them. */
  secrets: ConnectionDialogSecrets;
}

export type ConnectionDialogLabel =
  | "title" | "close" | "name" | "host" | "port" | "username" | "protocol" | "sftp" | "ftp" | "ftps"
  | "authentication" | "password" | "privateKey" | "sshAgent" | "anonymous" | "passwordValue" | "privateKeyPath"
  | "browseKey" | "passphrase" | "advanced" | "remoteDirectory" | "sftpBackend" | "embedded" | "openssh" | "rememberPassphrase" | "rememberPassphraseHelp"
  | "ftpsMode" | "auto" | "explicit" | "implicit" | "noDowngrade" | "opensshHelp"
  | "requiredName" | "requiredHost" | "invalidPort" | "requiredKeyPath" | "discoverKeys" | "cancel" | "save" | "saving";

export interface ConnectionDialogProps {
  open: boolean;
  value: ConnectionProfile;
  secrets: ConnectionDialogSecrets;
  busy?: boolean;
  keyPaths?: string[];
  defaultSftpBackend?: SftpBackend;
  error?: string;
  labels: Record<ConnectionDialogLabel, string>;
  onChange: (profile: ConnectionProfile) => void;
  onSecretChange: (field: "password" | "passphrase", value: string) => void;
  onStorePassphraseChange: (store: boolean) => void;
  onSubmit: (submission: ConnectionDialogSubmission) => void;
  onCancel: () => void;
  onDiscoverKeyPaths?: () => void | Promise<void>;
  onRequestKeyPath?: () => void | Promise<string | null>;
}

type ValidationField = "name" | "host" | "port" | "keyPath";

export function ConnectionDialog({ open, value, secrets, busy = false, keyPaths = [], defaultSftpBackend = "embedded", error, labels, onChange, onSecretChange, onStorePassphraseChange, onSubmit, onCancel, onDiscoverKeyPaths, onRequestKeyPath }: ConnectionDialogProps) {
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [validation, setValidation] = useState<Partial<Record<ValidationField, string>>>({});
  if (!open) return null;

  const update = (next: Partial<ConnectionProfile>) => onChange({ ...value, ...next });
  const updateAuthentication = (authentication: Authentication | null) => update({ authentication });
  const validate = (): boolean => {
    const issues: Partial<Record<ValidationField, string>> = {};
    if (!value.name.trim()) issues.name = labels.requiredName;
    if (!value.host.trim()) issues.host = labels.requiredHost;
    if (value.port !== null && (!Number.isInteger(value.port) || value.port < 1 || value.port > 65535)) issues.port = labels.invalidPort;
    if (value.protocol === "sftp" && value.authentication?.kind === "private_key" && !value.authentication.key_path.trim()) issues.keyPath = labels.requiredKeyPath;
    setValidation(issues);
    return Object.keys(issues).length === 0;
  };
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (validate()) onSubmit({ profile: { ...value, name: value.name.trim(), host: value.host.trim(), username: value.username?.trim() || null, initialRemoteDirectory: value.initialRemoteDirectory?.trim() || "/" }, secrets });
  };
  const chooseProtocol = (protocol: Protocol) => {
    const authentication: Authentication = protocol === "sftp" ? { kind: "ssh_agent" } : { kind: "anonymous" };
    update({ protocol, authentication, sftpBackend: defaultSftpBackend, ftpsMode: "auto", port: null });
    onSecretChange("password", ""); onSecretChange("passphrase", ""); setValidation({});
  };
  const chooseAuthentication = (kind: string) => {
    let authentication: Authentication;
    if (kind === "password") authentication = value.authentication?.kind === "password" ? value.authentication : { kind: "password", credential_id: crypto.randomUUID() };
    else if (kind === "private_key") authentication = value.authentication?.kind === "private_key" ? value.authentication : { kind: "private_key", key_path: "", passphrase_credential_id: null };
    else if (kind === "anonymous") authentication = { kind: "anonymous" };
    else authentication = { kind: "ssh_agent" };
    updateAuthentication(authentication);
    onSecretChange("password", ""); onSecretChange("passphrase", "");
    setValidation((current) => ({ ...current, keyPath: undefined }));
  };
  const changePassphrase = (passphrase: string) => {
    onSecretChange("passphrase", passphrase);
    if (value.authentication?.kind === "private_key") {
      const credentialId = passphrase ? `${secrets.storePassphrase ? "" : "session:"}${crypto.randomUUID()}` : null;
      updateAuthentication({ ...value.authentication, passphrase_credential_id: credentialId });
    }
  };
  const changeSftpBackend = (sftpBackend: SftpBackend) => {
    let authentication = value.authentication;
    if (sftpBackend === "openssh") {
      if (authentication?.kind === "password") authentication = { kind: "ssh_agent" };
      else if (authentication?.kind === "private_key") authentication = { ...authentication, passphrase_credential_id: null };
      onSecretChange("password", ""); onSecretChange("passphrase", "");
    }
    update({ sftpBackend, authentication });
  };
  const pickKeyPath = async () => {
    if (!onRequestKeyPath) return;
    const path = await onRequestKeyPath();
    if (path && value.authentication?.kind === "private_key") updateAuthentication({ ...value.authentication, key_path: path });
  };
  const fieldError = (field: ValidationField) => validation[field] ? <span className="connection-dialog__field-error" id={`connection-${field}-error`} role="alert">{validation[field]}</span> : null;

  return <div className="connection-dialog-backdrop" onMouseDown={(event) => { if (event.target === event.currentTarget) onCancel(); }}>
    <form className="connection-dialog" role="dialog" aria-modal="true" aria-labelledby="connection-dialog-title" onSubmit={submit} onKeyDown={(event) => { if (event.key === "Escape" && !busy) onCancel(); }}>
      <header className="connection-dialog__heading">
        <h2 id="connection-dialog-title">{labels.title}</h2>
        <button className="connection-dialog__close" type="button" aria-label={labels.close} onClick={onCancel} disabled={busy}>×</button>
      </header>

      <section className="connection-dialog__common" aria-label={labels.title}>
        <div className="connection-dialog__grid">
          <label className="connection-dialog__field"><span>{labels.name}</span><input autoFocus autoComplete="off" value={value.name} onChange={(event) => update({ name: event.target.value })} aria-invalid={Boolean(validation.name)} aria-describedby={validation.name ? "connection-name-error" : undefined} />{fieldError("name")}</label>
          <label className="connection-dialog__field"><span>{labels.host}</span><input autoCapitalize="none" autoComplete="url" value={value.host} onChange={(event) => update({ host: event.target.value })} aria-invalid={Boolean(validation.host)} aria-describedby={validation.host ? "connection-host-error" : undefined} />{fieldError("host")}</label>
          <label className="connection-dialog__field"><span>{labels.port}</span><input type="number" min="1" max="65535" step="1" value={value.port ?? ""} onChange={(event) => update({ port: event.target.value ? Number(event.target.value) : null })} aria-invalid={Boolean(validation.port)} aria-describedby={validation.port ? "connection-port-error" : undefined} />{fieldError("port")}</label>
          <label className="connection-dialog__field"><span>{labels.username}</span><input autoCapitalize="none" autoComplete="username" value={value.username ?? ""} onChange={(event) => update({ username: event.target.value })} /></label>
          <label className="connection-dialog__field"><span>{labels.protocol}</span><select value={value.protocol} onChange={(event) => chooseProtocol(event.target.value as Protocol)}><option value="sftp">{labels.sftp}</option><option value="ftp">{labels.ftp}</option><option value="ftps">{labels.ftps}</option></select></label>
        </div>

        {value.protocol === "sftp" ? <>
          <label className="connection-dialog__field"><span>{labels.authentication}</span>
            <select value={value.authentication?.kind === "private_key" || value.authentication?.kind === "password" || value.authentication?.kind === "ssh_agent" ? value.authentication.kind : "ssh_agent"} onChange={(event) => chooseAuthentication(event.target.value)}>
              {value.sftpBackend === "embedded" && <option value="password">{labels.password}</option>}<option value="private_key">{labels.privateKey}</option><option value="ssh_agent">{labels.sshAgent}</option>
            </select>
          </label>
          {value.authentication?.kind === "password" && <label className="connection-dialog__field"><span>{labels.passwordValue}</span><input type="password" autoComplete="new-password" value={secrets.password} onChange={(event) => onSecretChange("password", event.target.value)} /></label>}
          {value.authentication?.kind === "private_key" && <>
            <label className="connection-dialog__field"><span>{labels.privateKeyPath}</span>
              <span className="connection-dialog__key-row"><input value={value.authentication.key_path} onChange={(event) => updateAuthentication({ ...value.authentication as Extract<Authentication, { kind: "private_key" }>, key_path: event.target.value })} aria-invalid={Boolean(validation.keyPath)} aria-describedby={validation.keyPath ? "connection-keyPath-error" : undefined} />
                {onRequestKeyPath && <button className="connection-dialog__secondary" type="button" onClick={() => void pickKeyPath()}>{labels.browseKey}</button>}
              </span>{fieldError("keyPath")}
            </label>
            {keyPaths.length > 0 && <label className="connection-dialog__field"><span>{labels.privateKey}</span><select value="" onChange={(event) => { if (event.target.value && value.authentication?.kind === "private_key") updateAuthentication({ ...value.authentication, key_path: event.target.value }); }}><option value="" disabled>{labels.privateKeyPath}</option>{keyPaths.map((path) => <option key={path} value={path}>{path}</option>)}</select></label>}
            {value.sftpBackend === "embedded" && <><label className="connection-dialog__field"><span>{labels.passphrase}</span><input type="password" autoComplete="new-password" value={secrets.passphrase} onChange={(event) => changePassphrase(event.target.value)} /></label><label className="connection-dialog__check"><input type="checkbox" checked={secrets.storePassphrase} onChange={(event) => { const store = event.target.checked; onStorePassphraseChange(store); if (secrets.passphrase && value.authentication?.kind === "private_key") updateAuthentication({ ...value.authentication, passphrase_credential_id: `${store ? "" : "session:"}${crypto.randomUUID()}` }); }} /><span><strong>{labels.rememberPassphrase}</strong><small>{labels.rememberPassphraseHelp}</small></span></label></>}
          </>}
        </> : <>
          <label className="connection-dialog__field"><span>{labels.authentication}</span><select value={value.authentication?.kind === "password" ? "password" : "anonymous"} onChange={(event) => chooseAuthentication(event.target.value)}><option value="anonymous">{labels.anonymous}</option><option value="password">{labels.password}</option></select></label>
          {value.authentication?.kind === "password" && <label className="connection-dialog__field"><span>{labels.passwordValue}</span><input type="password" autoComplete="new-password" value={secrets.password} onChange={(event) => onSecretChange("password", event.target.value)} /></label>}
        </>}
      </section>

      <section className="connection-dialog__advanced">
        <button className="connection-dialog__disclosure" type="button" aria-expanded={advancedOpen} onClick={() => setAdvancedOpen((current) => !current)}><span aria-hidden="true">{advancedOpen ? "▾" : "▸"}</span>{labels.advanced}</button>
        {advancedOpen && <div className="connection-dialog__advanced-content">
          {value.protocol === "sftp" && <>
            <label className="connection-dialog__field"><span>{labels.sftpBackend}</span><select value={value.sftpBackend} onChange={(event) => changeSftpBackend(event.target.value as SftpBackend)}><option value="embedded">{labels.embedded}</option><option value="openssh">{labels.openssh}</option></select></label>
            {value.sftpBackend === "openssh" && <p className="connection-dialog__help">{labels.opensshHelp}</p>}
          </>}
          {value.protocol === "ftps" && <>
            <label className="connection-dialog__field"><span>{labels.ftpsMode}</span><select value={value.ftpsMode} onChange={(event) => update({ ftpsMode: event.target.value as FtpsMode, port: null })}><option value="auto">{labels.auto}</option><option value="explicit">{labels.explicit}</option><option value="implicit">{labels.implicit}</option></select></label>
            <p className="connection-dialog__help" role="note">{labels.noDowngrade}</p>
          </>}
          <label className="connection-dialog__field"><span>{labels.remoteDirectory}</span><input value={value.initialRemoteDirectory ?? "/"} onChange={(event) => update({ initialRemoteDirectory: event.target.value })} /></label>
          {onDiscoverKeyPaths && value.protocol === "sftp" && <button className="connection-dialog__text-button" type="button" onClick={() => void onDiscoverKeyPaths()}>{labels.discoverKeys}</button>}
        </div>}
      </section>

      {error && <p className="connection-dialog__error" role="alert">{error}</p>}
      <footer className="connection-dialog__actions"><button className="connection-dialog__secondary" type="button" onClick={onCancel} disabled={busy}>{labels.cancel}</button><button className="connection-dialog__primary" type="submit" disabled={busy}>{busy ? labels.saving : labels.save}</button></footer>
    </form>
  </div>;
}
