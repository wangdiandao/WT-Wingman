# Versioning and releases

English | [中文](release.zh.md)

<a id="version-policy"></a>

## Version policy

All crates in the workspace share the semantic version declared in root `[workspace.package]`. `0.1.0` will be the first public release.

1. **`0.y.z` (prior to `1.0.0`)**
   - Increment `minor` (`y`, resetting `z` to `0`): new user-facing features, core capability expansions, or breaking changes to `wingman-config` / localization overlay schemas.
   - Increment `patch` (`z`): backwards-compatible bug fixes, War Thunder format compatibility updates, dependency security updates, and UI polish.
   - When a release mixes changes, apply the highest applicable bump and document any breaking migration steps in [CHANGELOG.md](../CHANGELOG.md).
2. **`1.0.0` and later**: Strictly follow [SemVer 2.0.0](https://semver.org/).
   - `major`: incompatible changes to config/database schemas, overlay formats, or public crate contracts.
   - `minor`: backwards-compatible new features and deprecations.
   - `patch`: backwards-compatible bug fixes and security patches.

<a id="changelog"></a>

## Changelog

Record user-visible changes under `Unreleased` in [CHANGELOG.md](../CHANGELOG.md) when PRs merge: new features, noticeable fixes, safety/performance improvements, platform requirement changes, and config/overlay migration notes. Pure documentation changes, CI-only tweaks, and internal refactors with no external impact are excluded.

Group entries under:
- `Core & Game Integration`
- `Skins, Sounds & Sights`
- `Localization & Overlays`
- `UI & UX`
- `System & Packaging`
- `Breaking & Migration`

When preparing a release:

1. Audit `Unreleased` against every commit since the previous release tag.
2. Move the release notes under `## X.Y.Z - YYYY-MM-DD`, leaving an empty `## Unreleased` section at the top.
3. Append a `Contributors` list and `Full Changelog` comparison link at the end of the release section and use it directly as the GitHub Release body.

<a id="windows-nsis-packaging"></a>

## Windows packaging plan (NSIS 3.x + Portable ZIP)

Windows distribution will standardize on **NSIS 3.x (MUI2)** plus a reproducible **Portable ZIP** (no parallel WiX/MSI installers):

- **Installer (`WT-Wingman-<version>-windows-x64-setup.exe`)**: Bilingual Simplified Chinese / English wizard, installs cleanly per-user or per-machine without requiring any privileged background service, registers Start Menu / optional Desktop shortcuts and Add/Remove Programs entries, supports `/S` silent upgrades, and gracefully closes a running instance before upgrading.
- **Portable archive (`WT-Wingman-<version>-windows-x64-portable.zip`)**: Contains `WT-Wingman\` with the executable, `LICENSE`, `THIRD-PARTY-LICENSES.txt`, and an empty `.portable` marker file so all config, library metadata, and logs stay under `WT-Wingman\data`.
- **Checksums**: Every release publishes per-artifact `.sha256` files and a combined `SHA256SUMS.txt`. In-app update checks will require a verified SHA-256 digest before installing.
- **Release build profile**: `[profile.release]` will use `lto = "thin"`, `codegen-units = 4`, and `strip = "debuginfo"` (keeping symbol names readable in crash logs while shrinking binary size).

<a id="prepare-and-publish"></a>

## Prepare and publish

1. **Release PR**: Bump `[workspace.package].version` (and internal crate versions), refresh `Cargo.lock`, finalize `CHANGELOG.md`, and verify bilingual docs.
2. **CI & desktop smoke checks**: Confirm all required CI checks pass on `main` (formatting, Clippy, Rustdoc, headless tests, `gpui_material::test` UI tests, `cargo deny`, third-party license check) and run a Windows smoke test against a mock War Thunder installation (game discovery, skin/sound/sight deployment, localization compile/rebase, Vanilla restore, and `config.blk` backup).
3. **Tag & release**: Push an annotated `vX.Y.Z` tag on `main` to trigger the Windows release workflow, which verifies tag/version/`CHANGELOG.md` parity, builds the NSIS installer and portable zip with `SOURCE_DATE_EPOCH`, generates SHA-256 checksums, and publishes the GitHub Release (tags containing `-` such as `0.2.0-rc.1` publish as prereleases).
