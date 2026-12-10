# Continuous integration

The GitHub Actions workflow in `.github/workflows/ci.yml` runs the same Rust
workspace and frontend checks on every supported desktop target. Each runner
uses stable Rust (with `rustfmt` and `clippy`) and Node.js 24; Cargo and npm
dependencies are cached between runs. The workflow initializes Git clones with
the SHA-256 object format used by this GitHub repository before checkout.

## Target matrix

| Target | Hosted runner | Rust target | Native Tauri prerequisites | Status |
| --- | --- | --- | --- | --- |
| Linux x86-64 | `ubuntu-24.04` | `x86_64-unknown-linux-gnu` | Installed by CI: C/C++ build tools, CMake and Perl for AWS-LC, pkg-config and D-Bus development files, GTK 3, WebKitGTK 4.1, Ayatana AppIndicator, librsvg, OpenSSL, xdo, and patchelf | Required |
| macOS aarch64 | `macos-26` | `aarch64-apple-darwin` | Xcode Command Line Tools provided by the hosted image | Required |
| Windows x86-64 | `windows-2025` | `x86_64-pc-windows-msvc` | MSVC C++ Build Tools and WebView2 runtime provided by the hosted image | Required |
| Windows aarch64 | `windows-11-arm` | `aarch64-pc-windows-msvc` | Native Arm64 hosted image; availability of the full MSVC/WebView2 toolchain is still being validated | Experimental, non-blocking |

Windows aarch64 remains non-blocking until Tauri and all native dependencies
are verified on that target. Recheck its runner label and toolchain availability
when updating the workflow. See the [Tauri prerequisites] for current platform
requirements.

## Checks

Each matrix entry runs:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --target <runner-target> -- -D warnings`
- `cargo check --workspace --all-targets --target <runner-target>`
- `cargo test --workspace --target <runner-target>`
- `npm --prefix frontend run build`
- `npm --prefix frontend run check:translations`

The Cargo commands use `--workspace`, which currently includes both
`crates/core` (the russh/AWS-LC SFTP and suppaftp/Rustls FTP/FTPS backends) and
`desktop/src-tauri`. The frontend build checks the React/TypeScript Tauri GUI,
and the translation check compares the English and Simplified Chinese locale
keys.

To run the equivalent checks locally (without a cross-target override):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test --workspace
npm --prefix frontend ci
npm --prefix frontend run build
npm --prefix frontend run check:translations
```

On Debian/Ubuntu, Tauri builds need WebKitGTK and native build dependencies;
the workflow installs them in its Linux job. It also installs CMake and Perl
alongside the C/C++ toolchain for AWS-LC's native build. See the [Tauri
prerequisites] for other systems and current package requirements.

[Tauri prerequisites]: https://v2.tauri.app/start/prerequisites/
