<p align="center">
  <img src="assets/logo.png" width="96" height="96" alt="WT-Wingman Logo" />
</p>

<h1 align="center">WT-Wingman</h1>

<p align="center">
  A fast, safe, native desktop mod manager for <strong>War Thunder</strong> — manage user skins, sound mods, custom gun sights, custom localization, hangars, and user missions in one place.
</p>

<p align="center">
  <a href="https://github.com/wangdiandao/WT-Wingman/releases/latest"><img src="https://img.shields.io/github/v/release/wangdiandao/WT-Wingman?style=flat-square&label=Release" alt="Latest Release" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4?style=flat-square" alt="Windows 10/11 x64" />
  <a href="LICENSE"><img src="https://img.shields.io/github/license/wangdiandao/WT-Wingman?style=flat-square&label=License" alt="GPL-3.0-or-later" /></a>
</p>

<p align="center">
  English | <a href="README.zh.md">中文</a>
</p>

WT-Wingman is built natively with **Rust** and **GPUI** — no Electron, no embedded browser. It provides a clean Material 3 Expressive interface with dynamic accent colors while operating strictly within War Thunder's official file-level customization directories and documented `config.blk` switches, with **zero memory reading, zero process injection, and zero anti-cheat interference**.

---

## Highlights

- **Overview, Playsets & One-Click Vanilla Mode**: Auto-detect Steam and Gaijin Launcher installations, track game version and live `aces.exe` status, save multiple mod combinations as **Playsets**, switch back to **Vanilla Mode** in one click for troubleshooting, and back up / restore `config.blk` safely.
- **User Skins (`UserSkins`)**: Drag and drop `.zip` / `.7z` / `.rar` archives or folders to import, adopt existing local mods via a two-stage scanner, manage custom cover previews, inspect DDS textures & repair `.tga`↔`.dds` mismatches, and deploy with zero-copy NTFS hardlinks / directory junctions on the same volume.
- **Sound Mods & Voice Packs (`sound/mod`)**: Mix crew voice packs and weapon/engine SFX packs with `.bank`-level **conflict detection**, drag-and-drop priority layering, per-`.bank` switches, FMOD format-version compatibility checks, and automatic `enable_mod` synchronization in `config.blk`.
- **Custom Gun Sights (`UserSights`)**: Organize `.blk` sights by vehicle, class, or universal `all_tanks`, preview reticles on a native GPU Canvas (with day/night background, illumination, and zeroing controls), edit common parameters losslessly, and mirror across multi-account UIDs.
- **Custom Localization Workspace (`lang`)**: Search, bookmark, and edit official `lang/*.csv` strings directly in-app with clean `localization.blk` overlay compilation, 3-way diff review when importing third-party packs, and one-click recompilation after major War Thunder updates so new vehicles never show raw keys.
- **Custom Hangars & User Missions**: First-class management for custom hangars (`hangarBlk` + `content/pkg_local/`) and `UserMissions/`, including lossless hangar lighting/weather tweaks and one-click mission player vehicle replacement.
- **Everyday Safety & In-App Updates**: Automatic write protection while War Thunder is running, config `.zip` backup/restore, sanitized diagnostics export, Light/Dark modes with 6 Material 3 accent palettes, English / Simplified Chinese UI, and SHA-256 verified in-app updates.

---

## Download & Install

> **System Requirements**: Windows 10 / 11 (x64).

