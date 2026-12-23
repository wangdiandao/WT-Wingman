# System architecture

English | [中文](architecture.zh.md)

WT-Wingman is a native desktop War Thunder companion built with **Rust** and **GPUI (`gpui-material`)**. It targets **Windows** first while preserving clean cross-platform OS abstraction boundaries for future macOS and Linux support.

The architecture is designed for **strict modularity, compile-time dependency hygiene, non-destructive game file safety, and effortless incremental evolution**. Every UI page, archive extractor, deployment strategy, `.blk` handler, or localization overlay stage can evolve or be tested independently without leaking state across boundaries.

<a id="core-architectural-principles"></a>

## 1. Core architectural principles

1. **Strict User-Space File-Level Boundary (Zero Anti-Cheat Risk)**: WT-Wingman runs strictly as a standard user process and touches only War Thunder's **6 officially supported** file-level customization surfaces (`UserSkins/`, `sound/mod/`, modern per-account `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` alongside legacy `<WT_ROOT>/UserSights/`, `lang/` `localization.blk` & `*.csv`, custom hangars `<WT_ROOT>/<hangar>.blk` + optional `content/pkg_local/` custom map/assets, `<WT_ROOT>/UserMissions/` user missions & test drives `*.blk` / `usr_*.csv` / optional `content/`, and documented `config.blk` flags `sound.enable_mod`, `debug.testLocalization`, and root `hangarBlk`). It never requests elevated privileges, never opens game process memory, and never injects DLLs or hooks.
2. **Headless Core**: All `.blk` parsing, archive inspection, mod library indexing, audio `.bank` conflict resolution, localization CSV compilation, hangar/mission deployment, and game-directory reconciliation live in UI-free crates (`wingman-core` and lower). The GPUI layer is strictly a read-only projection and command dispatcher.
3. **Feature-Sliced UI**: No global god-view, god-state, or global modal enum. Each business domain (`overview`, `skins`, `sounds`, `sights`, `localization`, `hangars`, `missions`, `settings`) owns its own GPUI `Entity` or state slice, local search/filter/draft state, scroll handles, and scoped `SideSheet` / confirmation views.
4. **Compile-Time Unidirectional Workspace DAG**: Cargo Workspace boundaries enforce one-way dependencies, preventing circular coupling and UI leakage into domain logic.
5. **Single-Writer CQRS + Sliced Snapshot Projection**: Every mutation flows serially through `AppCoordinator` via typed `AppCommand`s; read paths access lock-free `ArcSwap<AppSnapshot>` domain slices tagged with per-domain monotonic `Revision` counters so edits in one feature only repaint subscribed views.
6. **Managed External Library + Transactional Playset Deployment**: Original user mods live in an independent managed backup/library directory outside `<WT_ROOT>` (defaulting under the application install directory and customizable in Settings). Deploying into War Thunder uses a deployment ledger, atomic temp-file writes, pre-edit backups, and rollback on failure so enabling, disabling, or switching **Playsets** / **Vanilla Mode** never destroys user assets.

<a id="system-topology-and-execution-domains"></a>

## 2. System topology and execution domains

The application runs inside a single standard-user desktop process split into **two execution domains** connected by a zero-serialization in-process bridge, interacting with two strictly scoped filesystem roots:

```mermaid
flowchart TD
    subgraph UserProc["wt-wingman Process (Standard User Privileges Only)"]
        subgraph UILoop["Execution Domain 1: GPUI Main Thread (Native Rendering / Events)"]
            Shell["AppShell (Top Nav / CommandPalette / SideSheetHost / DropOverlay / Toast)"]
            subgraph FeatureModules["Vertical Feature Slices (Zero Cross-Imports)"]
                ModOverview["feature::overview"]
                ModSkins["feature::skins"]
                ModSounds["feature::sounds (Audio)"]
                ModSights["feature::sights"]
                ModLoc["feature::localization"]
                ModHangars["feature::hangars"]
                ModMissions["feature::missions"]
                ModSettings["feature::settings"]
            end
            UIKit["wingman-ui-kit (M3 Theme / Virtual Lists / 2D Texture & Reticle Canvas)"]
            Store["UiStore (Per-Domain Revision Slice Projection)"]

            Shell --> FeatureModules
            FeatureModules --> UIKit
            FeatureModules --> Store
        end

        subgraph Bridge["In-Process Zero-Serialization Bridge"]
            CmdBus["CommandBus (mpsc::Sender<AppCommand>)"]
            SnapStore["SnapshotStore (ArcSwap<AppSnapshot> + DomainDirtyEvent)"]
        end

        subgraph TokioCore["Execution Domain 2: Tokio Background Runtime"]
            Coord["AppCoordinator (Single-Writer State Machine & Orchestration)"]
            Game["GameDiscovery & ProcessGuard (wingman-game)"]
            Mods["ModLibrary, Sniffer & Deployer (wingman-mods)"]
            Loc["LocalizationEngine (wingman-loc)"]
            Blk["BlkPatcher (wingman-blk)"]
            Cfg["ConfigManager & SQLite Library Index (wingman-config)"]
            Sys["SystemAdapter (wingman-sys)"]

            Coord --> Game
            Coord --> Mods
            Coord --> Loc
            Coord --> Cfg
            Coord --> Sys
            Game --> Blk
            Mods --> Blk
        end

        FeatureModules -- "dispatch(AppCommand)" --> CmdBus
        CmdBus --> Coord
        Coord -- "publish domain slice" --> SnapStore
        SnapStore --> Store
    end

    subgraph LibRoot["Managed Library / Backup Dir (Defaults Under App Install Dir, Outside Game Folder)"]
        LibFiles["library/{skins,sounds,sights,hangars,missions}/ | previews/{skins,sounds,sights,hangars,missions}/ | loc_workspaces/ | backups/"]
        MetaDb["settings.toml | local.toml | library & ledger"]
    end

    subgraph GameRoot["War Thunder Customization Surfaces (6 Whitelisted Official Paths Only)"]
        ConfigBlk["<WT_ROOT>/config.blk (+ config.blk.wt-wingman.bak)"]
        UserSkins["<WT_ROOT>/UserSkins/"]
        SoundMod["<WT_ROOT>/sound/mod/"]
        UserSights["UserSights (Saves/<UID>/production/UserSights + legacy <WT_ROOT>/UserSights)"]
        LangDir["<WT_ROOT>/lang/ (localization.blk mount + *.csv)"]
        Hangars["<WT_ROOT>/<hangar>.blk (+ optional content/pkg_local/)"]
        UserMissions["<WT_ROOT>/UserMissions/ (*.blk + usr_*.csv + optional content/)"]
    end

    Cfg <--> MetaDb
    Mods <--> LibFiles
    Loc <--> LibFiles
    Game -- "non-destructive patch (enable_mod / testLocalization / hangarBlk)" --> ConfigBlk
    Mods -- "hardlink / junction / copy" --> UserSkins
    Mods -- "priority-resolved .bank deploy" --> SoundMod
    Mods -- "per-UID / target .blk deploy" --> UserSights
    Loc -- "localization.blk mount / atomic CSV write" --> LangDir
    Mods -- "single-active hangar deploy + ledger" --> Hangars
    Mods -- "multi-enable mission & test drive deploy + ledger" --> UserMissions
```

