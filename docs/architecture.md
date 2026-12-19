# System architecture

English | [中文](architecture.zh.md)

WT-Wingman is a native desktop War Thunder companion built with **Rust** and **GPUI (`gpui-material`)**. It targets **Windows** first while preserving clean cross-platform OS abstraction boundaries for future macOS and Linux support.

The architecture is designed for **strict modularity, compile-time dependency hygiene, non-destructive game file safety, and effortless incremental evolution**. Every UI page, archive extractor, deployment strategy, `.blk` handler, or localization overlay stage can evolve or be tested independently without leaking state across boundaries.

<a id="core-architectural-principles"></a>

## 1. Core architectural principles

1. **Strict User-Space File-Level Boundary (Zero Anti-Cheat Risk)**: WT-Wingman runs strictly as a standard user process and touches only War Thunder's officially supported customization files (`UserSkins/`, `sound/mod/`, `UserSights/`, `lang/`, and documented `config.blk` flags). It never requests elevated privileges, never opens game process memory, and never injects DLLs or hooks.
2. **Headless Core**: All `.blk` parsing, archive inspection, mod library indexing, conflict resolution, localization CSV compilation, and game-directory deployment live in UI-free crates (`wingman-core` and lower). The GPUI layer is strictly a read-only projection and command dispatcher.
3. **Feature-Sliced UI**: No global god-view, god-state, or global modal enum. Each business page (`overview`, `skins`, `sounds`, `sights`, `localization`, `settings`) owns its own GPUI `Entity`, local search/filter/draft state, scroll handles, and scoped `SideSheet` / confirmation views.
4. **Compile-Time Unidirectional Workspace DAG**: Cargo Workspace boundaries enforce one-way dependencies, preventing circular coupling and UI leakage into domain logic.
5. **Single-Writer CQRS + Sliced Snapshot Projection**: Every mutation flows serially through `AppCoordinator` via typed `AppCommand`s; read paths access lock-free `ArcSwap<AppSnapshot>` domain slices tagged with per-domain monotonic `Revision` counters so edits in one feature only repaint subscribed views.
6. **Managed External Library + Transactional Deployment**: Original user mods live in an independent managed library outside `<WT_ROOT>`. Deploying into War Thunder uses deterministic manifests, atomic temp-file writes, pre-edit backups, and rollback on failure so enabling, disabling, or switching loadouts never destroys user assets.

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
            Mods["ModLibrary & Deployer (wingman-mods)"]
            Loc["LocalizationCompiler (wingman-loc)"]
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

    subgraph LibRoot["Managed Library Root (Outside Game Folder)"]
        LibFiles["skins/ | sounds/ | sights/ | loc_overlays/ | loc_base/ | backups/"]
        MetaDb["settings.toml | local.toml | library.db"]
    end

    subgraph GameRoot["War Thunder Installation (<WT_ROOT>, Scoped Write Paths Only)"]
        ConfigBlk["config.blk (+ config.blk.wt-wingman.bak)"]
        UserSkins["UserSkins/"]
        SoundMod["sound/mod/"]
        UserSights["UserSights/"]
        LangDir["lang/*.csv"]
    end

    Cfg <--> MetaDb
    Mods <--> LibFiles
    Loc <--> LibFiles
    Game -- "non-destructive patch" --> ConfigBlk
    Mods -- "hardlink / junction / copy" --> UserSkins
    Mods -- "priority-resolved .bank deploy" --> SoundMod
    Mods -- "target-scoped .blk deploy" --> UserSights
    Loc -- "atomic compiled CSV write" --> LangDir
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
| `wingman-blk` | lib | Lossless/non-destructive War Thunder `.blk` text tokenizer, AST, structured query/patcher (`config.blk`), skin texture manifest parser, and gun sight geometry parser (`drawLines`, `drawCircles`, `drawTexts`, `crosshair_hor_ranges`) | Pure Rust, zero OS/network/UI dependencies; preserves untouched formatting and comments |
| `wingman-config` | lib | Dual-domain settings (`SyncableConfig` / `LocalMachineConfig`), schema versioning & forward migration, SQLite metadata store (`library.db` for mod inventory, tags, vehicle bindings, loadouts, deployment ledger), atomic persistence | Zero UI or game-process dependencies; single source of truth for data paths (`--data-dir`, `.portable`, debug/release isolation) |
| `wingman-sys` | lib | OS native abstractions (Windows first, macOS/Linux traits preserved): NTFS hardlink & directory junction helpers, same-volume detection, running process probe (`aces.exe`), reveal in Explorer / open external editor, single-instance lock | Hides platform details behind clean traits; provides in-memory/mockable hooks for headless tests |
| `wingman-game` | lib | War Thunder install discovery (Steam `libraryfolders.vdf`, Gaijin Launcher registry, manual path validation), game version reading (`content/pkg_main.ver` / metadata), safe `config.blk` flag toggling (`enable_mod`, `testLocalization`) with pre-edit backup & read-only detection | Strict path scoping: never reads or writes files outside validated `<WT_ROOT>` customization surfaces |
| `wingman-mods` | lib | Domain models, archive smart inspection & safe extraction (`.zip` / `.7z` / `.rar` with Zip-Slip, symlink escape, and decompression-bomb limits), UserSkins adoption/validation, Sound Mod `.bank` conflict detection & priority resolution, UserSights vehicle assignment, transactional hardlink/copy deployment & Vanilla rollback | Pure domain & filesystem operations against injected roots; 100% testable on temporary mock game directories |
| `wingman-loc` | lib | Streaming semicolon-delimited UTF-8/BOM CSV parser/writer for `lang/*.csv`, declarative localization overlay schema (kill-message presets + key/value patches), ordered overlay compiler, post-patch base rebase/diff engine, legacy full-CSV-to-overlay extractor | Never mutates base snapshots; deterministic compiler pipeline with structured diagnostics |
| `wingman-core` | lib | Single-writer `AppCoordinator`, typed `AppCommand` dispatch, domain-sliced `AppSnapshot` publishing, loadout switching, background archive import/scan tasks with cancellation, backup/export, diagnostics sanitization, and SHA-256 verified update checks | **Strictly zero GPUI / `gpui-material` dependencies**; 100% headless integration testable |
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
    ├── overview/            # Game status, Vanilla toggle, config.blk summary, loadout switcher
    ├── skins/               # Virtualized grid/list, filters, SkinDetailSheet (2D texture preview)
    ├── sounds/              # Priority list, conflict banner, SoundDetailSheet, EffectiveMapSheet
    ├── sights/              # Scope filter list, SightDetailSheet (Canvas reticle preview + .blk)
    ├── localization/        # Overlays tab, Kill/Hit Quick Editor, All Entries virtual table, Rebase
    └── settings/            # Game & Library, Appearance & Density, Data & Maintenance, About