Download the latest build from [**GitHub Releases**](https://github.com/wangdiandao/WT-Wingman/releases/latest):

| Package | Best For | Notes |
| --- | --- | --- |
| **`WT-Wingman-<version>-windows-x64-setup.exe`** *(Recommended)* | Daily use & automatic updates | Bilingual (English / 简体中文) NSIS installer for `Program Files` with Start Menu shortcuts and verified one-click in-app updates. |
| **`WT-Wingman-<version>-windows-x64-portable.zip`** | Portable / USB drive use | Extract and run `wt-wingman.exe` directly; includes a `.portable` marker so all settings and managed library data stay inside `WT-Wingman\data`. |

Optional: verify your download against the matching `SHA256SUMS.txt`. See [Installing WT-Wingman](docs/user/install.md) for checksum verification, SmartScreen instructions, silent install flags, and uninstall steps.

---

## Quick Start

1. **Connect War Thunder**: On first launch, click **Auto-Detect** on **Home** or **Settings → Directories** (or browse to your War Thunder folder containing `config.blk`).
2. **Import or Adopt Mods**: Drag and drop mod archives directly into the window, click **Import** on the **Manage** page, or click **Scan All Local Surfaces** to adopt existing skins, sounds, sights, hangars, missions, and localization overlays.
3. **Organize Playsets**: Create a Playset (e.g. *Ground RB* or *Air RB*) and enable the mods you want. Whenever you need a clean client for troubleshooting, switch to **Vanilla Mode** from **Home** in one click.
4. **Launch War Thunder**: Click **Launch Game** from **Home** or launch War Thunder normally via Steam / Gaijin Launcher.

---

## FAQ

<details>
<summary><strong>Is WT-Wingman safe with Easy Anti-Cheat / BattlEye?</strong></summary>

Yes. WT-Wingman only touches War Thunder's officially supported file-level customization directories (`UserSkins`, `sound/mod`, `UserSights`, `lang`, `UserMissions`, custom hangars) and documented `config.blk` flags. It **never reads game memory, never injects into processes, and never modifies protected game files**, and automatically blocks deployments while `aces.exe` is running.

</details>

<details>
<summary><strong>Why keep the Library Directory on the same drive as War Thunder?</strong></summary>

When the managed library and War Thunder share the same NTFS volume, WT-Wingman uses zero-copy **NTFS hardlinks and directory junctions** so switching Playsets is near-instant and consumes no duplicate disk space. You can move the Library Directory anytime in **Settings → Directories**.

</details>

<details>
<summary><strong>New vehicles show raw keys after a major War Thunder update — how do I fix it?</strong></summary>

WT-Wingman automatically detects when official `lang/*.csv` base files change after a game update. Open **Manage → Text** and recompile your overrides against the updated base files to keep both your custom strings and all newly added official entries.

</details>

<details>
<summary><strong>Windows Defender SmartScreen says "Windows protected your PC"?</strong></summary>

Community open-source releases are not commercially code-signed yet, so fresh builds may trigger a SmartScreen prompt. After verifying the file against `SHA256SUMS.txt`, click **More info → Run anyway**.

</details>

<details>
<summary><strong>How do I back up my settings or report a bug?</strong></summary>

Go to **Settings → General → Backup & Diagnostics** to export your settings and localization workspaces (`.zip`), or export a sanitized diagnostics bundle to attach to a GitHub Issue.

</details>

For detailed walkthroughs and troubleshooting, see the [User Guide](docs/user/guide.md) and [FAQ & Troubleshooting](docs/user/faq.md).

---

## Documentation

- **For users**: [Installing WT-Wingman](docs/user/install.md) · [User Guide](docs/user/guide.md) · [FAQ & Troubleshooting](docs/user/faq.md)
- **For contributors**: [Documentation Index](docs/index.md) · [Product Design](docs/design.md) · [System Architecture](docs/architecture.md) · [Development Guide](docs/development.md) · [Contributing](CONTRIBUTING.md)
- **Project**: [Versioning & Releases](docs/release.md) · [Changelog](CHANGELOG.md) · [Security Policy](SECURITY.md)

## Building from Source

Install the Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml) and Visual Studio Build Tools ("Desktop development with C++"), then run:

```powershell
cargo run -p wingman-app --bin wt-wingman
```

See [Development Guide](docs/development.md) for lint, test, and NSIS packaging instructions.

## Disclaimer

WT-Wingman is an independent, community-developed open-source project and is not affiliated with, endorsed by, or associated with Gaijin Network Ltd. or War Thunder. All War Thunder trademarks and game assets belong to their respective owners.

## License

WT-Wingman is licensed under [GPL-3.0-or-later](LICENSE).