<a id="workspace-module-layout-and-dependency-dag"></a>

## 3. Workspace module layout and dependency DAG

Multi-crate workspace structure enforced at compile time (and verified by an automated workspace DAG integration test once implementation starts):

```mermaid
flowchart BT
    blk["wingman-blk"]
    cfg["wingman-config"]
    sys["wingman-sys"]
    game["wingman-game"]
    mods["wingman-mods"]
    loc["wingman-loc"]
    core["wingman-core"]
    uikit["wingman-ui-kit"]
    app["wingman-app"]

    game --> blk
    game --> sys
    mods --> blk
    mods --> cfg
    mods --> sys
    loc --> cfg
    core --> blk
    core --> cfg
    core --> game
    core --> mods
    core --> loc
    core --> sys
    app --> core
    app --> uikit
```

### Crate responsibilities and hard boundaries

| Crate | Kind | Core responsibilities | Boundary rules |
| :--- | :--- | :--- | :--- |
| `wingman-blk` | lib | Lossless/span-preserving War Thunder `.blk` tokenizer & AST, UTF-8/BOM/GB18030 decoding & read-only binary `.blk` decoding (BBF3/Fat/Slim), targeted patchers (`config.blk` incl. `sound.enable_mod` / `debug.testLocalization` / root `hangarBlk` set & remove, `localization.blk`, sight `SightParamPatch`, hangar `HangarParamPatch` for `dof`/`env`/`weather`, and mission player vehicle replacement), semantic `.blk` classifier (skin with `set_tex.param`/`from` vehicle fallback, sight, localization config, hangar, mission with `imports`/`player_unit_class`), skin texture manifest parser, and extended gun sight geometry parser (`SightGeometry`: `drawLines`, `drawCircles`, `drawTexts`, `drawQuads`, `crosshair_hor_ranges`, `crosshairLightColor`, `ballistics`, `rangefinder*`, and `radial`) | Pure Rust, zero OS/network/UI dependencies; preserves untouched formatting and comments |
| `wingman-config` | lib | Dual-domain settings (`SyncableConfig` / `LocalMachineConfig` incl. `extra_user_sights_dirs` for multi-UID sync), **Playset** model (built-in virtual `Vanilla` state + user-created Playsets create/duplicate/delete across all 6 managed types: multi-enable skins/audio/sights/text/missions and **single-active mutually exclusive hangar**), real-metadata-only mod library index with optional external preview/user-annotation fields (`preview_image`, `preview_dimensions`, `favorite`, `tags`, `source_url`), `<data_root>/previews/` path scoping, deployment ledger, and atomic persistence with `.bak` recovery | Zero UI or game-process dependencies; defaults backup/library and preview storage under the application install directory (overridable via Settings, `--data-dir`, or env var), never writing into `<WT_ROOT>` |
| `wingman-sys` | lib | OS native abstractions (Windows first, macOS/Linux traits preserved): NTFS hardlink & directory junction helpers, same-volume detection, running process probe (`aces.exe` / `aces-min-cpu.exe` / `aces-be.exe`), reveal in Explorer / open external editor, writable install-dir resolution, single-instance lock | Hides platform details behind clean traits; provides mockable hooks for headless tests |
| `wingman-game` | lib | Multi-source War Thunder install discovery (Steam `libraryfolders.vdf` + App `236390`, Gaijin standalone registry & `%LOCALAPPDATA%\WarThunder`, Epic Games manifests, common drive paths, manual selection), version reading (`content/pkg_main.ver` / `warthunder.yup` / PE version), game `masterbank.bank` FMOD version inspection, modern multi-UID & legacy `UserSights` discovery, `UserMissions/` & ledger-tracked root hangar / `content/pkg_local/` boundaries, game launcher, and safe `config.blk` flag toggling (`enable_mod`, `testLocalization`, `hangarBlk`) with pre-edit backup, one-click restore & read-only detection | Strict path scoping: never reads or writes files outside validated official customization surfaces |
| `wingman-mods` | lib | Domain models, content-based 6-type resource sniffer (`wingman-mods::sniff`) & multi-format safe ingestion (`.zip` / `.rar` / `.7z` / raw folders / standalone `.blk`·`.csv`·`.bank` + single-level nested archive inspection), executable filtering/rejection (`.exe`/`.dll`), semantic disambiguation & multi-variant selection, **duplicate/update detection with metadata-preserving in-place replacement**, **unified two-stage local game surface scanner & adoption (`wingman-mods::adopt`: `scan_local_game_surfaces` + `commit_adopt_candidates` across all 6 official surfaces)**, **headless external preview pipeline** (`<data_root>/previews/<kind>/<mod_id>.webp` + lightweight `.thumb.webp`, archive auto-extraction, and optional skin main DDS 2D fallback), skin `DdsTextureInfo` (incl. missing-mipmap diagnostic) & orphan texture cleanup, FMOD `.bank` header format-version compatibility, `.bank`/`.assets.bank` paired toggle & cross-mod mismatch detection, `masterbank` high-risk & locale/nation suffix tags, `SoundDomainTag` grouping & conflict priority layering, `SightGeometry` loading & multi-sight conflict detection, multi-UID `UserSights` sync deployment, `adopt_existing_hangars` / single-active hangar deployment & missing-asset/`imports` validation, mission `usr_*.csv` title reading & player vehicle replacement, validated raw `.blk` read/write, transactional Playset reconciliation & Vanilla rollback | Pure domain & filesystem operations against injected roots; 100% testable on temporary mock game directories |
| `wingman-loc` | lib | Streaming semicolon-delimited CSV parser/writer (UTF-8 / BOM / GB18030, `\r\n`/`\n`/`\r`, verbatim preservation of `\t` and `U+200B`), per-Playset source-tracked localization workspaces (`LocWorkspace`), cross-file fuzzy search, `<color>` & placeholder (`{var}`/`%s`/`%d`) validation, `LocBaseFingerprint` staleness detection, `locTableFull` diagnostics, cross-language column copy & standalone Paradigm A pack export, **3-way diffing (official base / current workspace / incoming pack) & conflict resolution**, **Paradigm A native `localization.blk` modular overlay mounting** (without overwriting official CSVs or writing private metadata to game files), multi-variant CSV domain inference, `pack.json` bundle parsing, and isolation of mission-only `usr_*.csv` from global `lang/` | Never mutates official CSVs or writes private fields into `<WT_ROOT>/lang/`; deterministic pipeline with structured diagnostics |
| `wingman-core` | lib | Single-writer `AppCoordinator` / `WingmanCore`, typed `AppCommand` dispatch, real-data-only domain-sliced `AppSnapshot` publishing (covering all 6 managed resource types plus external preview paths/dimensions), Playset create/duplicate (incl. localization workspace cloning)/delete/switching, preview save/DDS fallback/clear, favorite/tags/source URL mutations, skin orphan cleanup & validated raw `.blk` editing, per-domain audio batch & paired `.bank` toggles, lossless sight param patching & conflict computation, hangar adoption & `dof`/`env`/`weather` patching, mission player vehicle replacement, localization validation/Paradigm A export/cross-language copy, multi-select batch enable/disable/tag/delete, `SightGeometry` loading, background sniffing/import/duplicate-replace/reconcile tasks, game launch, `config.blk` backup restore, config/workspace `.zip` backup & import, sanitized diagnostics `.zip`, and SHA-256 verification | **Strictly zero GPUI / `gpui-material` dependencies**; 100% headless integration testable |
| `wingman-ui-kit` | lib | Thin Material 3 Expressive wrapper over `gpui-material`: dynamic theme builder, segmented list & hero toggle composites, virtualized list/grid helpers, native 2D preview and reticle Canvas rendering helpers | Isolates upstream `gpui-material` evolution; **holds zero domain state** |
| `wingman-app` | bin | Desktop composition root & vertical feature-sliced UI (`shell` + `components/` (adaptive `PreviewPane` & Lightbox, native GPUI `SightCanvas`, `ImportSheet`, and 5-category detail `SideSheet`s) + `features/{overview,skins,sounds,sights,localization,hangars,missions,settings}/`), Tokio ↔ GPUI bridge, drag-and-drop import flow | Feature slices **never import each other's internals**; communicate strictly via `AppCommand` / `UiStore` / `ShellHandle` |

