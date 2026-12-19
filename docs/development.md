# Development guide

English | [中文](development.zh.md)

<a id="contribution-workflow-and-branch-naming"></a>

## Contribution workflow, branch naming, and PR/Issue format

- See [CONTRIBUTING.md](../CONTRIBUTING.md) for scope compliance, anti-cheat rules, and review expectations.
- Branch from the latest `main` using lowercase kebab-case `<type>/<short-topic>` (for example `feat/blk-parser`, `fix/loc-csv-bom`, `docs/architecture-update`) and link the tracking issue in the PR description.
- Use `<type>` matching the change purpose: `feat/`, `fix/`, `docs/`, `test/`, `refactor/`, `ci/`, `chore/`, `release/`.
- **Issue format**: User bug reports and feature proposals use the bilingual templates in `.github/ISSUE_TEMPLATE/`. Engineering tracking issues use `<Area>: <concise goal>` as the title and `## Problem` (or `## Summary`), `## Scope`, and `## Acceptance` sections in the body.
- **PR format**: Use Conventional Commits titles (`<type>(<scope>): <concise summary>`) and fill out [`.github/pull_request_template.md`](../.github/pull_request_template.md) with `Closes #<number>`, `## Summary`, and reproducible `## Verification` commands/results.

<a id="workspace-and-module-organization"></a>

## Workspace and module organization

