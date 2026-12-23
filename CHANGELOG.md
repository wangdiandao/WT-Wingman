# Changelog

See [versioning and releases](docs/release.md) for the version policy and release process.

## Unreleased

### Changed

- Removed NTFS directory junctions and file symlinks (`FILE_ATTRIBUTE_REPARSE_POINT`) from War Thunder game directory deployment across `UserSkins/`, `UserSights/`, `UserMissions/`, and single-file surfaces (which War Thunder's Dagor Engine ignores); all surfaces now deploy as real physical directories using same-volume file-level NTFS hardlinks or cross-volume copies, automatically migrating legacy junction/symlink ledger entries on reconcile.
- Gated the Settings deployment strategy selector by same-volume status: `File Hardlink` and `Always Copy` are offered when the library shares a volume with War Thunder, while cross-volume setups show only `Always Copy`.
- Changing the file deployment strategy (`AutoHardlink` ↔ `AlwaysCopy`) now immediately reconciles active non-localization surfaces in the background (converting existing hardlinks to physical copies and vice versa on the same volume) instead of waiting for a manual toggle or playset switch.
- Decoupled skin display/remark names from deployed `<WT_ROOT>/UserSkins/` folder names: `WingmanCore::rename_mod` for skins now updates only `display_name` (even while War Thunder is running), and a separate `WingmanCore::set_skin_deploy_folder` action + inline editor in `SkinDetailSheet` lets users edit the in-game `UserSkins/` folder independently with a non-ASCII compatibility warning.
- Removed the "Clone to vehicle" feature from Skins (UI picker in `SkinDetailSheet`, `WingmanCore::clone_skin_for_vehicle`, and `wingman_mods::clone_skin_blk_for_vehicle`).

### Fixed

- Fixed vertical UI layout shift when triggering `Scan & Adopt` or import operations by rendering the global indeterminate `LinearProgress` bar as an absolute top overlay below the title bar instead of inserting it into the main flex column.
- Filtered out local adoption candidates whose content is already byte-for-byte present in the managed library during `Scan & Adopt` (recording them under skipped items as `AlreadyInLibrary`), so re-scanning after adopting no longer resurfaces already-adopted mods.

## 0.1.1 - 2026-12-22

### UI & UX

- Refined WT-Wingman's default color palette to a crisp slate-and-avionics-blue scheme (`#4E9AF1` seed with tuned dark/light surface contrast and a calm slate-teal War Thunder running Hero Card) and streamlined the Manage filter toolbar to a compact `32px` hierarchy (ghost status toggles, icon-only favorite/sort/multi-select buttons, compact search input, and a `Filled` primary Import split button).

**Full Changelog**: https://github.com/wangdiandao/WT-Wingman/compare/v0.1.0...v0.1.1

## 0.1.0 - 2026-12-22

### System & Packaging

- Added the locked Windows NSIS 3.x (MUI2) bilingual installer (`packaging/windows/nsis/wt-wingman.nsi`), reproducible portable `.zip` packaging (`scripts/build-nsis-installer.ps1`), automated `THIRD-PARTY-LICENSES.txt` notice generation (`scripts/third-party-licenses.py`), and the `Release Windows` GitHub Actions workflow (`.github/workflows/release-windows.yml`) producing SHA-256 checksum manifests (`*.sha256` and `SHA256SUMS.txt`).
- Added an in-app GitHub Releases updater (`wingman-core::updater`) with SemVer comparison, streaming HTTPS (`rustls`) installer download with `Range` resume, mandatory SHA-256 checksum verification, silent NSIS in-place upgrade (`/S /WT_WINGMAN_LAUNCH=1`) with graceful app handoff, portable-mode fallback to GitHub Releases, and automatic read-only `Program Files` fallback to `%LOCALAPPDATA%\WT-Wingman\data`.
- Added the **About (`关于`)** section under **General (`通用`)** in Settings featuring the WT-Wingman brand emblem, version badge, live update status pill, manual check button, automatic startup update-check switch, GitHub repository link, and a Material 3 Update Dialog with release notes, download progress, skip-version persistence, and localized error feedback.

### Performance

- Added zero-copy cross-volume NTFS directory junctions (Skins, exclusive structured Sights, content-free Missions) and unprivileged cross-volume file symlinks, staged single-extraction imports with multi-file batch commit and cached Localization Diff Review, surface-scoped incremental playset reconciliation (`SurfaceMask`) with dirty-CSV-only `lang/` compilation and in-memory `LocWorkspace` reuse, $O(N)$ byte-slice parallel CSV parsing and diff application, domain-dirty incremental `AppSnapshot` caching with lock-free UI snapshot application and process polling, and `uniform_list` virtualized Manage grids with optimistic switches.

### Changed

- Renamed the Windows desktop executable from `wingman-app.exe` to `wt-wingman.exe` (keeping the `wingman-app` Cargo package name intact) and updated the embedded Windows icon linker target.

### Core & Game Integration

- Added read-only binary `.blk` decoding (BBF3, Fat, and Slim formats), one-click `config.blk` backup restore from `config.blk.wt-wingman.bak`, direct War Thunder game launching, config/workspace `.zip` backup and import, sanitized diagnostics `.zip` export, and SHA-256 integrity verification.
- Hardened playset reconciliation and deployment safety: preserved `DeploymentLedger` state transactionally on mid-reconcile failures, detached stale ledger entries across `game_dir` switches to prevent cross-directory deletion of unmanaged files, added unmanaged-file collision guards for Sights and Sound `.bank` files, protected cross-surface `content/` ownership between Hangars and Missions, fixed Mission junction-to-file-level transition self-collisions with atomic collision aborts, tracked `hangarBlk` ownership in `DeploymentLedger` (never stripping pre-existing manual `hangarBlk` or pruning `<WT_ROOT>/UserMissions`), tightened `GamePaths::is_within_allowed_surface` to reject surface root directories, persisted per-UID `UserSights` overrides with deterministic discovery order, preserved per-bank sound exclusions across disable/re-enable toggles, enforced the running-game guard for mixed-kind variant replacements, and skipped unnecessary `config.blk` rewrites when `enable_mod` is absent and sound mods are disabled.
- Added 7 headless backend crates (`wingman-blk`, `wingman-sys`, `wingman-game`, `wingman-config`, `wingman-loc`, `wingman-mods`, and `wingman-core`) implementing compliant file-level War Thunder mod management with path-traversal protection and atomic config/ledger persistence.
- Added multi-source War Thunder installation discovery (Windows Registry, Steam `libraryfolders.vdf`, Gaijin Launcher, and manual paths), game version detection, live `aces.exe` process monitoring, per-UID `UserSights` discovery, and comment-preserving `config.blk` patching with backup.
- Added Playsets (`播放集`) with Vanilla Mode (`纯净模式`) and diff-based fast reconciliation for switching mod loadouts without re-deploying unchanged files.

### Skins, Sounds & Sights

- Added skin DDS missing-mipmap diagnostics, unreferenced orphan texture cleanup, syntax-validated raw `.blk` editing, vehicle clone/adapt, and `set_tex.param` / `from` vehicle fallback resolution.
- Added FMOD `.bank` header format-version compatibility checking against the game's `masterbank.bank`, atomic `.bank`/`.assets.bank` paired toggling with cross-mod pair mismatch warnings, `masterbank` high-risk override warnings, and locale/nation suffix tags.
- Added lossless gun-sight common parameter patching (`fontSizeMult`, `lineSizeMult`, `crosshairColor`, `crosshairLightColor`, central lines, mask) and raw `.blk` editing, extended `SightGeometry` (`ballistics`, `rangefinder*`, `radial`), Reticle Lightbox zoom and zeroing preview, multi-sight conflict detection, and multi-UID `UserSights` sync deployment (`extra_user_sights_dirs`).
- Added hangar and mission missing-asset and `imports` sub-`.blk` validation, `adopt_existing_hangars` for pre-existing custom hangars, lossless hangar `dof`/`env`/`weather` tweaking and raw `.blk` editing, plus mission `usr_*.csv` localized title reading and one-click player vehicle replacement.
- Upgraded resource sniffing and import confirmation for multi-category/nested bundles (`.zip`/`.rar`/`.7z` with single-level nested archives, content-fingerprinted `IdenticalContent` deduplication, per-variant duplicate matching, FMOD `.bank` header validation, binary `.blk` warnings, and category-grouped `ImportSheet`).
- Added a unified two-stage local surface scanner and `AdoptSheet` confirmation drawer covering all 6 official War Thunder customization surfaces (`UserSkins/`, `sound/mod/`, all per-UID & legacy `UserSights/`, `UserMissions/`, root custom hangar `.blk`s, and third-party Paradigm A `lang/localization.blk` overlays) with selective adoption, duplicate/template notices (including skipping official `UserSights/tank_sight_presets/` and defaulting unmodified stock `sight_1.blk` templates to unchecked), and optional post-adopt playset enabling.
- Added a unified external preview image system for all 5 asset categories (Skins, Sounds, Sights, Hangars, Missions) stored strictly outside `<WT_ROOT>` under `<data_root>/previews/<kind>/<mod_id>.webp` (max `1600px` long-edge WebP + `640px` HiDPI `.thumb.webp` list thumbnail), with archive/folder auto-extraction (`preview.*`/`cover.*`/`screenshot.*`), optional 2D preview generation from a skin's main DDS texture, and 1-second replacement via clipboard `Ctrl+V`, drag-and-drop, or file picker.
- Added duplicate/update detection during import allowing in-place replacement of an existing mod (preserving cover preview, favorite status, custom tags, source URL, and playset bindings) or importing as a new entry.
- Added Duplicate Playset support cloning enabled mod bindings, sound ordering, disabled `.bank` overrides, active hangar, and per-Playset localization workspace overrides.
- Added human-readable `UserSkins/` deploy folder naming, universal mod renaming, pure-Rust DDS texture header inspection, lossless `.tga`↔`.dds` skin `.blk` mismatch repair, FMOD major-version staleness tracking, `content/` asset overlap checks, local `lang/units.csv` vehicle name lookup, and multi-category adoption for existing `UserSights`, `sound/mod`, and `UserMissions`.
- Added lossless `matchExpClass` auto-patching for bare UserSight `.blk` files targeting `all_tanks` and post-import sight scope / `matchExpClass` management without mutating `global.blk`.
- Added 6-type content-based resource sniffing and archive ingestion (`.zip`, `.rar`, `.7z`, folders, and single files) for Skins, Sounds, Sights, Localization, Hangars, and User Missions / Test Drives, including multi-variant selection and diagnostics.
- Added deterministic sound `.bank` conflict detection and priority layering, plus first-class Hangar and User Mission / Test Drive deployment.

### Localization & Overlays

- Added `<color>` tag and placeholder (`{var}`/`%s`/`%d`) validation, `lang/` base staleness detection (`LocBaseFingerprint`), `locTableFull` diagnostics, standalone Paradigm A pack export, and cross-language column copy.
- Added direct CSV localization workspaces (`<data_root>/loc_workspaces/<playset_id>.json`, removing legacy `library/loc_*` subdirectories) with read-only base loading from `<WT_ROOT>/lang/*.csv`, zero-allocation async cross-file fuzzy search, per-entry favorite bookmarks (`收藏文本` / `Favorites`), origin source tracking (`Manual Edit` vs imported packs) with batch revert, instant auto-save, single-entry & global reset, and 3-way pack Diff Review & selective apply. All source and favorite metadata stays outside `<WT_ROOT>` and is stripped before compiling clean War Thunder CSVs mounted via Paradigm A `localization.blk`.
- Added localization overlay extraction and compilation for Modular BLK overlays (Paradigm A) and CSV/pack-JSON overlays with encoding detection, stable ordering, and clean restoration.

### UI & UX

- Fixed blurry resource card thumbnails across Skins, Sights, Hangars, Missions, and Audio by rendering Manage `4:5` poster grid cards directly from the shared `1600px` main preview (eliminating upscaling blur on HiDPI screens, tall vertical posters, and legacy low-res `.thumb.webp` files while sharing GPU texture cache with `SideSheet`s), switching compact `44×44px` Audio row thumbnails to full-bleed `ObjectFit::Cover`, upgrading `wingman-mods` thumbnail generation to single-pass `Lanczos3`/`CatmullRom` resampling directly from decoded sources, and evicting GPUI image cache entries immediately on cover replacement or removal.
- Removed the redundant `Same volume · Hardlink` / `Cross volume · Copy` status pill from the Library Directory row in Settings.
- Redesigned Manage grid cards (Skins, Sights, Hangars, Missions) into WT Live-style dynamic exact `4:5` portrait poster cards (measuring container width for 3-col `>= 780px` / 2-col below and computing exact `round(card_w × 5 / 4)` full-bleed `Role::Button` preview height matching `SideSheet` at every window width, with `40px` header + quick Favorite Star, calm "No preview" slot when unset, `28px` real info row, and `44px` top-bordered footer), removed redundant detail icon buttons everywhere (accessible `Role::Button` card preview & `64px` Audio row clicks open `SideSheet`), added quick Favorite Star toggles to Audio rows while preserving whole-card drag reordering, unified all docked `SideSheet`s (`432px` width with `Sheet`'s built-in `24px` horizontal padding → exact `384px` content column) around a strictly uniform `384×480px` (`4:5 = 0.800`) populated preview frame (portrait/square `w/h <= 1.15` full-bleed `Cover`, landscape `w/h > 1.15` centered `Contain`, compact `40px` add-cover strip when unset) plus full-window Lightbox viewing (`Esc`/backdrop close), and widened all modal `Dialog` popups (Playset create/rename/duplicate/delete, mod delete, batch delete, import error, localization reset) to `440px`.
- Added native batched-GPU GPUI Canvas gun-sight reticle preview (`384×260px` powered by `wingman-blk::SightGeometry`) with a compact left-aligned fit-content `Preview / Sight` (`预览图 / 炮镜`) connected segmented switcher in `SightDetailSheet` (smart-defaulting to `Preview` when a cover exists or `Sight` otherwise) and `ImportSheet`, featuring day/night background toggle, illuminated `crosshairLightColor` toggle, always-visible multi-`.blk` switcher across `Loading`/`Ready`/`Error` full-height optics frames, instant optimistic `SideSheet` open, and a full-window interactive Reticle Lightbox.
- Enhanced Manage browsing, `ImportSheet`, and all 5 resource `SideSheet`s with sort selector (`Recently imported` / `Name A-Z` / `Size high-to-low`), favorite (`★`) filter, conditional custom tag filter pills, multi-select batch actions (enable, disable, tag, delete) on Skins/Sights/Missions, Duplicate Playset in the Playset menu, prev/next item cycling (`←`/`→`), inline enable/disable toggle, optional source URL ("Open source page" footer action only when set), clickable vehicle filter pills in Skin `SideSheet`, flicker-free optimistic `SoundDomainTag`-grouped `.bank` switches with per-domain toggle-all in Sound `SideSheet`, and pre-import preview in `ImportSheet`.
- Added the custom WT-Wingman brand logo (`assets/logo.svg`, `assets/logo.png`, `assets/logo.ico`), embedded the multi-resolution Windows application icon resource into `wingman-app.exe` for Explorer, taskbar, and window chrome, and replaced the TitleBar shield placeholder with the full-color brand mark.
- Upgraded WT-Wingman to Material 3 2025 (`DynamicVariant::TonalSpot` + `SpecVersion::Spec2025` + `MotionScheme::Expressive`) with a glare-free deep-sage dark-mode running Hero Card and left status bar, unified `1120px` Home/Manage layout baseline, semantic-toned 3×2 Home Bento cards with active utilization bars and audio conflict dots, unified fixed `36px` toolbar controls and non-stretching pill search inputs across all Manage sub-pages, removed the skin cover system, sight canvas preview, and redundant `Modified only` toolbar chip in Localization, added hover-revealed secondary card actions, single-selection circular radio toggles on Hangar cards, WCAG 2.2 AA Move Up / Move Down buttons for Audio priority ordering, live count filter toggles, `Ctrl+1..3` route shortcuts, and a live same-volume hardlink vs. cross-volume copy badge in Settings.
- Fixed vertical scrolling and scrollbar visibility on Manage's non-Text tabs (`Skins`, `Audio`, `Sights`, `Hangars`, and `Missions`) by constraining the `manage-cards-scroll` viewport height with `.size_full()` and resetting scroll offset on category switches.
- Added docked detail `SideSheet` drawers for Skins (preview image, DDS specs, missing textures, `.tga`↔`.dds` repair, rename), Sounds (per-`.bank` switches, conflict attribution, major-version verification, effective `sound/mod/` map), Hangars, and Missions (`content/` overlap detection, rename), plus localized vehicle names via local `lang/units.csv`, live Manage search, contextual adopt actions, and Playset Rename / Clone controls.
- Upgraded UserSight import & management UX: structured `UserSights/<vehicle_id>/` packs display a read-only target summary instead of ignored scope inputs, bare `.blk` sights offer default-on automatic `matchExpClass` patching, and clicking a Sight card opens a docked detail `SideSheet` with a fuzzy vehicle search dropdown and clickable translated capsules to apply or remove targets.
- Added `wingman-editor` crate (adapted from `verve-editor`) providing Material 3 syntax-highlighted editing (`CSV`, `BLK`, and localization text with `{placeholder}`, `<color=...>`, `\t`, and `U+200B` highlighting), Find & Replace, and diagnostic markers.
- Redesigned `Manage → Text` (`自定义文本`) into a collapsible file-tree + virtualized 3-column CSV editor with direct inline auto-save, `Favorites` quick view & star bookmarking, read-only `Raw CSV` preview, unified `1120px` Manage top-bar & container alignment, and Import Pack Diff Review with off-thread cleanup and zero-clone indexed scrolling.
- Aligned the Home bottom status cards (`config.blk` and Library) to equal height so their bottom edges stay flush.
- Removed redundant `.bank` / `.blk` file counts, Sound domain tags, Hangar custom-assets tags, and Sight target-scope / vehicle badges from Manage resource cards and Import Sheet variant summaries.
- Wired `wingman-app` to `wingman-core` and removed all mock data, adding the sniffing Import Sheet, 6-category Manage workspace (`Skins`, `Sounds`, `Sights`, `Localization`, `Hangars`, `Missions`), and Playset management menu.
- Decoupled Manage's edited playset from Home's active playset (with read-only Vanilla Mode viewing), added whole-card floating drag-and-drop sound reordering with smooth slide animations, unified fixed-height mod cards, and moved notifications to a floating bottom-right snackbar.
- Added Appearance theme settings (`System` / `Light` / `Dark`), bottom-pinned Settings navigation, and a live running-state Home Hero card with a soft muted sage-green accent when War Thunder is running.
- Initialized the Rust / GPUI / `gpui-material` desktop UI prototype (`wingman-app`) with a collapsible 3-item sidebar (`Home`, `Manage`, `Settings`), a connected Material 3 pill `ButtonGroup` category switcher on `Manage` (`Skins`, `Sounds`, `Sights`, `Localization`), minimalist file-metadata Cards, dynamic sound `.bank` conflict detection & priority reordering, Vanilla Mode / loadout toggles, and live `zh-CN` / `en-US` language switching backed by mock data.
- Fixed collapsible sidebar icon alignment with the title bar toggle button across expanded and collapsed states, restored Material 3 Expressive button ripple/press morph animations on sidebar navigation items, and removed the hover tooltip overlay on the title bar sidebar toggle button.
- Fixed sound `.bank` conflict badges alternating order and flickering on re-render by computing pack conflicts in deterministic sorted order (`BTreeMap`).

**Full Changelog**: https://github.com/wangdiandao/WT-Wingman/commits/v0.1.0

<!--
Group user-visible entries under:
### Core & Game Integration
### Skins, Sounds & Sights
### Localization & Overlays
### UI & UX
### System & Packaging
### Breaking & Migration
-->