<a id="feature-sliced-ui-architecture"></a>

## 4. Feature-sliced UI architecture (`wingman-app`)

Planned directory structure for `crates/wingman-app/src/`:

```text
crates/wingman-app/src/
├── main.rs                  # Windows GUI subsystem entry, delegates to bootstrap
├── bootstrap.rs             # Panic hook crash logs, single-instance lock, Tokio + GPUI bridge
├── crash.rs                 # Writes logs/crash-*.log and surfaces one-time recovery notice
├── bridge/
│   ├── store.rs             # UiStore: domain-sliced Arc<*Slice> with per-domain Revision
│   └── commands.rs          # Async CommandDispatcher + priority-aware Snackbar/error routing
├── shell/
│   ├── window.rs            # Root window (Top Expressive Nav Pill + Outlet + geometry persistence)
│   ├── nav.rs               # Declarative RouteDescriptor registry & icon cache
│   ├── sheet_host.rs        # SideSheetHost, ConfirmDialogHost, ModalDialogHost
│   ├── drop_overlay.rs      # Global drag-and-drop overlay & smart ImportReviewSheet (pre-import preview & duplicate replace)
│   ├── crash_notice.rs      # One-time crash notice banner
│   └── update_dialog.rs     # In-app release update dialog (CHANGELOG + SHA-256 verified install)
├── components/              # Shared presentational/interactive UI components (zero cross-feature coupling)
│   ├── preview_pane.rs      # Uniform 4:5 (384×480px) SideSheet preview (portrait/square Cover, landscape Contain + Lightbox + Ctrl+V/drop)
│   ├── sight_canvas.rs      # Batched-GPU native GPUI Canvas reticle preview via wingman-blk::SightGeometry (uniform Loading/Ready/Error optics frame + interactive Reticle Lightbox)
│   ├── import_sheet.rs      # Import Confirmation SideSheet (bundled preview / sight Canvas, variants & duplicate replace)
│   ├── adopt_sheet.rs       # Local Game Surface Adoption SideSheet (two-stage scan across all 6 surfaces, per-item selection & duplicate/template notices)
│   ├── playset_menu.rs      # Fixed 196px Playset menu (New / Duplicate / Delete)
│   └── *_detail_sheet.rs    # 5-category 432px docked SideSheets (built-in 24px horizontal padding → exact 384×480px 4:5, prev/next cycling, inline toggle, favorite, tags, optional source URL)
└── features/                # Fully autonomous slices, zero cross-imports
    ├── overview/            # Home status, Playset dropdown (incl. Vanilla), config.blk summary, 6 category cards
    ├── skins/               # Responsive 3/2-col dynamic exact 4:5 portrait cards (measured `round(card_w×5/4)` full-bleed Role::Button preview + quick Favorite), sort/favorite/tag filters, multi-select batch actions, SkinDetailSheet (clickable vehicle filter)
    ├── sounds/              # Audio priority list (64px rows + progressive thumbnails + quick Favorite + Role::Button row click/drag), SoundDetailSheet (optimistic flicker-free switches + SoundDomainTag grouping) & EffectiveMapSheet
    ├── sights/              # Responsive 3/2-col dynamic exact 4:5 portrait cards, multi-select batch actions, optimistic instant SightDetailSheet (`Preview / Sight` segmented switcher + Reticle Lightbox + bounded vehicle capsules)
    ├── localization/        # Collapsible file sidebar (incl. Favorites) + virtualized direct CSV editor, async cross-file fuzzy search, source revert, full-width Diff review & apply
    ├── hangars/             # Single-active custom hangars 4:5 portrait cards, entry .blk & custom content/ metadata
    ├── missions/            # Multi-enable user missions & test drives 4:5 portrait cards, multi-select batch actions, .blk / usr_*.csv / content/ metadata
    └── settings/            # Game Directory discovery/picker, Backup/Library Dir, Deployment Strategy, Language
```

