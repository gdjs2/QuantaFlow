# QuantaFlow

QuantaFlow is being built as a Rust file-transfer client with a shared backend
library, a TypeScript/Tauri desktop frontend, a headless CLI, and a
browser-accessible UI.

## Architecture

- `crates/core` owns protocol-neutral models, the shared `CoreApi`, the job
  queue, and internal protocol/discovery abstractions.
- `desktop/src-tauri` is a thin desktop IPC adapter. It calls the Rust core
  library in-process; it must never shell out to the CLI for app functionality.
- `frontend` is the shared TypeScript UI. Tauri uses the platform WebView, while
  browser mode uses a separate HTTP client for a Rust service that also embeds
  the core library.
- English and Simplified Chinese are first-release locales. Translation keys
  and interpolation variables are checked in CI.

The browser UI does not invoke the CLI. Its HTTP service adapter is a transport
boundary for remote deployments; desktop IPC and the CLI use the core library
directly.

# Headless CLI and browser service

The `quantaflow-cli` binary and `quantaflow-server` service embed
`quantaflow-core` directly. The CLI never starts another executable; the HTTP
service adapts browser requests to the same in-process `CoreApi`.

Run the service on loopback by default:

```sh
cargo run -p quantaflow-server -- 127.0.0.1:4179
```

The optional address argument controls the bind address. Binding to a
non-loopback address requires `QUANTAFLOW_BEARER_TOKEN`. The service itself
speaks plain HTTP, so a non-loopback deployment must also be placed behind a
TLS-terminating reverse proxy; bearer authentication does not encrypt traffic.
Set `QUANTAFLOW_CORS_ORIGINS` to a comma-separated list of exact allowed
origins (default: the local Vite origins). Uploads are capped at 512 MiB by
default.

The CLI supports `profile list|create|delete`, `remote ls|mkdir|rename|delete`,
`upload`, `download`, `jobs`, `cancel`, `queue-limit`, and `discover`. Store a
password or private-key passphrase in the operating system credential vault
with `cargo run -p quantaflow-cli -- credential set <credential-id>` (or use
`--stdin` for a secret supplied through standard input); use
`credential delete <credential-id>` to remove it. Secrets are not written to
profile files or included in command-line arguments. Linux vault availability
depends on kernel-keyring support and the configured key expiry.
The GUI's “Save passphrase in system keyring” option is off by default; when
unchecked, the secret is kept only in process memory and will be requested
again after the app or service restarts. Headless workflows opt into keyring
storage with `profile create --store-passphrase`, then populate the returned
credential ID with `credential set`.

Use `download <profile-id> <remote-path> <local-path> --recursive` to copy a
remote directory tree into an existing local destination folder. The GUI's
folder context action and cross-pane drag-and-drop use the same recursive
CoreApi path for uploads and downloads. Symbolic links inside either tree are
not followed.

`profile create <name> <host>` accepts `--protocol sftp|ftp|ftps`,
`--username`, and `--port`. Defaults are SFTP with the embedded backend and
SSH agent, FTP with anonymous auth, and FTPS auto mode with anonymous auth.
Choose `--auth password|private-key|ssh-agent|anonymous`; password auth
generates a credential ID unless `--credential-id` is provided. Private-key
auth requires `--key-path`; add `--store-passphrase` to generate a vault ID or
provide an existing one with `--passphrase-credential-id`. The created JSON
lists IDs to populate with `credential set`. SFTP accepts
`--sftp-backend embedded|openssh`; FTPS accepts `--ftps-mode auto|explicit|implicit`.
OpenSSH SFTP rejects password auth and vault-backed key passphrases; load
encrypted keys into `ssh-agent` before using that backend. Invalid
authentication/protocol and backend/protocol combinations are rejected by
profile validation before saving.

For example, create a password-authenticated FTP profile, then store its
secret using the ID printed in the profile result:

```sh
cargo run -p quantaflow-cli -- profile create ftp-prod ftp.example.com --protocol ftp --username deploy --auth password
cargo run -p quantaflow-cli -- credential set <credential-id>
```

## Development checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix frontend ci
npm --prefix frontend run build
npm --prefix frontend run check:translations
```

Desktop builds require the Tauri platform dependencies listed in the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). CI builds
Linux x86-64, macOS aarch64, and Windows x86-64; Windows aarch64 is currently
an experimental, non-blocking target.

## macOS installer signing

The CI workflow ad-hoc signs the macOS app when Apple signing credentials are
not configured. This avoids the “app is damaged” failure on Apple Silicon, but
it is not notarized, so Gatekeeper may still require **Open Anyway** under
System Settings → Privacy & Security. For normal, no-override downloads, add
these GitHub Actions repository secrets:

- `APPLE_CERTIFICATE`: base64-encoded Developer ID Application `.p12`
- `APPLE_CERTIFICATE_PASSWORD`: password used to export the `.p12`
- `APPLE_SIGNING_IDENTITY`: full Developer ID Application identity (optional;
  CI attempts to discover it from the certificate if omitted)
- `APPLE_API_KEY`: App Store Connect API key ID
- `APPLE_API_ISSUER`: App Store Connect issuer ID
- `APPLE_API_KEY_P8`: contents of the API key `.p8` file

With all required secrets present, CI signs and notarizes the DMG, then checks
the signature and stapled ticket before uploading it. Never put certificate or
notarization secrets in the repository or chat history.