```

### UI decoupling invariants

1. **Sliced Snapshot Projection**: `AppSnapshot` splits into independent `Arc` slices with monotonic `Revision` numbers:
   - `overview: Arc<OverviewSlice>` (active game install, version, running state, `config.blk` flags, Vanilla/loadout state, disk summary)
   - `skins: Arc<SkinsSlice>` (indexed skins, validation warnings, active filters/counts)
   - `sounds: Arc<SoundsSlice>` (priority-ordered sound packs, `.bank` conflict graph, effective deployed map)
   - `sights: Arc<SightsSlice>` (indexed sights, vehicle/class assignments)
   - `localization: Arc<LocalizationSlice>` (base `lang/` health, ordered overlay packs, compiled status, rebase diagnostics)
   - `settings: Arc<SettingsSlice>` (`SyncableConfig` + `LocalMachineConfig` + recovery `StoreNotice`s)
2. **Private Local State**: Text fields, search queries, filter chips, scroll handles, and unsaved draft forms belong exclusively to each feature's GPUI `Entity`.
3. **Host-Managed Overlays**: `AppShell` exposes `ShellHandle::open_sheet(...)` and `ShellHandle::confirm(...)` so features submit self-contained views without maintaining a global `ActiveModal` enum.

<a id="core-backend-subsystems"></a>

## 5. Core backend subsystems

### 5.1 Non-destructive `.blk` patching & `config.blk` safety (`wingman-blk` & `wingman-game`)

- War Thunder's `config.blk` is updated by the game launcher and client on exit. WT-Wingman uses a span-preserving parser in `wingman-blk` so modifying `sound { enable_mod:b=yes }` or `debug { testLocalization:b=yes }` only touches the target key (or appends the missing block cleanly) while preserving every comment, graphics setting, and user customization intact.
- Before any write to `config.blk`, `wingman-game` verifies `aces.exe` is not running, checks whether `config.blk` is marked read-only (surfacing an explicit confirmation/unlock prompt rather than silently clearing user flags), copies the previous file to `config.blk.wt-wingman.bak`, and writes via `tempfile -> sync_all -> atomic rename`.

### 5.2 Managed library, deployment ledger, and sound `.bank` conflict resolution (`wingman-mods`)

- **Deployment Ledger (`library.db`)**: WT-Wingman records every path it deploys into `<WT_ROOT>/{UserSkins,sound/mod,UserSights,lang}` along with its SHA-256 / file metadata. Disabling a mod or switching to **Vanilla Mode** removes *only* entries tracked in the ledger (or explicitly adopted by the user), guaranteeing WT-Wingman never deletes unrelated game files or untracked user data.
- **Same-Volume Hardlinks / Junctions with Cross-Volume Fallback**: On NTFS when the managed library and `<WT_ROOT>` share a drive, deployment defaults to hardlinks/junctions for instant zero-duplication activation; across volumes (or when configured), it falls back to verified file copy.
- **Sound Mod Priority Layering**: Enabled sound packs form an ordered priority list. For each `.bank` file provided by enabled packs (respecting per-pack file exclusions), the highest-priority pack owns that `.bank` in `sound/mod/`. Conflicts are computed deterministically and surfaced as structured `BankConflict` records rather than silent overwrites.
- **Safe Archive Ingestion**: Archive extraction enforces strict canonical path checks (blocking `..`, absolute paths, drive prefixes, and symlinks), entry count caps, and total uncompressed byte budgets to defend against Zip-Slip and decompression bombs.

### 5.3 Declarative localization overlay compiler (`wingman-loc`)

Editing War Thunder's raw `lang/*.csv` files directly breaks whenever a major game update adds new vehicles or UI keys. WT-Wingman models custom localization as an **immutable compilation pipeline**:

```mermaid
flowchart LR
    Base["Game-Generated Base lang/*.csv (Read-Only Snapshot)"] --> O1["Overlay 1: Community Text Pack (Diff)"]
    O1 --> O2["Overlay 2: Vehicle / Weapon Renames"]
    O2 --> O3["Overlay 3: Kill & Hit Messages Preset"]
    O3 --> Val["Validate UTF-8, Semicolon Escaping & Key Existence"]
    Val -- "Success" --> Commit["Atomic Write to <WT_ROOT>/lang/*.csv"]
    Val -- "Diagnostics" --> Report["Structured Rebase / Orphaned-Key Report"]
```

- **CSV Fidelity**: Preserves War Thunder's exact semicolon (`;`) delimiter, header columns, quoting rules, and UTF-8 encoding across all language columns (`English`, `Chinese`, etc.).
- **Post-Update Rebase**: When War Thunder updates and regenerates official `lang/*.csv`, the user refreshes the base snapshot and recompiles all overlays in one click — every new game string is preserved intact, while any overlay entry targeting a removed upstream key is flagged as an orphaned-key diagnostic rather than silently corrupting the table.

### 5.4 Dual-domain persistence & startup recovery (`wingman-config`)

- **`SyncableConfig` (`settings.toml`)**: Preferences, appearance, language, deployment strategy, loadout definitions, and overlay ordering.
- **`LocalMachineConfig` (`local.toml`)**: Machine-specific War Thunder installation paths, managed library directory, window geometry, UI density (`compact` / `standard` / `comfortable`), and last-checked update state.
- **`library.db` (SQLite WAL)**: Mod catalog, vehicle tags, `.bank` inventory, deployment ledger, and version compatibility records.
- **Debug / Portable / Custom Isolation**: Supports `--data-dir` / `WT_WINGMAN_DATA_DIR`, `.portable` marker adjacent to the executable (`<app_dir>/data`), and isolated Debug directories (`WT-Wingman-dev`) so development builds never touch a user's installed library. Corrupted config or SQLite files are quarantined as `.broken-<unix>` and recovered from `.bak` with a visible `StoreNotice` banner.