### UI decoupling invariants

1. **Sliced Snapshot Projection**: `AppSnapshot` splits into independent `Arc` slices with monotonic `Revision` numbers; every field is derived strictly from real game/archive files or explicit optional user annotations with zero fabricated metadata. All 5 asset domain slices project optional external preview paths (`1600px` main preview shared across `4:5` poster grid cards, `SideSheet`s, and Lightbox + `640px` `.thumb.webp` for compact `44×44px` Audio rows), persisted `[width, height]` dimensions (so UI decides `w/h <= 1.15` Cover vs. `w/h > 1.15` Contain inside the uniform `4:5` frame with zero render-time decoding), and optional `favorite`, `tags`, and `source_url`:
   - `overview: Arc<OverviewSlice>` (active game install, client source, version, running state, `config.blk` flags incl. `hangarBlk`, active Playset / Vanilla state, 6-category counts & disk summary)
   - `skins: Arc<SkinsSlice>` (indexed skins, vehicle IDs, missing-texture warnings, preview/annotation metadata, counts)
   - `sounds: Arc<SoundsSlice>` (active playset priority-ordered audio packs — voice packs, VWS, weapon/engine/kill SFX, music — cached `game_fmod_version`, per-pack `fmod_format_version` / `fmod_incompatible` / `locales` / `has_masterbank`, `.bank` `SoundDomainTag` domain classifications, conflict graph, cross-mod `pair_mismatches`, effective deployed map, preview/annotation metadata)
   - `sights: Arc<SightsSlice>` (indexed sights, target scopes, `sight_conflicts`, detected multi-UID / legacy `UserSights` paths, preview/annotation metadata; `SightGeometry` loaded asynchronously via `WingmanCore` with monotonic `sight_geometry_req_gen` discarding stale responses)
   - `localization: Arc<LocalizationSlice>` (`lang/` & `localization.blk` health, `base_stale` fingerprint status & `locTableFull` diagnostics, official CSV files & override counts, origin source batch summaries, and active Playset modified entry totals)
   - `hangars: Arc<HangarsSlice>` (indexed hangars, entry `<hangar>.blk`, optional bundled mission `.blk`, custom `content/pkg_local/` indicator, missing-asset/`imports` validation, single-active state per Playset, preview/annotation metadata)
   - `missions: Arc<MissionsSlice>` (indexed user missions & test drives, mission `.blk` list, `usr_*.csv` localized title & custom `content/` indicators, `player_unit_class` & missing-asset/`imports` validation, multi-enable state per Playset, preview/annotation metadata)
   - `settings: Arc<SettingsSlice>` (discovered/selected game dirs, multi-UID `extra_user_sights_dirs`, backup/library dir, deployment strategy, language, recovery `StoreNotice`s)
