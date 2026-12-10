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
boundary for remote deployments; desktop IPC and the future CLI use the core
library directly.

The current milestone establishes the workspace, core contracts, queue,
frontend shell, and locale resources. Protocol implementations, discovery, and
the standalone CLI/API service are subsequent work.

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
