# System architecture

English | [中文](architecture.zh.md)

WT-Wingman is a native desktop War Thunder companion built with **Rust** and **GPUI (`gpui-material`)**. It targets **Windows** first while preserving clean cross-platform OS abstraction boundaries for future macOS and Linux support.

The architecture is designed for **strict modularity, compile-time dependency hygiene, non-destructive game file safety, and effortless incremental evolution**. Every UI page, archive extractor, deployment strategy, `.blk` handler, or localization overlay stage can evolve or be tested independently without leaking state across boundaries.

<a id="core-architectural-principles"></a>

## 1. Core architectural principles

1. **Strict User-Space File-Level Boundary (Zero Anti-Cheat Risk)**: WT-Wingman runs strictly as a standard user process and touches only War Thunder's officially supported customization files (`UserSkins/`, `sound/mod/`, modern per-account `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` alongside legacy `<WT_ROOT>/UserSights/`, `lang/` `localization.blk` & `*.csv`, and documented `config.blk` flags). It never requests elevated privileges, never opens game process memory, and never injects DLLs or hooks.
2. **Headless Core**: All `.blk` parsing, archive inspection, mod library indexing, conflict resolution, localization CSV compilation, and game-directory deployment live in UI-free crates (`wingman-core` and lower). The GPUI layer is strictly a read-only projection and command dispatcher.
3. **Feature-Sliced UI**: No global god-view, god-state, or global modal enum. Each business page (`overview`, `skins`, `sounds`, `sights`, `localization`, `settings`) owns its own GPUI `Entity`, local search/filter/draft state, scroll handles, and scoped `SideSheet` / confirmation views.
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
                ModSounds["feature::sounds"]
                ModSights["feature::sights"]
                ModLoc["feature::localization"]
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
        LibFiles["library/{skins, sounds, sights, loc_overlays, loc_base}/ | backups/"]
        MetaDb["settings.toml | local.toml | library & ledger"]
    end

    subgraph GameRoot["War Thunder Customization Surfaces (Whitelisted Official Paths Only)"]
        ConfigBlk["<WT_ROOT>/config.blk (+ config.blk.wt-wingman.bak)"]
        UserSkins["<WT_ROOT>/UserSkins/"]
        SoundMod["<WT_ROOT>/sound/mod/"]
        UserSights["UserSights (Saves/<UID>/production/UserSights + legacy <WT_ROOT>/UserSights)"]
        LangDir["<WT_ROOT>/lang/ (localization.blk mount + *.csv)"]
    end

    Cfg <--> MetaDb
    Mods <--> LibFiles
    Loc <--> LibFiles
    Game -- "non-destructive patch" --> ConfigBlk
    Mods -- "hardlink / junction / copy" --> UserSkins
    Mods -- "priority-resolved .bank deploy" --> SoundMod
    Mods -- "per-UID / target .blk deploy" --> UserSights
    Loc -- "localization.blk mount / atomic CSV write" --> LangDir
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
| `wingman-blk` | lib | Lossless/span-preserving War Thunder `.blk` tokenizer & AST, UTF-8/BOM/GB18030 decoding & binary `.blk` detection, targeted patcher (`config.blk`, `localization.blk`), semantic `.blk` classifier (skin, sight, localization config, hangar, mission/test drive), skin texture manifest parser, and gun sight geometry parser (`drawLines`, `drawCircles`, `drawTexts`, `drawQuads`, `crosshair_hor_ranges`) | Pure Rust, zero OS/network/UI dependencies; preserves untouched formatting and comments |
| `wingman-config` | lib | Dual-domain settings (`SyncableConfig` / `LocalMachineConfig`), **Playset** model (built-in virtual `Vanilla` state + user-created Playsets CRUD), real-metadata-only mod library index & deployment ledger, atomic persistence with `.bak` recovery | Zero UI or game-process dependencies; defaults backup/library storage under the application install directory (overridable via Settings, `--data-dir`, or env var) |
| `wingman-sys` | lib | OS native abstractions (Windows first, macOS/Linux traits preserved): NTFS hardlink & directory junction helpers, same-volume detection, running process probe (`aces.exe` / `aces-min-cpu.exe` / `aces-be.exe`), reveal in Explorer / open external editor, writable install-dir resolution, single-instance lock | Hides platform details behind clean traits; provides mockable hooks for headless tests |
| `wingman-game` | lib | Multi-source War Thunder install discovery (Steam `libraryfolders.vdf` + App `236390`, Gaijin standalone registry & `%LOCALAPPDATA%\WarThunder`, Epic Games manifests, common drive paths, manual selection), version reading (`content/pkg_main.ver` / `warthunder.yup` / PE version), modern per-account UID & legacy `UserSights` discovery, safe `config.blk` flag toggling (`enable_mod`, `testLocalization`) with pre-edit backup & read-only detection | Strict path scoping: never reads or writes files outside validated official customization surfaces |
| `wingman-mods` | lib | Domain models, content-based resource sniffer (`wingman-mods::sniff`) & multi-format safe ingestion (`.zip` / `.rar` / `.7z` / raw folders / standalone `.blk`·`.csv`·`.bank` + single-level nested archive inspection), executable filtering/rejection (`.exe`/`.dll`), semantic disambiguation & multi-variant selection, sound `.bank` conflict detection & priority resolution, dual-path sight deployment, transactional Playset reconciliation & Vanilla rollback | Pure domain & filesystem operations against injected roots; 100% testable on temporary mock game directories |
| `wingman-loc` | lib | Streaming semicolon-delimited CSV parser/writer (UTF-8 / BOM / GB18030, `\r\n`/`\n`/`\r`, verbatim preservation of `\t` and `U+200B`), **Paradigm A native `localization.blk` modular overlay mounting** (without overwriting official CSVs) plus full-table CSV diff/compilation, multi-variant CSV domain inference, `pack.json` bundle support, and `usr_*.csv` mission filtering | Never mutates official CSVs or base snapshots; deterministic pipeline with structured diagnostics |
| `wingman-core` | lib | Single-writer `AppCoordinator` / `WingmanCore`, typed `AppCommand` dispatch, real-data-only domain-sliced `AppSnapshot` publishing, Playset CRUD & switching, background sniffing/import/reconcile tasks, backup/export, and sanitized diagnostics | **Strictly zero GPUI / `gpui-material` dependencies**; 100% headless integration testable |
| `wingman-ui-kit` | lib | Thin Material 3 Expressive wrapper over `gpui-material`: dynamic theme builder, segmented list & hero toggle composites, virtualized list/grid helpers, native 2D DDS/image thumbnail decoder, native GPUI Canvas gun-sight reticle renderer | Isolates upstream `gpui-material` evolution; **holds zero domain state** |
| `wingman-app` | bin | Desktop composition root & vertical feature-sliced UI (`shell/` + `features/{overview,skins,sounds,sights,localization,settings}/`), Tokio ↔ GPUI bridge, drag-and-drop import flow | Feature slices **never import each other's internals**; communicate strictly via `AppCommand` / `UiStore` / `ShellHandle` |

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
│   ├── drop_overlay.rs      # Global drag-and-drop overlay & smart ImportReviewSheet
│   ├── crash_notice.rs      # One-time crash notice banner
│   └── update_dialog.rs     # In-app release update dialog (CHANGELOG + SHA-256 verified install)
└── features/                # Fully autonomous slices, zero cross-imports
    ├── overview/            # Home status, Playset dropdown (incl. Vanilla), config.blk summary, category cards
    ├── skins/               # Virtualized grid/list, filters, SkinDetailSheet (2D texture preview)
    ├── sounds/              # Priority list, conflict banner, SoundDetailSheet, EffectiveMapSheet
    ├── sights/              # Scope filter list, SightDetailSheet (Canvas reticle preview + .blk)
    ├── localization/        # Overlays tab, Kill/Hit Quick Editor, All Entries virtual table, Rebase
    └── settings/            # Game Directory discovery/picker, Backup/Library Dir, Deployment Strategy, Language