2. **Private Local State**: Text fields, search queries, sort mode, favorite/tag filter state, multi-select IDs, image/reticle Lightbox state, optimistic audio `.bank` toggle state (`pending_bank_disabled` preventing bounce/flicker), sight Canvas view state (day/night, illumination, multi-`.blk`, monotonic request generation, target capsule expansion), scroll handles, and unsaved draft forms belong exclusively to each feature/component's local state.
3. **Host-Managed Overlays**: `AppShell` exposes `ShellHandle::open_sheet(...)` and `ShellHandle::confirm(...)` so features submit self-contained views without maintaining a global `ActiveModal` enum.

<a id="core-backend-subsystems"></a>

## 5. Core backend subsystems

### 5.1 Multi-source game discovery, dual-path `UserSights`, and `config.blk` safety (`wingman-blk` & `wingman-game`)

- **Multi-Source Installation Discovery**: `wingman-game` aggregates and canonicalizes installations across multiple sources, validating real War Thunder root markers (`config.blk`, `aces.exe` / `win64/aces.exe`, etc.) and reading client versions (`content/pkg_main.ver` → `warthunder.yup` → PE `FileVersion`):
  1. **Steam**: `HKCU` / `HKLM` registry, Steam Uninstall (`Steam App 236390`), `steamapps/libraryfolders.vdf`, and `appmanifest_236390.acf`;
  2. **Gaijin Standalone**: Windows Uninstall & `Software\Gaijin\WarThunder` registry keys plus `%LOCALAPPDATA%\WarThunder`;
  3. **Epic Games**: `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` manifests;
  4. **Common Drive Paths** across fixed volumes and **Manual Selection** (supporting multiple registered clients with one active target).
- **Modern Multi-UID Sync & Legacy `UserSights` Paths + Mission/Hangar Path Boundaries**: Modern War Thunder stores custom sights per account UID under `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` (respecting redirected Windows Documents folders). `wingman-game` discovers these per-UID directories alongside the legacy `<WT_ROOT>/UserSights/` path and supports syncing deployments across the primary directory plus configured `extra_user_sights_dirs`; it also provides direct game launching, exposes `<WT_ROOT>/UserMissions/` for user missions & test drives, and permits deploying strictly ledger-tracked root hangar files `<WT_ROOT>/<hangar>.blk` (plus optional sibling mission `.blk` and `content/pkg_local/` custom assets).
- **Non-Destructive `.blk` Patching, Read-Only Binary Decoding & Safe Writes**: `wingman-blk` uses a span-preserving parser with UTF-8 / BOM / GB18030 decoding and **read-only binary `.blk` decoding (BBF3 / Fat / Slim)** so modifying `sound { enable_mod:b=yes }`, `debug { testLocalization:b=yes }`, root `hangarBlk:t="<hangar>.blk"` (set/updated on hangar activation and cleanly removed on disable or Vanilla rollback), `localization.blk`, or sight/hangar/mission parameters preserves every comment, graphics setting, and unrelated block intact. Before any write to `config.blk`, `wingman-game` verifies War Thunder processes (`aces.exe`, `aces-min-cpu.exe`, `aces-be.exe`) are not running, checks read-only attributes (reporting an explicit error rather than silently clearing flags), writes `config.blk.wt-wingman.bak` (with one-click backup restore), and persists via `tempfile -> sync_all -> atomic rename`.

### 5.2 Content-based resource sniffing, archive ingestion, and Playset deployment (`wingman-mods`)

- **Multi-Format Archive & Payload Ingestion**: Uses magic-bytes detection (never blindly trusting extensions) to ingest:
  - `.zip`: Filename decoding fallback chain `UTF-8 bit 11 → Info-ZIP Unicode Extra Field (0x7075) → strict UTF-8 → GB18030` for reliable CJK archive support;
  - `.rar`: Supports both **RAR4 Solid** and **RAR5** archives via `unrar`;
  - `.7z`: Native extraction via `sevenz-rust2`;
  - **Raw folders** and **standalone `.blk` / `.csv` / `.bank` files**;
  - **Single-Level Nested & Directory Archive Inspection (max depth 1)**: When an outer archive or raw directory contains no direct mod payload but wraps one or more inner `.zip`/`.rar`/`.7z` archives (plus optional README/preview images), `wingman-mods` unwraps one level deep within the shared security budget while preserving outer preview images as fallback covers, and distinguishes password-protected (`PasswordProtected`) and incomplete multi-volume (`MultiVolumeIncomplete`) archives.
