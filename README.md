<p align="center">
  <img src="assets/logo.png" width="128" height="128" alt="WT-Wingman Logo" />
</p>

<h1 align="center">WT-Wingman (战雷小帮手)</h1>

<p align="center">
  A fast, native desktop companion for <strong>War Thunder</strong> — manage user skins, sound mods, custom gun sights, and custom localization safely in one place.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4?style=flat-square" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Stack-Rust%20%2B%20GPUI%20%2B%20Material%203-E06C2F?style=flat-square" alt="Rust + GPUI + Material 3" />
  <a href="LICENSE"><img src="https://img.shields.io/github/license/wangdiandao/WT-Wingman?style=flat-square&label=License" alt="GPL-3.0-or-later" /></a>
</p>

<p align="center">
  English | <a href="README.zh.md">中文</a>
</p>

WT-Wingman is built from the ground up with **Rust**, **GPUI**, and [`gpui-material`](https://github.com/wangdiandao/gpui-material) (Material 3 Expressive) — no Electron, no embedded browser. It focuses strictly on War Thunder's official file-level customization features (`UserSkins`, `sound/mod`, `UserSights`, `lang`, and documented `config.blk` flags), with zero memory reading, process injection, or anti-cheat interference.

> **Project status**: Repository scaffolding and architecture/design specifications are initialized. Implementation has not started yet; prebuilt installers will be published on GitHub Releases starting with `0.1.0`.

---

## Planned Highlights

- **Overview & Safe Vanilla Mode**: Auto-detect Steam and Gaijin Launcher installations, monitor game version and running state (`aces.exe`), toggle `config.blk` mod flags safely with automatic backups, and switch between saved mod loadouts or one-click **Vanilla Mode** (clean restore) for troubleshooting.
- **User Skins (`UserSkins`)**: Smart archive import (`.zip` / `.7z` / `.rar` or folder) with automatic nested-folder flattening, vehicle/nation/tag indexing, native 2D texture/thumbnail preview, and zero-bloat enable/disable via hardlink/junction staging.
- **Sound Mods & Voice Packs (`sound/mod`)**: Manage crew voice packs and weapon/engine SFX packs together with `.bank`-level **conflict detection**, drag/priority layering so compatible packs coexist cleanly, and automatic `sound { enable_mod:b=yes }` synchronization.
- **Custom Gun Sights (`UserSights`)**: Organize sights by vehicle, class, or universal `all_tanks`, inspect and edit `.blk` parameters, and preview sight reticles with a lightweight native GPUI Canvas renderer.
- **Custom Localization (`lang`)**: Non-destructive **declarative overlay compiler** over War Thunder's semicolon-delimited `.csv` files — customize kill/hit messages, battle HUD strings, and vehicle/weapon names without breaking UTF-8 encoding or losing newly added strings after a major game update.
- **Daily Comfort & Safety**: Managed library outside the game directory, transactional deployment with rollback, game-running write protection, light/dark themes with dynamic Material 3 accent colors, and English / Simplified Chinese UI.

---

## Documentation

- **For users**: [Installing WT-Wingman](docs/user/install.md) · [User Guide](docs/user/guide.md) · [FAQ & Troubleshooting](docs/user/faq.md)
- **For contributors**: [Documentation Index](docs/index.md) · [Product Design](docs/design.md) · [System Architecture](docs/architecture.md) · [Development Guide](docs/development.md) · [Contributing](CONTRIBUTING.md)
- **Project**: [Versioning & Releases](docs/release.md) · [Changelog](CHANGELOG.md) · [Security Policy](SECURITY.md)

## Disclaimer

WT-Wingman is an independent, community-developed open-source project and is not affiliated with, endorsed by, or associated with Gaijin Network Ltd. or War Thunder. All War Thunder trademarks and game assets belong to their respective owners.

## License

WT-Wingman is licensed under [GPL-3.0-or-later](LICENSE).