WT-Wingman enforces a unidirectional dependency DAG across a multi-crate Cargo Workspace (see [System architecture](architecture.md#workspace-module-layout-and-dependency-dag)):

- **Headless domain & adaptation crates (`crates/wingman-{blk,config,sys,game,mods,loc,core}`)**: Own all `.blk` parsing, dual-domain persistence, OS abstractions, game discovery, mod deployment, localization CSV compilation, and single-writer orchestration with zero GPUI dependencies.
- **UI foundation (`crates/wingman-ui-kit`)**: Thin design-system wrapper over `gpui-material` (theme tokens, segmented composites, virtualized lists, 2D texture & Canvas reticle previewers) holding zero business state.
- **Desktop application (`crates/wingman-app`)**: Strictly organized as **Shell + Vertical Feature Slices** (`shell/` + `features/{overview,skins,sounds,sights,localization,settings}/`). Workspace DAG and zero-cross-slice-import invariants are guarded by automated tests once the workspace is created, and all crates inherit root `[workspace.lints.rustdoc]` (`broken_intra_doc_links = "deny"`).

<a id="coding-conventions"></a>

## Coding conventions

- **Docs first**: Locate current specs from the [documentation index](index.md). Whenever a change affects architecture, schemas, or user-visible behavior, update both English and Chinese docs (`*.md` and `*.zh.md`) in the same PR.
- **Strict module and slice boundaries**:
  - Keep `wingman-core` and lower crates 100% headless-testable.
  - Keep every UI feature's GPUI `Entity`, `TextFieldState`, `ScrollHandle`, and local `SideSheet` / confirmation views private to that feature; never stuff cross-page fields or global modal enums into the root window.
- **No fake-data UI**: Every control rendered in `wingman-app` must bind to a real `AppCommand` and `AppSnapshot` slice in `wingman-core`.
- **Non-destructive & atomic filesystem operations**:
  - Persist configs, `.blk` patches, and compiled `lang/*.csv` files through same-directory `tempfile -> sync_all -> atomic rename`.
  - Always guard against path traversal (Zip-Slip), symlink/junction escapes, and writes while `aces.exe` is running.
- **Rust engineering practices**: Narrow visibility (`pub(super)` / `pub(crate)`), model library errors cleanly with `thiserror`, prefer static dispatch and closed enums over unnecessary trait objects.

<a id="testing-conventions"></a>

## Testing conventions

Choose the lowest effective testing tier for the behavior under test:

| Tier | Mechanism & location | Coverage |
| --- | --- | --- |
| Pure unit tests | Standard `#[test]` inside `crates/` | `.blk` lossless round-trip & patching, CSV semicolon/BOM parsing & overlay compilation, `.bank` conflict graphs, Zip-Slip path guards, schema migrations. |
| Headless integration tests | `crates/wingman-core/tests/` | End-to-end `AppCoordinator` command serialization, transactional deployment & Vanilla rollback, post-patch localization rebase, and mock `aces.exe` write-lock guards on temporary mock game directories. |
| Headless UI integration tests | `#[gpui::test]` via `gpui_material::test` | Feature slice rendering, `UiStore` sliced refresh isolation, `SideSheet` open/close & focus restoration, Canvas reticle preview & filter flows. |
| Desktop smoke & real-app verification | Manual / `agent-desktop` | Native drag-and-drop import, window geometry persistence, theme/density switching, OS file reveal, and IME input handling. |

Testing rules:

- Prefer plain `#[test]` whenever GPUI `App` / `Window` is not needed.
- Always test file operations against `tempfile::TempDir` mock War Thunder trees — **never** point tests at a developer's real War Thunder installation.
- Keep test fixtures high-signal and clean up obsolete fixtures when behavior evolves.

<a id="upstream-contributions"></a>

## Upstream contributions

- When an issue belongs to `gpui-material`, `gpui-base`, or GPUI, construct a minimal reproduction against the pinned version first.
- Follow the upstream repository's contributing, testing, and licensing rules and keep patches minimal.
- Link the upstream issue/PR from a local tracking issue and document any temporary workaround alongside its removal condition.

<a id="development-environment"></a>

## Development environment

Install [Rustup](https://rustup.rs/) matching the toolchain version pinned in [`rust-toolchain.toml`](../rust-toolchain.toml).

> **Windows** is the primary supported development and desktop target; macOS and Linux support is planned. Once the Cargo workspace is initialized, CI will also run Clippy for headless crates on Ubuntu and macOS to keep non-Windows paths compiling cleanly.

| Platform | Status | Build prerequisites |
| --- | --- | --- |
| Windows 11 x64 | Supported | Visual Studio Build Tools (*Desktop development with C++* workload, MSVC x64 + Windows SDK). |
| macOS (Apple Silicon / x64) | Planned | Xcode Command Line Tools. |
| Linux (Ubuntu 24.04 x64) | Planned | Standard Rust/C toolchain and GPUI Wayland/X11 development headers. |

When developing in parallel Git worktrees, point `CARGO_TARGET_DIR` to the main checkout's `target` directory to reuse incremental build caches. If alternating branches causes stale crate artifacts, run `cargo clean -p <crate>` before re-testing.

<a id="safe-local-testing"></a>

### Safe local testing and game directory isolation

- **Never point dev runs at a real War Thunder installation**: Create a disposable mock game directory containing sample `config.blk`, `UserSkins/`, `sound/mod/`, `UserSights/`, and `lang/` files when running or debugging locally.
- Use `--data-dir <temp-dir>` (or `WT_WINGMAN_DATA_DIR`) when debugging so you do not touch your everyday managed library.
- Debug builds (`debug_assertions`) isolate their default data directory (`%LOCALAPPDATA%\WT-Wingman\WT-Wingman-dev\data`) and single-instance lock (`io.github.wangdiandao.wt-wingman.dev`) from installed release builds.
- Placing an empty `.portable` file next to the executable activates portable mode (`<app_dir>\data`); `--data-dir` and `WT_WINGMAN_DATA_DIR` still take precedence.

<a id="supply-chain-checks"></a>

## Supply-chain and third-party license notices

- Once the Cargo workspace is initialized, CI runs `cargo deny --locked check` with a pinned, checksum-verified `cargo-deny` binary enforcing [`deny.toml`](../deny.toml): RustSec advisories and yanked crates fail the build, `openssl-sys` / `native-tls` are banned in favor of `rustls`, only crates.io sources are allowed, and all dependency licenses must be compatible with `GPL-3.0-or-later`.
- Release packages will ship `LICENSE` alongside a generated `THIRD-PARTY-LICENSES.txt` verified in CI whenever `Cargo.lock` changes.

<a id="local-checks"></a>

## Local checks

Run checks matching your change scope before opening or updating a PR:

```powershell
git diff --check origin/main
```

Once the Cargo workspace is initialized, also run:

```powershell
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
$env:RUSTDOCFLAGS = '-D warnings'; cargo doc --locked --workspace --no-deps --all-features
cargo test --locked --workspace --all-features
# When dependencies change
cargo deny --locked check
```