- **Security Guards & Executable Filtering**: Enforces canonical path checks (blocking Zip-Slip `..`, absolute/drive paths, Windows reserved names, and symlinks), entry count limits, and total uncompressed byte budgets. Strictly filters/rejects executables (`.exe` / `.dll` and scripts/installers): bundled installers mixed into a valid mod are stripped with a warning, while executable-only archives are rejected outright.
- **Semantic `.blk` / `.csv` Disambiguation, Mixed-Kind Bundles & Multi-Variant Selection (`wingman-mods::sniff`)**:
  - Combines `wingman-blk` and `wingman-loc` semantic classifiers (using directory-bucketed `.blk` sampling so large packs never drop categories) to classify all **6 first-class official managed resource types**, and supports **mixed-category bundles** by emitting selectable `ImportVariant` entries across every detected category instead of dropping lower-priority payloads:
    1. **Audio (`sound/mod/*.bank`)**: FMOD `.bank` packs covering voice packs, voice warnings (`Vws` / RWR), weapon/engine/kill SFX, and music, validating FMOD headers and skipping generic `sound`/`mod` segments when naming variants;
    2. **Skins (`UserSkins/`)**: `.blk` with `replace_tex`/`set_tex` + `.dds`/`.tga` (flagging missing textures, missing `.blk`, and `.tga`↔`.dds` extension mismatches);
    3. **Sights (`UserSights/`)**: gun sight `.blk` files containing `crosshair*`/`drawLines`/`drawQuads`/`matchExpClass`, preserving vehicle scopes for both `UserSights/<vehicle>/` and bare `<vehicle_id>/*.blk` trees and falling back to the first parseable `.blk` for reticle preview;
    4. **Text / Localization (`lang/`)**: `localization.blk` (including multiple Paradigm A variants), validated `*.csv`, and `pack.json` localization overlays;
    5. **Hangars (`<WT_ROOT>/<hangar>.blk` + optional `content/pkg_local/`)**: `BlkKind::Hangar` entry `.blk` (supporting multiple hangar variants in one bundle, plus optional sibling hangar mission `.blk` and `content/pkg_local/` custom map/assets);
    6. **User Missions & Test Drives (`UserMissions/`)**: `BlkKind::Mission` `*.blk` (including multi-BLK test drives such as TankPolygon) + optional `usr_*.csv` mission localization + optional `content/` assets;
  - Pure `.exe`/`.dll` tools and standalone installers remain **rejected**; bundled installers mixed into valid mods are stripped with a warning, and incomplete skins missing `.blk`, unreadable binary `.blk` files, or invalid `.bank` files are flagged cleanly rather than misclassified;
  - Detects **multi-variant payloads** (e.g., multi-version `.bank` subdirectories, multi-vehicle skin packs, multi-variant localization CSVs, multi-variant hangars) and emits selectable `ImportVariant` choices instead of silently overwriting files.
- **Pre-Import Preview & Per-Variant Fingerprint Duplicate/Update Replacement**: Sniffing extracts bundled preview images (`preview.*`/`cover.*`/`screenshot.*` etc.) or sight `SightGeometry` for pre-import inspection inside `ImportSheet`, computes lightweight content fingerprints per `ImportVariant`, and matches incoming variants against existing library entries (distinguishing `IdenticalContent` from same-name/overlap updates) so users can choose **"Replace existing mod"** (atomically updating managed payload files and re-reconciling when active while preserving `id`, cover preview, favorite, custom tags, source URL, and all playset bindings) vs. **"Import as new"**.
- **Unified Two-Stage Local Game Surface Scanner & Non-Destructive Adoption (`wingman-mods::adopt`)**: Replaces blind immediate disk copying with a **read-only scan → `AdoptSheet` confirmation → selective commit** workflow:
  - **Stage 1 (`scan_local_game_surfaces`, strictly read-only, zero mutation of `<WT_ROOT>` or `UserSights/`)**: Scans all **6 official surfaces** into a structured `LocalScanReport` (`AdoptCandidate` + `AdoptSkippedItem`): (1) **Skins (`UserSkins/`)**: skips ledger-managed folders only when `ledger.game_dir` matches the scanned root, supports 1-level wrapper skin folders, flags stock/empty `template_*` folders and library duplicates (`selected_by_default = false`); (2) **Audio (`sound/mod/`)**: validates FMOD headers (warning on invalid or nested `.bank`s), groups unmanaged `.bank`s by primary `SoundDomainTag` with non-colliding display names, and deduplicates via fingerprint and bank overlap; (3) **Sights (`UserSights/`)**: scans all discovered per-UID `Saves/<UID>/production/UserSights` and legacy `<WT_ROOT>/UserSights` directories, scoping ledger-managed exclusions strictly to matching `ledger.user_sights_dir` (preventing cross-UID ledger collisions), skipping official built-in sight preset directories (such as `tank_sight_presets/`) as `OfficialGameFile`, flagging unmodified stock game-generated `sight_1.blk` grid templates with `TemplateSightFile` (`selected_by_default = false`), detecting root/1-level/nested `.blk`s, and aggregating multi-vehicle roots (`>= 3` target folders) into a single structured `AdoptCandidate`; (4) **Missions (`UserMissions/`)**: skips ledger-managed entries, auto-binds companion `usr_*.csv` for loose `.blk`s, supports multi-`.blk` folders, and validates `BlkKind::Mission`; (5) **Hangars (`<WT_ROOT>/*.blk` + `config.blk` `hangarBlk`)**: inspects active `hangarBlk`, scans non-official root `BlkKind::Hangar` `.blk`s, and binds sibling `hangarMission` `.blk`; (6) **Localization (`<WT_ROOT>/lang/localization.blk`)**: surfaces third-party Paradigm A overlay CSV entries outside official tables and `wt_wingman/` with source metadata for Diff Review / import.
  - **Stage 2 (`commit_adopt_candidates`)**: Copies only user-selected candidates into `library/` (returning localization source metadata for Diff Review) via `WingmanCore::scan_local_surfaces` and `WingmanCore::commit_adopt_candidates`, persisting only when non-empty and optionally enabling in a target Playset with scoped reconciliation.