```

### UI decoupling invariants

1. **Sliced Snapshot Projection**: `AppSnapshot` splits into independent `Arc` slices with monotonic `Revision` numbers; every field is derived strictly from real game/archive files with zero fabricated metadata:
   - `overview: Arc<OverviewSlice>` (active game install, client source, version, running state, `config.blk` flags, active Playset / Vanilla state, disk summary)
   - `skins: Arc<SkinsSlice>` (indexed skins, vehicle IDs, missing-texture warnings, counts)
   - `sounds: Arc<SoundsSlice>` (active playset priority-ordered sound packs, `.bank` domain tags, conflict graph, effective deployed map)
   - `sights: Arc<SightsSlice>` (indexed sights, target scopes, detected UID / legacy `UserSights` paths)
   - `localization: Arc<LocalizationSlice>` (`lang/` & `localization.blk` health, ordered overlay packs, paradigm & compile/rebase diagnostics)
   - `settings: Arc<SettingsSlice>` (discovered/selected game dirs, backup/library dir, deployment strategy, language, recovery `StoreNotice`s)
2. **Private Local State**: Text fields, search queries, filter chips, scroll handles, and unsaved draft forms belong exclusively to each feature's GPUI `Entity`.
3. **Host-Managed Overlays**: `AppShell` exposes `ShellHandle::open_sheet(...)` and `ShellHandle::confirm(...)` so features submit self-contained views without maintaining a global `ActiveModal` enum.

<a id="core-backend-subsystems"></a>

## 5. Core backend subsystems

### 5.1 Multi-source game discovery, dual-path `UserSights`, and `config.blk` safety (`wingman-blk` & `wingman-game`)

- **Multi-Source Installation Discovery**: `wingman-game` aggregates and canonicalizes installations across multiple sources, validating real War Thunder root markers (`config.blk`, `aces.exe` / `win64/aces.exe`, etc.) and reading client versions (`content/pkg_main.ver` → `warthunder.yup` → PE `FileVersion`):
  1. **Steam**: `HKCU` / `HKLM` registry, Steam Uninstall (`Steam App 236390`), `steamapps/libraryfolders.vdf`, and `appmanifest_236390.acf`;
  2. **Gaijin Standalone**: Windows Uninstall & `Software\Gaijin\WarThunder` registry keys plus `%LOCALAPPDATA%\WarThunder`;
  3. **Epic Games**: `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` manifests;
  4. **Common Drive Paths** across fixed volumes and **Manual Selection** (supporting multiple registered clients with one active target).
- **Modern Per-Account UID & Legacy `UserSights` Paths**: Modern War Thunder stores custom sights per account UID under `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` (respecting redirected Windows Documents folders). `wingman-game` discovers these per-UID directories alongside the legacy `<WT_ROOT>/UserSights/` path for seamless compatibility.
- **Non-Destructive `.blk` Patching & Safe Writes**: `wingman-blk` uses a span-preserving parser with UTF-8 / BOM / GB18030 decoding and binary `.blk` detection so modifying `sound { enable_mod:b=yes }`, `debug { testLocalization:b=yes }`, or `localization.blk` preserves every comment, graphics setting, and unrelated block intact. Before any write to `config.blk`, `wingman-game` verifies War Thunder processes (`aces.exe`, `aces-min-cpu.exe`, `aces-be.exe`) are not running, checks read-only attributes (reporting an explicit error rather than silently clearing flags), writes `config.blk.wt-wingman.bak`, and persists via `tempfile -> sync_all -> atomic rename`.

### 5.2 Content-based resource sniffing, archive ingestion, and Playset deployment (`wingman-mods`)

- **Multi-Format Archive & Payload Ingestion**: Uses magic-bytes detection (never blindly trusting extensions) to ingest:
  - `.zip`: Filename decoding fallback chain `UTF-8 bit 11 → Info-ZIP Unicode Extra Field (0x7075) → strict UTF-8 → GB18030` for reliable CJK archive support;
  - `.rar`: Supports both **RAR4 Solid** and **RAR5** archives via `unrar`;
  - `.7z`: Native extraction via `sevenz-rust2`;
  - **Raw folders** and **standalone `.blk` / `.csv` / `.bank` files**;
  - **Single-Level Nested Archive Inspection (max depth 1)**: When an outer archive contains no direct mod payload but wraps a single inner `.zip`/`.rar`/`.7z` (plus optional README/preview images), `wingman-mods` peeks and ingests one level deep safely.
- **Security Guards & Executable Filtering**: Enforces canonical path checks (blocking Zip-Slip `..`, absolute/drive paths, Windows reserved names, and symlinks), entry count limits, and total uncompressed byte budgets. Strictly filters/rejects executables (`.exe` / `.dll` and scripts/installers): bundled installers mixed into a valid mod are stripped with a warning, while executable-only archives are rejected outright.
- **Semantic `.blk` / `.csv` Disambiguation & Multi-Variant Selection (`wingman-mods::sniff`)**:
  - Combines `wingman-blk` and `wingman-loc` semantic classifiers to accurately separate Sound Mods (`.bank`), Skins (`replace_tex`/`set_tex` `.blk` + `.dds`/`.tga`, flagging missing textures or missing `.blk`), Sights (`crosshair*`/`drawLines`/`drawQuads`/`matchExpClass`), and Localization — preventing misclassification of **Hangars (`BlkKind::Hangar`)**, **Missions / Test Drives (`BlkKind::Mission` and `usr_*.csv`)**, or binary `.blk` files;
  - Detects **multi-variant payloads** (e.g., multi-version `.bank` subdirectories, multi-vehicle skin packs, multi-variant localization CSVs) and emits selectable `ImportVariant` choices instead of silently overwriting files.
- **Playset Transactional Deployment, Ledger, and `.bank` Priority Layering**:
  - Imported mods live outside `<WT_ROOT>` in the managed library; built-in virtual **`Vanilla Mode`** (`active_playset_id = None`) and user-created named **Playsets** drive transactional reconciliation (`reconcile_playset`);
  - Switching Playsets or entering Vanilla removes *only* paths recorded in the deployment ledger (and unmounts WT-Wingman `localization.blk` entries), guaranteeing unrelated game or user files are never touched;
  - On NTFS when the library and game share a volume, deployment defaults to hardlinks/junctions for instant zero-duplication activation; across volumes (or when `AlwaysCopy` is chosen), it uses SHA-256 verified copy;
  - Enabled sound packs in the active Playset form an ordered priority queue: the highest-priority pack owns conflicting `.bank` filenames in `sound/mod/`, and all overlaps are surfaced as deterministic `BankConflict` records.

### 5.3 Dual-paradigm localization engine (`wingman-loc`)

Editing War Thunder's raw `lang/*.csv` files directly breaks whenever a major game update adds new vehicles or UI keys. `wingman-loc` supports both **Paradigm A native `localization.blk` modular overlay mounting** and **full-table CSV diff/compilation**:

```mermaid
flowchart LR
    Src["Community / Custom Text Pack (Paradigms A/B/C/D)"] --> Detect["Semantic Detection & usr_*.csv Mission Filter"]
    Detect -- "Paradigm A: Native Modular Mount (Preferred)" --> Mount["Write lang/wt_wingman/*.csv & Append to localization.blk locTable"]
    Detect -- "Paradigms B/C/D: Diff & Declarative Compile" --> Base["Official Base lang/*.csv (Read-Only Snapshot)"]
    Base --> Compile["Ordered Overlay Compile + Encoding / Character Fidelity Check"]
    Compile -- "Pass" --> Commit["Atomic Write or Modular Mount into <WT_ROOT>/lang/"]
    Compile -- "Diagnostics" --> Report["Structured Rebase / Orphaned-Key / Conflict Report"]
```

- **Paradigm A (`localization.blk` Native Modular Overlay Mount)**: Parses and maintains custom `locTable` CSV entries (e.g. `file:t="%lang/wt_wingman/..."`) inside `<WT_ROOT>/lang/localization.blk`, layering custom localization cleanly without overwriting official `lang/*.csv` files. Disabling or switching to Vanilla unmounts only WT-Wingman's entries, keeping official updates intact.
- **Full-Table CSV Diff, Multi-Variant & Rebase (Paradigms B / C / D)**: Diffs legacy community full `menu.csv` / `units.csv` packs against the official base into clean overlays, detects multi-variant CSVs with key-pattern domain inference (`*_shop`, `*_0`, `*_1`), supports `pack.json` bundles, filters out mission/test-drive `usr_*.csv`, and provides one-click post-update base rebase with structured orphan-key diagnostics.
- **Strict CSV & Character Fidelity**: Streams UTF-8, UTF-8 BOM, and GB18030 fallback with `\r\n`, `\n`, and standalone `\r` handling plus quoted multiline semicolon fields, while **strictly preserving `\t` and zero-width space `U+200B` verbatim** (essential for Chinese localization packs).

### 5.4 Dual-domain persistence, default library path, and startup recovery (`wingman-config`)

- **Default Storage Under Application Install Directory**: The managed backup/library directory defaults under the application install directory (e.g. `<exe_dir>/WT-Wingman-Data` or `<exe_dir>/data`, organizing `library/{skins,sounds,sights,loc_overlays,loc_base}` and `backups/`), customizable in Settings or via `--data-dir` / `WT_WINGMAN_DATA_DIR`, with automatic fallback to a user-local directory if the install path is not writable and isolated Debug directories to protect production data.
- **`SyncableConfig` (`settings.toml`)**: Interface language, deployment strategy (`AutoHardlink` / `AlwaysCopy`), Playset definitions, sound priority ordering, and overlay ordering.
- **`LocalMachineConfig` (`local.toml`)**: Discovered and selected War Thunder installation paths, backup/library directory, window geometry, and machine-local state.
- **Library Index & Deployment Ledger**: Persists strictly real file-derived metadata (mod catalog, vehicle IDs, `.bank` inventory, sight scopes, localization paradigms, and deployment ledger) via `.tmp -> sync_all -> rename` atomic writes. Corrupted files are quarantined as `.broken-<unix>` and recovered from `.bak` with a visible `StoreNotice` banner.
