# Changelog

See [versioning and releases](docs/release.md) for the version policy and release process.

## Unreleased

### Core & Game Integration

- Added 7 headless backend crates (`wingman-blk`, `wingman-sys`, `wingman-game`, `wingman-config`, `wingman-loc`, `wingman-mods`, and `wingman-core`) implementing compliant file-level War Thunder mod management with path-traversal protection and atomic config/ledger persistence.
- Added multi-source War Thunder installation discovery (Windows Registry, Steam `libraryfolders.vdf`, Gaijin Launcher, and manual paths), game version detection, live `aces.exe` process monitoring, per-UID `UserSights` discovery, and comment-preserving `config.blk` patching with backup.
- Added Playsets (`播放集`) with Vanilla Mode (`纯净模式`) and diff-based fast reconciliation for switching mod loadouts without re-deploying unchanged files.

### Skins, Sounds & Sights

- Added human-readable `UserSkins/` deploy folder naming, universal mod renaming, pure-Rust DDS texture header inspection, lossless `.tga`↔`.dds` skin `.blk` mismatch repair, FMOD major-version staleness tracking, `content/` asset overlap checks, local `lang/units.csv` vehicle name lookup, and multi-category adoption for existing `UserSights`, `sound/mod`, and `UserMissions`.
- Added lossless `matchExpClass` auto-patching for bare UserSight `.blk` files targeting `all_tanks` and post-import sight scope / `matchExpClass` management without mutating `global.blk`.
- Added 6-type content-based resource sniffing and archive ingestion (`.zip`, `.rar`, `.7z`, folders, and single files) for Skins, Sounds, Sights, Localization, Hangars, and User Missions / Test Drives, including multi-variant selection and diagnostics.
- Added deterministic sound `.bank` conflict detection and priority layering, plus first-class Hangar and User Mission / Test Drive deployment.

### Localization & Overlays

- Added localization overlay extraction and compilation for Modular BLK overlays (Paradigm A) and CSV/pack-JSON overlays with encoding detection, stable ordering, and clean restoration.

### UI & UX

- Added floating detail `SideSheet` drawers for Skins (preview image, DDS specs, missing textures, `.tga`↔`.dds` repair, rename), Sounds (per-`.bank` switches, conflict attribution, major-version verification, effective `sound/mod/` map), Hangars, and Missions (`content/` overlap detection, rename), plus live Manage search, contextual adopt actions, and Playset Rename / Clone controls.
- Upgraded UserSight import & management UX: structured `UserSights/<vehicle_id>/` packs now display a read-only target summary instead of ignored scope inputs, bare `.blk` sights offer default-on automatic `matchExpClass` patching, and clicking a Sight card opens a floating detail `SideSheet` to inspect real target directories / `.blk` files and adjust bare-sight scope.
- Aligned the Home bottom status cards (`config.blk` and Library) to equal height so their bottom edges stay flush.
- Removed redundant `.bank` / `.blk` file counts, Sound domain tags, Hangar custom-assets tags, and Sight target-scope / vehicle badges from Manage resource cards and Import Sheet variant summaries.
- Wired `wingman-app` to `wingman-core` and removed all mock data, adding the sniffing Import Sheet, 6-category Manage workspace (`Skins`, `Sounds`, `Sights`, `Localization`, `Hangars`, `Missions`), and Playset management menu.
- Decoupled Manage's edited playset from Home's active playset (with read-only Vanilla Mode viewing), added whole-card floating drag-and-drop sound reordering with smooth slide animations, unified fixed-height mod cards, and moved notifications to a floating bottom-right snackbar.
- Added Appearance theme settings (`System` / `Light` / `Dark`), bottom-pinned Settings navigation, and a live running-state Home Hero card with a soft muted sage-green accent when War Thunder is running.
- Initialized the Rust / GPUI / `gpui-material` desktop UI prototype (`wingman-app`) with a collapsible 3-item sidebar (`Home`, `Manage`, `Settings`), a connected Material 3 pill `ButtonGroup` category switcher on `Manage` (`Skins`, `Sounds`, `Sights`, `Localization`), minimalist file-metadata Cards, dynamic sound `.bank` conflict detection & priority reordering, Vanilla Mode / loadout toggles, and live `zh-CN` / `en-US` language switching backed by mock data.
- Fixed collapsible sidebar icon alignment with the title bar toggle button across expanded and collapsed states, restored Material 3 Expressive button ripple/press morph animations on sidebar navigation items, and removed the hover tooltip overlay on the title bar sidebar toggle button.
- Fixed sound `.bank` conflict badges alternating order and flickering on re-render by computing pack conflicts in deterministic sorted order (`BTreeMap`).

<!--
Group user-visible entries under:
### Core & Game Integration
### Skins, Sounds & Sights
### Localization & Overlays
### UI & UX
### System & Packaging
### Breaking & Migration
-->