- **External Preview Image Pipeline (Zero Game Pollution)**: Preview images across all 5 asset categories (Skins, Audio, Sights, Hangars, Missions) are decoded headlessly in `wingman-mods`, resized in a single high-quality pass directly from the decoded source (`Lanczos3` for `<= 4096px`, `CatmullRom` for `> 4096px`, avoiding double-resampling softness), and written atomically as lossless WebP to `<data_root>/previews/<kind>/<mod_id>.webp` (max `1600px` long edge, shared by dynamic `4:5` poster grid cards, `384×480px` SideSheets, and Lightbox via a single GPUI texture cache entry to eliminate upscaling blur on HiDPI displays, tall portraits, and legacy thumbs) alongside a compact list thumbnail (`.thumb.webp`, max `640px`, rendered with `ObjectFit::Cover` on `44×44px` Audio rows), persisting `[width, height]` so UI selects full-bleed `Cover` (`w/h <= 1.15`) or centered `Contain` (`w/h > 1.15`) inside the unified `4:5` frame without render-time decoding. Supports archive auto-extraction, optional 2D preview fallback from a skin's main DDS texture, and instant replacement via clipboard `Ctrl+V`, image drag-and-drop, or file picker (evicting stale GPUI image cache entries immediately on update or clear). Preview assets are cleaned up when deleting mods and are strictly never written into `<WT_ROOT>`.
- **Playset Transactional Deployment, Ledger, and 6-Type Rules**:
  - Imported mods live outside `<WT_ROOT>` in the managed library; built-in virtual **`Vanilla Mode`** (`active_playset_id = None`) and user-created named **Playsets** (supporting Create, **Duplicate Playset** cloning all enabled mod bindings, sound ordering, disabled `.bank` overrides, active hangar, and localization workspace, and Delete) drive transactional reconciliation (`reconcile_playset`);
  - Switching Playsets or entering Vanilla removes *only* paths recorded in the deployment ledger (unmounting WT-Wingman `localization.blk` entries and removing root `hangarBlk` from `config.blk`), guaranteeing unrelated game or user files are never touched;
  - Deployment always creates real physical directories inside `<WT_ROOT>` (never NTFS directory junctions or file symlinks with `FILE_ATTRIBUTE_REPARSE_POINT`, ensuring War Thunder's Dagor Engine discovers every mod); on the same NTFS volume it defaults to file-level hardlinks for zero-duplication instant activation, falling back to fast copy across volumes or under `AlwaysCopy` (with Settings gating the Hardlink option to same-volume libraries);
  - **Skins (`UserSkins/`)**: Alongside missing-texture checks and `.tga`↔`.dds` repair, supports `set_tex.param` & `from` vehicle fallback resolution, DDS missing-mipmap diagnostics, unreferenced orphan texture cleanup, and syntax-validated raw `.blk` editing;
  - **Audio (`sound/mod/`)**: Inspects `.bank` FMOD header format versions against the game's `masterbank.bank` for compatibility; enabled audio packs in the active Playset form an ordered priority queue where the highest-priority pack owns conflicting `.bank` filenames in `sound/mod/`, surfacing deterministic `BankConflict` records and cross-mod `.bank`/`.assets.bank` pair mismatch warnings; marks `masterbank` high-risk overrides and locale/nation suffix tags, maps each `.bank` to its real `SoundDomainTag`, atomically toggles paired `.bank`/`.assets.bank` entries within the same mod, and supports per-domain toggle-all switches in a single atomic reconciliation;
  - **Sights (`UserSights/`)**: Supports lossless common parameter patching (`fontSizeMult`, `lineSizeMult`, `crosshairColor`, `crosshairLightColor`, central lines, mask), raw `.blk` editing, multi-sight conflict detection, and multi-UID `UserSights` sync deployment; loads extended `wingman-blk::SightGeometry` (`ballistics`, `rangefinder*`, `radial`, guarded by monotonic request generation) asynchronously on demand to drive the batched-GPU `384×260px` native GPUI Canvas reticle preview and interactive Reticle Lightbox with zoom and zeroing preview;
  - **Hangars (single-active, mutually exclusive)**: Supports `adopt_existing_hangars` for pre-existing custom hangars in `<WT_ROOT>`, missing-asset & `imports` validation, lossless `dof`/`env`/`weather` tweaking, and raw `.blk` editing; each Playset activates at most **1 Hangar** (matching War Thunder's single `hangarBlk` entry). Activating deploys ledger-tracked `<hangar>.blk`, optional sibling hangar mission `.blk`, and `content/pkg_local/` custom assets into `<WT_ROOT>/` and sets `config.blk` root `hangarBlk:t="<hangar>.blk"`; disabling or entering Vanilla removes all ledger-tracked hangar files and cleanly removes `hangarBlk` from `config.blk`;
  - **User Missions & Test Drives (multi-enable)**: Reads localized mission titles from `usr_*.csv`, validates missing assets and `imports` sub-`.blk` files, and supports one-click lossless player vehicle replacement plus raw `.blk` editing; multiple missions/test drives can be enabled per Playset, deploying `*.blk` + `usr_*.csv` into `<WT_ROOT>/UserMissions/` (plus any bundled `content/` assets into `<WT_ROOT>/content/`) with every path tracked in the deployment ledger so disabling or Vanilla rollback never touches player private missions.

### 5.3 Direct CSV workspace & non-destructive Paradigm A localization engine (`wingman-loc`)

Mutating `<WT_ROOT>/lang/*.csv` directly causes newly added vehicles and UI strings to fall back to raw keys after War Thunder updates. `wingman-loc` combines a **direct CSV editing experience** with **per-Playset incremental workspaces** and **Paradigm A `localization.blk` modular mounting**:

```mermaid
flowchart LR
    Base["Official <WT_ROOT>/lang/*.csv (Read-Only Base)"] --> Editor["Direct CSV Editor + Cross-File Fuzzy Search"]
    Pack["Imported Text Pack (Paradigms A/B/C/D / CSV)"] --> Diff["3-Way Diff (Base vs Current Workspace vs Incoming Pack)"]
    Diff -- "Resolve Conflicts & Apply Selected" --> Ws["Playset Delta Workspace (<data_root>/loc_workspaces/<playset_id>.json)"]
    Editor -- "Inline Auto-Save / Favorites / Per-Entry, Source, or Global Reset" --> Ws
    Ws -- "Compile Pure Key-Value Semicolon CSVs Only" --> Mount["Write lang/wt_wingman/<playset_id>/ & Mount in localization.blk"]
```

- **Per-Playset Delta Workspace, Favorites & Origin Tracking (Zero Game Pollution)**: Each Playset owns `<data_root>/loc_workspaces/<playset_id>.json` at the data root (keeping `library/` strictly for asset mods with no custom localization subdirectories), persisting modified `(target_csv, key, language) -> (value, source_id)` entries, origin batch metadata (`Manual Edit` or an imported pack batch), and bookmarked `(target_csv, key)` favorites to support single-entry reset, per-source batch revert, and global reset to default (preserving favorites). **All origin and favorite metadata remains strictly outside `<WT_ROOT>` and is never written into game CSVs or `localization.blk`**; legacy `library/loc_overlays/` and `library/loc_workspaces/` files migrate automatically on startup with empty legacy directories cleaned up.
- **Paradigm A (`localization.blk` Native Modular Overlay Mount)**: Deployment compiles only clean War Thunder semicolon CSVs (`<ID|readonly|noverify>;<Language>...`) into `<WT_ROOT>/lang/wt_wingman/<playset_id>/` and appends them to `locTable` inside `<WT_ROOT>/lang/localization.blk`. Official `lang/*.csv` files are never overwritten, and Vanilla mode or global reset unmounts all WT-Wingman entries cleanly.
- **Zero-Lag Cross-File Fuzzy Search & 3-Way Import Diff Engine**: Runs zero-allocation fuzzy matching asynchronously over immutable `Arc<LocBaseCatalog>` snapshots and lightweight row handles while materializing only visible viewport rows; importing community packs (Paradigms A/B/C/D) skips mission-only `usr_*.csv` files and computes a structured 3-way diff (clean additions, conflicts with current source tags, and added keys) with off-thread cleanup on cancel/apply.
- **Strict CSV & Character Fidelity, Validation & Pack Export**: Streams UTF-8, UTF-8 BOM, and GB18030 fallback with `\r\n`, `\n`, and standalone `\r` handling plus quoted multiline semicolon fields while **strictly preserving `\t` and zero-width space `U+200B` verbatim**; provides `<color>` tag and placeholder (`{var}`/`%s`/`%d`) validation, `LocBaseFingerprint` `lang/` base staleness detection, `locTableFull` diagnostics, cross-language column copy, and standalone Paradigm A pack export.

### 5.4 Dual-domain persistence, default library path, and startup recovery (`wingman-config`)

- **Default Storage Under Application Install Directory**: The managed backup/library directory defaults under the application install directory (e.g. `<exe_dir>/WT-Wingman-Data` or `<exe_dir>/data`, organizing `library/{skins,sounds,sights,hangars,missions}`, `previews/{skins,sounds,sights,hangars,missions}`, `loc_workspaces/`, and `backups/`), customizable in Settings or via `--data-dir` / `WT_WINGMAN_DATA_DIR`, with automatic fallback to a user-local directory if the install path is not writable and isolated Debug directories to protect production data.
- **`SyncableConfig` (`settings.toml`)**: Interface language, deployment strategy (`AutoHardlink` / `AlwaysCopy`), Playset definitions (supporting Create, Duplicate, and Delete across single-active hangar, multi-enable missions, and all other managed types), audio priority ordering, disabled `.bank` overrides, and overlay ordering.
- **`LocalMachineConfig` (`local.toml`)**: Discovered and selected War Thunder installation paths, extra multi-UID `UserSights` sync targets (`extra_user_sights_dirs`), backup/library directory, window geometry, and machine-local state.
- **Backups, Sanitized Diagnostics & SHA-256 Verification**: Supports exporting/importing config and localization workspaces as `.zip` archives, exporting sanitized diagnostics `.zip` bundles (redacting user-specific paths and account identifiers), and SHA-256 integrity verification across cross-volume copies and release updates.
- **Library Index & Deployment Ledger**: Persists strictly real file-derived metadata (mod catalog, vehicle IDs, `.bank` inventory & audio domains, sight scopes, localization paradigms, hangar entry `.blk`/mission & custom `content/` flags, mission `.blk`/`usr_*.csv`/custom `content/` flags, and deployment ledger) alongside external-only optional preview references (`preview_image`, `preview_dimensions`) and explicit user annotations (`favorite`, `tags`, `source_url` — omitted when unset and never fabricated) via `.tmp -> sync_all -> rename` atomic writes. Corrupted files are quarantined as `.broken-<unix>` and recovered from `.bak` with a visible `StoreNotice` banner.
