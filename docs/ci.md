# Continuous integration

The GitHub Actions workflow in `.github/workflows/ci.yml` is intended to catch
platform and integration failures early, before protocol-server integration
tests are added. It checks formatting, Clippy, the Rust workspace, and the
TypeScript frontend on each supported desktop target.

## Target matrix

| Target | Hosted runner | Rust target | Status |
| --- | --- | --- | --- |
| Linux x86-64 | `ubuntu-24.04` | `x86_64-unknown-linux-gnu` | Required |
| macOS aarch64 | `macos-26` | `aarch64-apple-darwin` | Required |
| Windows x86-64 | `windows-2025` | `x86_64-pc-windows-msvc` | Required |
| Windows aarch64 | `windows-11-arm` | `aarch64-pc-windows-msvc` | Experimental, non-blocking |

Windows aarch64 is attempted on a native Arm64 hosted runner, but remains
non-blocking until Tauri and all native dependencies are verified on that
target. The runner label and toolchain availability should be rechecked when
updating the workflow.

## Local checks

The CI-equivalent checks are:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test --workspace
npm --prefix frontend ci
npm --prefix frontend run build
```

On Debian/Ubuntu, Tauri builds need WebKitGTK and native build dependencies;
the workflow installs them in its Linux job. See the [Tauri prerequisites]
for other systems and current package requirements.

[Tauri prerequisites]: https://v2.tauri.app/start/prerequisites/
