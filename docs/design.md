# Product design and UI specification

English | [中文](design.zh.md)

This document defines:
1. **Feature scope and triage** across War Thunder's official file-level customization workflows, clearly separating **P0 essential core / P1 high-value daily workflows / P2 optional enhancements / Drop out-of-scope or anti-cheat-risk items**;
2. **The streamlined desktop UX and UI specification** built with GPUI and [`gpui-material`](https://github.com/wangdiandao/gpui-material) (Material 3 Expressive).

<a id="part-1-feature-scope-and-triage"></a>

## Part 1: Feature scope and triage

Priority levels:
- **P0 (Essential Core)**: Minimum complete loop to safely manage all **6 official** War Thunder file-level customization types — skins, audio, sights, custom text, custom hangars, and user missions/test drives — without manual folder juggling.
- **P1 (Daily High-Value)**: High-impact quality-of-life capabilities that solve the biggest War Thunder modding pain points (audio `.bank` conflict layering, Paradigm A `localization.blk` modular mounting & post-patch rebase, sight Canvas preview, content-based archive sniffing with multi-variant selection, and Playset switching).
- **P2 (Optional / Advanced)**: Useful workflows tucked cleanly into secondary drawers or settings without cluttering the main canvas.
- **Drop (Explicitly Excluded)**: Features that risk Easy Anti-Cheat / BattlEye or ToS compliance, rely on brittle web scrapers, or duplicate heavyweight external tools.

### 1. Global shell, game discovery, and safety

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Multi-source War Thunder discovery (Steam `libraryfolders.vdf` + App `236390`, Gaijin standalone registry & `%LOCALAPPDATA%\WarThunder`, Epic Games manifests, common drive paths, manual browse) | **P0** | Supports one-click rescan and manual selection across multiple client directories (e.g. Live + Dev Server) with one active target |
| Game process detection (`aces.exe` / `aces-min-cpu.exe` / `aces-be.exe`) and write-lock guard | **P0** | While running, switches the Home Hero Card to a soft sage light-green status tint and disables the Home Playset dropdown; on Manage, Playset selection is decoupled from Home (switching editing targets only), and both Vanilla mode and the currently running active Playset are pure read-only (disabling mod switches, delete buttons, and sound drag without guard toasts) while allowing all other Playsets (and creating new ones) to be edited freely in `settings.toml` without touching `<WT_ROOT>` or `config.blk` |
| Non-destructive `config.blk` switch management (`sound.enable_mod`, `debug.testLocalization`, root `hangarBlk`) | **P0** | Preserve comments and untouched blocks; always create `config.blk.wt-wingman.bak` before editing; detect and surface read-only attribute cleanly; remove root `hangarBlk` cleanly on hangar disable or Vanilla rollback |
| Managed backup / external library (defaulting under the app install directory) + transactional deployment (NTFS hardlinks/junctions on same volume, verified copy cross-volume) | **P0** | Keep original mod archives/files safe outside `<WT_ROOT>`; enable/disable without deleting user assets or duplicating gigabytes of textures; customizable in Settings |
| **Playset** & built-in **`Vanilla Mode`** fixed-width aligned dropdown switching | **P0** | Fixed-width (`196px`) edge-aligned Playset dropdown on both Home and Manage; Home switches the deployed/running Playset in `<WT_ROOT>`, while Manage switches only the editing target instantaneously without modifying Home's active Playset |
| Light / Dark / Follow System theme with Material 3 dynamic accent colors & interface density | **P0** | Native `gpui-material` dynamic seed color (`DynamicVariant::TonalSpot` + `SpecVersion::Spec2025`) + `Compact` / `Standard` / `Comfortable` density |
| Bilingual UI (`zh-CN` / `en-US`) via `rust-i18n` | **P0** | Instant runtime switching without hardcoded language branches |
| Command Palette (`Ctrl+K`) & in-app route shortcuts (`Ctrl+1`..`Ctrl+3`) | **P1** | Keyboard-first navigation, quick Playset (incl. Vanilla) switch, open game folder |
| Single-instance guard, optional launch-game shortcut, in-app SHA-256 verified GitHub Release updates | **P1** | Clean desktop hygiene without background resident bloat |
| Always-on background daemon / system tray polling | **Drop** | WT-Wingman is a launch-when-needed companion, not a background proxy service; close window to exit cleanly |
| Memory reading, process injection, HUD overlay hooks, input macros, or anti-cheat bypasses | **Drop** | **Hard safety boundary**: strictly prohibited; only official file-level customization is supported |

### 2. User Skins (`UserSkins/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Content-based resource sniffing & multi-format import (`wingman-mods::sniff`: `.zip` with UTF-8 / Unicode extra field / GB18030 fallback, `.rar` RAR4 Solid & RAR5 via `unrar`, `.7z` via `sevenz-rust2`, raw folders, standalone `.blk`/`.csv`/`.bank`, and single-level nested archives) | **P0** | Multi-action import (separate file/archive picker & folder picker + global window drag-and-drop); semantic `.blk` classification accurately routes all **6 official managed types** (skins, audio, sights, text, hangars, missions/test drives) without cross-category misclassification, strips bundled installers and rejects pure `.exe`/`.dll` tools, guards Zip-Slip, and splits multi-vehicle/multi-variant packs for explicit selection |
| Scan & adopt existing folders already inside `<WT_ROOT>/UserSkins/` | **P0** | Non-destructively index or import pre-existing skins so players can migrate smoothly |
| Enable / disable skins, rename (including in-game `UserSkins/` folder name), search & filter by vehicle name | **P0** | Searchable grid supporting local `lang/units.csv` vehicle name lookup; disabling removes the link/deployment from `UserSkins/` while preserving files in the managed library |
| Skin detail drawer: cover preview, DDS resolution/format, `.blk` texture mapping, `.tga`↔`.dds` fix & rename | **P1** | Slide-over `SideSheet` displaying real cover previews, DDS header specs, missing texture alerts, and one-click `.tga`/`.dds` extension mismatch repair |
| Native 2D thumbnail / `.dds` / `.tga` / `.png` preview | **P1** | Lightweight texture preview (plus user-assigned preview image from archive) |
| Duplicate / broken skin validation (missing referenced texture files in `.blk`) | **P1** | Inline warning badge on skins whose `.blk` references missing `.dds`/`.tga` textures |
| Batch enable/disable & tagging | **P2** | Contextual multi-select actions for large skin libraries |
| Built-in 3D vehicle model viewer or Photoshop-style DDS editor | **Drop** | High maintenance bloat; provide "Open folder / Open in external editor" instead |
| Embedded WT Live web browser / automated scraper | **Drop** | Brittle against Cloudflare/login changes; support opening WT Live in the default browser and dropping downloaded archives directly onto the window |

### 3. Audio (`sound/mod/`)

> Covers all `sound/mod/*.bank` audio mods: voice packs (crew voices), VWS (Voice Warning System), weapon/engine/kill SFX, and music.

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Import audio archives (`.zip` / `.rar` / `.7z`), raw folders, or standalone `.bank` files | **P0** | Detect `.bank` payload layout (root or nested `sound/mod/`), classify bank domains (voice packs, VWS, weapon/gun SFX, engines, kill feedback, music); prompt explicit multi-variant selection when subdirectories contain multiple versions of the same `.bank` rather than silently overwriting |
| Enable / disable audio packs & auto-sync `config.blk` `sound { enable_mod:b=yes }` | **P0** | Automatically enable the game flag when >= 1 audio pack is active, with explicit indicator and one-click toggle |
| **`.bank` conflict detection & priority layering** | **P0** | Detect overlapping `.bank` filenames across enabled audio packs; allow priority ordering (higher-priority pack wins conflicting `.bank`, or per-pack `.bank` include/exclude toggles) so voice packs, VWS, weapon/engine/kill SFX, and music coexist cleanly |
| Inspect deployed `sound/mod/` effective file map (which pack provides each `.bank`) | **P1** | Read-only effective resolution drawer for instant conflict verification |
| Game version compatibility badge / stale-bank warning after major War Thunder updates | **P1** | Record the War Thunder version when an audio pack was last verified; show a calm notice banner when the game version advances |
| FMOD `.bank` binary decompiler / audio studio editor | **Drop** | Specialized authoring workflow outside a mod manager's scope |

### 4. Custom Gun Sights (`UserSights/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Import sight `.blk` files, folders, or archives into managed library | **P0** | Semantic `.blk` classification accurately distinguishes sights from skins, hangars, and missions/test drives; structured `UserSights/<vehicle_id>/` packs preserve their original layout verbatim with a read-only target summary in the import sheet; bare `.blk` files lacking `matchExpClass` default to `all_tanks` with lossless auto-injection of the 4 standard ground classes while keeping manual vehicle ID targeting as a lightweight fallback |
| Modern per-account UID & legacy `UserSights` dual-path deployment | **P0** | Discover and deploy cleanly to modern `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` alongside legacy `<WT_ROOT>/UserSights/` without orphaned files |
| Native 2D GPUI Canvas reticle preview | **P1** | Lightweight Canvas renderer parsing `drawLines`, `drawCircles`, `drawTexts`, and rangefinder ticks from `.blk` |
| Structured `.blk` sight parameter inspector & raw `.blk` quick edit | **P1** | Adjust common parameters (font size, line thickness, crosshair colors) or inspect raw `.blk` in a `SideSheet` |
| Sight detail drawer (fuzzy search dropdown + clickable translated vehicle pills, bare-sight `matchExpClass` patch) | **P1** | Clicking a sight card opens a docked `SideSheet` (`SheetPlacement::Docked`): fuzzy search by localized name or vehicle ID shows a dropdown restricted to supported targets (the pack's own subdirectories for structured packs, or `all_tanks` + local `lang/units.csv` for bare `.blk` sights); clicking a suggestion applies immediately and renders a removable translated capsule below; bare `.blk` sights also auto-patch/offer one-click `matchExpClass` repair without maintaining a static vehicle DB, touching `global.blk`, or rendering file lists |
| Full visual CAD reticle designer | **Drop** | Specialized niche authoring tool; focus on previewing, parameter tweaking, and deployment |

### 5. Custom Localization (`lang/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Manage `config.blk` `debug { testLocalization:b=yes }` & inspect `<WT_ROOT>/lang/` (`localization.blk` and `*.csv`) base status | **P0** | Guide first-time base CSV generation cleanly with one-click `testLocalization` enablement and directory rescan |
| **Direct CSV Editing Workspace + Non-Destructive Paradigm A `localization.blk` Mount** | **P0** | Browse and inline-edit official `lang/*.csv` entries directly while persisting per-Playset incremental overrides in the managed library (`library/loc_workspaces/<playset_id>.json`); deployment compiles clean standard semicolon CSVs mounted via `localization.blk` `locTable` **without modifying official `lang/*.csv` or writing any private metadata into `<WT_ROOT>`**, preserving `\t`, `\\t`, and `U+200B` verbatim and isolating mission-only `usr_*.csv` |
| **Cross-File Fuzzy Search, Kill-Message Quick View & Per-Entry / Global Reset** | **P0** | Collapsible left sidebar with smart views (`All Files` / `Modified` / `Kill & Combat Messages`) and modified-first official CSV list; cross-file fuzzy search across keys, base text, and custom text; inline cell edits **auto-save immediately** on Enter/blur with both single-entry reset and global reset to default, plus an on-demand floating `SideSheet` for multiline/multi-language editing |
| **Import Text Pack → Full-Width 3-Way Diff Review, Conflict Resolution & Selective Apply** | **P0** | Importing community text packs (Paradigm A `localization.blk`, Paradigm B full CSV, Paradigm C multi-variant CSV, Paradigm D `pack.json`, or standalone `.csv`) computes a 3-way diff against official base and current Playset overrides (clean additions / conflicts / new keys), supporting variant & language selection, per-file checkboxes, bulk conflict strategies or per-entry side-by-side picking before applying |
| **Lightweight Origin Tracking & One-Click Batch Revert** | **P1** | Each override stores a lightweight origin tag (`Manual Edit` or an import batch) strictly inside WT-Wingman's own storage, enabling filtering by source and reverting an entire imported batch without affecting game files or unrelated manual edits |
| Built-in machine translation API client | **Drop** | External network dependency & quality issues; users import community packs or author overrides directly |

### 6. Custom Hangars (`<WT_ROOT>/<hangar>.blk` + `content/pkg_local/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Import custom hangar archives (`.zip` / `.rar` incl. RAR5 / `.7z`), raw folders, or standalone hangar `.blk` files | **P0** | First-class `BlkKind::Hangar` detection capturing entry `<hangar>.blk`, optional sibling hangar mission `.blk`, and optional `content/pkg_local/` custom map/assets; unwraps redundant wrapper folders into `library/hangars/` |
| **Single-active (mutually exclusive) hangar per Playset + lossless `config.blk` root `hangarBlk`** | **P0** | At most **1 hangar active** per Playset (enabling another switches cleanly); sets `config.blk` root `hangarBlk:t="<hangar>.blk"`, and cleanly removes all ledger-tracked hangar files + `hangarBlk` on disable or Vanilla rollback |
| Ledger-tracked root `.blk` and `content/pkg_local/` asset deployment | **P0** | Every deployed hangar `.blk` and custom asset under `<WT_ROOT>/` is recorded in the deployment ledger so untracked game or user files are never overwritten |
| Hangar detail drawer (entry `.blk`, bundled mission `.blk`, custom `content/` flag & overlap warning, reveal in Explorer) | **P1** | Docked `SideSheet` surfacing core metadata and path-overlap warnings without file list clutter |
| Built-in 3D CDK hangar map editor | **Drop** | Specialized War Thunder CDK authoring tool; WT-Wingman focuses on safe ingestion, single-active switching, and clean rollback |

### 7. User Missions & Test Drives (`UserMissions/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Import user mission & test-drive archives (`.zip` / `.rar` / `.7z`), raw folders, or standalone mission `.blk` files | **P0** | First-class `BlkKind::Mission` detection capturing mission `*.blk`s (including multi-BLK test drives such as TankPolygon), bundled `usr_*.csv` mission localization, and optional `content/` assets; unwraps outer `UserMissions/` folders cleanly into `library/missions/` |
| **Multi-enable per Playset + ledger-tracked deployment to `UserMissions/`** | **P0** | Enable multiple missions/test drives simultaneously per Playset into `<WT_ROOT>/UserMissions/` (plus any bundled `<WT_ROOT>/content/`); disabling or entering Vanilla removes only ledger-tracked files without touching player private missions |
| Mission detail drawer (`usr_*.csv` & custom `content/` badges, path-overlap warning, reveal in Explorer) | **P1** | Docked `SideSheet` surfacing core metadata and path-overlap warnings without file list clutter |
| Built-in CDK Mission Editor | **Drop** | Specialized CDK authoring workflow outside a mod manager's scope |

### 8. Settings & Maintenance

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Game directory management (multi-source auto-discovery + rescan + manual browse) & Backup / Library directory (defaulting under the app install directory) | **P0** | Game installation path, client source, version, and `UserSights` paths are viewed and managed here in Settings (not shown on Home), alongside same-volume hardlink vs. cross-volume copy status |
| Deployment strategy (`Auto Hardlink` / `Always Copy`) & `config.blk` backup policy | **P0** | Defaults to same-volume NTFS hardlinks/junctions with automatic cross-volume verified copy fallback |
| Interface Language (`简体中文` / `English`) | **P0** | Native `gpui-material` segmented control with immediate runtime switching |
| Appearance (Light / Dark / Follow System, 6 curated Material 3 accent swatches, `Compact` / `Standard` / `Comfortable` density) | **P0** | Persisted in configuration and hot-applied live to `gpui-material` theme and layout density |
| Backup & export metadata/overlays (`.zip`), open data/logs/game folders, sanitized diagnostics bundle, About & in-app update check | **P1** | Matches Verve's maintenance ergonomics |

---

<a id="part-2-streamlined-product-and-ui-design"></a>

## Part 2: Streamlined product and UI design (Material 3 Expressive)

### 1. Design philosophy

- **Native Material 3 Expressive via `gpui-material`**:
  - **Expressive spring motion (`MotionScheme::Expressive`)**: Spatial springs for layout/container/shape transitions and critically damped Effects springs for color and opacity; smooth `Collapsible` disclosures, `Button::loading` (`ButtonLoadingStyle::Expressive`), full exit animations on `SideSheet` / `ConfirmDialog` / `ModalDialog`, strict respect for OS Reduced Motion, and `0fps` idle settling.
  - **Tonal surface hierarchy instead of nested 1px borders**: Establish calm aviation/tactical visual hierarchy using M3 tonal surfaces (`Surface`, `SurfaceContainerLowest`..`SurfaceContainerHighest`) with `DynamicVariant::TonalSpot` (`Spec2025`), paired with segmented containment lists (`ListSection` + `ListVariant::Segmented`, `24dp` outer / `4dp` inner corners) and filled active `gpui-material-symbols` icons.
  - **Strong typographic hierarchy & readability floor**: Use `gpui-material` `TypeRole` (`Display` / `Headline` / `Title` / `Body` / `Label`) with tabular numerals (`tnum`) for counts, disk sizes, and versions; minimum readable font size `>= 12px`.
- **Strict zero-small-text & self-explanatory affordance principle**:
  - Never place paragraphs of small pale-gray tutorial or helper text beneath headers, switches, dropdowns, or cards. Guide users through clear UI/UX affordances: direct verb-first labels (`Import Files`, `Import Folder`, `New Playset`, `Rescan`), tonal containers, icon weight, inline badges, drag-and-drop overlays, and structured variant-selection sheets.
  - **Clear feedback hierarchy (no modal-on-modal)**:
    - Paths, deployment strategy, and language options → inline segmented rows (`ListSection`, `SwitchTile`, `ChoiceTile`).
    - Startup recovery or stale `lang/` base → native `Banner` (game-running status is reflected cleanly by the Home Hero Card's tonal color rather than a warning banner, while blocked write attempts surface a bottom-right floating `Snackbar`).
    - Instant confirmations and peripheral errors → bottom-right absolute-positioned floating `Snackbar` (outside normal flex flow so showing/hiding causes zero layout shift to the sidebar or page content).
    - Mod details, sight vehicle target picker, kill-message/CSV editors, conflict resolvers, and multi-variant import review → edge-docked modal `SideSheet` (`SheetPlacement::Docked`).
    - Destructive confirmations (remove from library, delete Playset, restore `config.blk`) → `ConfirmDialog`.
    - Empty states → borderless `EmptyView` with `SoftBurst` icon container, primary CTA, and drag-and-drop target.
- **Strict real-data-only principle (Zero Fake Data)**: Every control binds directly to `wingman-core` domain snapshot slices and `AppCommand` dispatches. **Cards display only fields actually extractable from real game/archive files** — never fabricate author, game version, or description fields when absent.

### 2. Information architecture and shell layout (3-item collapsible sidebar)

```mermaid
flowchart LR
    Shell["WT-Wingman Main Window (Minimal TitleBar + Collapsible Sidebar + Global Drop)"]
    Shell --> P1["1. Home (Simplified Hero Card + Playset Dropdown + 6-Type 3×2 Summaries)"]
    Shell --> P2["2. Manage (Left-Aligned 6-Tab Category ButtonGroup + Right-Aligned Playset Dropdown)"]
    Shell --> P3["3. Settings (Directories / Appearance / General)"]
```

- **Minimal client-drawn TitleBar**: Displays only the sidebar collapse/expand button, app emblem + name on the left, and native OS window caption buttons on the right (no top-right status pill clutter).
- **Collapsible 3-item sidebar (`Home` / `Manage` top group + bottom-anchored `Settings`)**: Starts expanded (`196px`) with `Home` and `Manage` at the top and a flexible spacer anchoring `Settings` cleanly at the bottom (identical horizontal padding, icon alignment, and active pill styling in both expanded and collapsed icon-rail states, with hover tooltips and zero bottom clutter).
- **Zero redundant page headlines**: Because the active sidebar destination already indicates the current page, individual pages omit top-left `Headline` titles.
- **Manage page split top bar**:
  - **Left-aligned**: Connected 6-tab Material 3 `ButtonGroup` (`sliding_indicator(true)`) inside a rounded tonal pill track (`SurfaceContainerHigh`) switching between **Skins**, **Audio**, **Sights**, **Text**, **Hangars**, and **Missions**;
  - **Right-aligned**: **Fixed-width edge-aligned Playset dropdown** (`196px` trigger and flush `196px` popup menu) controlling ONLY Manage's **editing target** (`Vanilla` or any user Playset, instant 0ms switch decoupled from Home's deployed Playset). Each user playset row displays its **name on the left** and a **delete button on the right**, with **"New Playset"** anchored at the bottom (creating a playset selects it for editing in Manage without overwriting Home's active Playset).
- **Multi-action import UX**: Toolbar import offers separate file/archive picker and folder picker actions (matching native Windows dialog semantics) alongside global **window drag-and-drop** (`ExternalPaths` / `DropTarget`). When `wingman-mods::sniff` inspects a drop, it automatically classifies all 6 official managed resource types and opens a structured import review drawer whenever multiple variants (multi-version `.bank`, multi-vehicle skins, multi-variant CSV) or stripped-executable warnings need user confirmation before committing.

### 3. Per-page specifications

1. **Home**:
   - **Unified `1120px` layout baseline**: Home shares Manage's `1120px` centered main column (`px(28px)` horizontal padding) for zero horizontal jump when switching top-level routes.
   - **Simplified Hero War Thunder card**: Displays **`War Thunder`** + a **version-only badge** (e.g. `v2.63.0.21` — **NO `Steam · ` or client source prefix**) on the left, and the **Playset dropdown menu** on the right (switching directly between `Vanilla` and any user-created Playset). **War Thunder's live running state is reflected cleanly by the Hero Card's color, status accent, and trigger lock**: steel-blue `PrimaryContainer` when idle and configured, switching automatically to a calm, glare-free **sage running status tint** (`#C9E2D2` with `#163523` foreground and `#1E824C` left status bar/dot in light mode; `#1B3126` deep sage container with `#C9F0D8` foreground and `#4ADE80` left status bar/dot in dark mode) when running, while **greying out and disabling the Home Playset dropdown** (no warning banner, refreshed on window activation and lightweight background polling). **Does NOT display the game installation path on Home** (the installation path and client source are viewed and managed in Settings).
   - **6 semantic-toned category summary cards (3×2 Bento grid)**: Covers all 6 managed types with differentiated M3 tonal icon badges — **Skins & Sights** (`PrimaryContainer`), **Audio & Text** (`SecondaryContainer`), **Hangars & Missions** (`TertiaryContainer`) — showing real active/total counts, disk size (with **Text** displaying the active Playset's real modified entry count and affected CSV file count), and a subtle `3px` bottom utilization bar; surfaces a calm amber dot on the **Audio** icon badge when `.bank` conflicts exist, and jumps directly to the corresponding Manage tab.
   - Compact `config.blk` flags summary (`enable_mod`, `testLocalization`, and active `hangarBlk` when set) and real deployment status.
2. **Manage**:
   - **Top bar**: **Left-aligned** 6-tab connected pill `ButtonGroup` switching **Skins / Audio / Sights / Text / Hangars / Missions**; **right-aligned** **fixed-width edge-aligned Playset dropdown** (`Vanilla` + user playsets with **name on the left** and **delete button on the right**, plus **"New Playset"** at the bottom). **Decoupled editing target**: switching playsets in Manage ONLY changes the playset being edited (instant 0ms switch, never modifies Home's `active_playset_id` or deploys to `<WT_ROOT>`, and stays independent across game-exit transitions). Viewing **`Vanilla`** or the currently deployed playset while War Thunder runs renders Manage in **pure read-only mode** (all mod switches, delete buttons, and sound reordering are greyed-out/disabled with no guard snackbar, while Reveal in Explorer and Import stay available); editing an idle deployed playset reconciles `<WT_ROOT>`, and editing any non-active playset mutates only `settings.toml` identically whether the game is running or idle.
   - **Filter & import row**: All Manage sub-pages (Skins / Audio / Sights / Text / Hangars / Missions) share a uniform fixed `36px` toolbar control height with flush vertical alignment and zero height growth when typing or toggling. Standard tabs provide live-count `All N / Enabled K / Disabled M` filter toggles, a borderless pill search input (with an inline fixed-height clear button), and a multi-action **Import** control (file/archive picker + folder picker) plus global window drag-and-drop for archives, folders, and standalone `.blk`/`.csv`/`.bank` files.
   - **Real-data-only uniform fixed-height 2-column grid cards, compact single-column Audio list & Direct CSV Localization Editor** (clean switches with no redundant "Enabled / Disabled" labels and zero fabricated fields):
     - **Uniform fixed-height grid cards (Skins, Sights, Hangars, Missions)**: Every grid card enforces an exact uniform height (`136px`) with single-line truncated title/subtitle and a non-wrapping clipped pill row so all cards align flush across the 2-column grid. Enabled vs. disabled states are distinguished cleanly through surface elevation and title contrast; secondary card icon actions (detail/reveal/delete) subtly reveal on hover/focus without shifting layout:
       - **Skins Cards**: Name, `.blk`-extracted applicable vehicle name(s) (localized via local `lang/units.csv` when available), disk size, and switch; clicking opens a docked detail `SideSheet` with DDS specs, missing-texture checks, one-click `.tga`↔`.dds` fix, and rename (updating the deployed `UserSkins/` folder name).
       - **Sights Cards**: Name, single `.blk` filename when applicable, disk size, and switch (no `.blk` file count or target-scope / vehicle badges); clicking a card opens a docked detail `SideSheet` with a fuzzy vehicle search dropdown, clickable translated capsules to apply or remove targets, and one-click `matchExpClass` repair on bare `.blk` sights.
       - **Hangars Cards**: Name, entry `<hangar>.blk` filename, disk size, and **single-active (mutually exclusive) radio toggle** (visually distinguishing single-select hangar switching from multi-enable switches; enabling switches the active hangar and patches `config.blk` root `hangarBlk`; clicking the active hangar again reverts to the default hangar); clicking opens a docked detail `SideSheet` showing `content/` overlap checks and rename.
       - **Missions Cards**: Name, single `.blk` filename when applicable, disk size, and **multi-enable switch** (no `.blk` file count or redundant localization badge); clicking opens a docked detail `SideSheet` showing `content/` overlap checks and rename.
     - **Direct CSV Localization Editor & Diff Review (`Text`)**:
       - **Editor Mode**: Aligned to Manage's shared `1120px` centered container (`px(28px)`) and uniform `36px` toolbar control height with zero top-bar shift across tabs. Compact toolbar with sidebar collapse toggle, concise **cross-file fuzzy search** (debounced asynchronous background indexing with fixed height while typing), language column selector, `Sources ▾` popover (filter or revert an entire imported batch), `Reset All` (via `ConfirmDialog`), and `Import Text Pack` `SplitButton`. Below lies a `SplitPane` with a collapsible left file sidebar (`All Files` / `Modified` / `Favorites` smart views plus modified-first official CSV files; auto-collapses below `960px` width) and a fixed-header virtualized 3-column table (`Key` / `Official Base` / `Current Value`). Clicking any value cell edits inline and **auto-saves immediately** on Enter/blur (syncing via Paradigm A `localization.blk` mounting when editing an idle active Playset); modified rows show a primary left accent bar with per-row `↺` reset, and every row offers a `★` favorite toggle button. Viewing `Vanilla` or a running active Playset enters pure read-only mode.
       - **Import Pack Diff Review Mode**: Importing an archive, folder, or `.csv` localization pack opens an inline **Diff Review workspace** inside `Manage → Text` (no modal-on-modal) with variant & language selectors, left per-file checkboxes with conflict badges, and right tabbed diff list prioritizing `Conflicts` with bulk resolution strategies, one-click left/right conflict cards, new-key toggle, and diff search before applying selected changes into the current Playset.
     - **Audio compact single-column live drag-reorder & accessible list (`Audio`)**: Compact 1-per-row vertical list (`64px` fixed row height) showing name, a calm conflict dot when overlapping `.bank` files exist, and disk size — with no `.bank` file count, audio domain tags, or `#1`/`#2` priority pills (vertical order alone communicates priority cleanly). Enabled audio packs support **whole-card floating live drag-reordering among enabled rows** (`SurfaceContainerHighest` lifted card with primary border, equal-height `64px` dashed slot placeholder, and `200ms` `ease_out_quint` neighbor slide transitions committing once on drop), and provide **WCAG 2.2 AA accessible single-pointer Move Up / Move Down (`↑`/`↓`) buttons** for unlocked enabled rows; clicking a row's details button opens a docked `SideSheet` showing `.bank` conflict winners/overrides, per-`.bank` enable switches, major-version compatibility status, and rename, paired with an effective `sound/mod/` resolution drawer. Vanilla and locked playsets disable dragging and reordering; disabled audio packs appear below a subtle divider.
3. **Settings**:
   - Consolidated into **3** clean segmented `ListSection::segmented` groups backed by real config with zero small tutorial text:
     1. **Directories**: Merges **War Thunder Directory** (multi-source Auto-Detect, Browse, Open Folder, plus multi-install `ChoiceTile`), **UserSights Directory** `ChoiceTile`, and **Library Directory** (Browse with migration, Open Folder, plus a live `Same volume · Hardlink` / `Cross volume · Copy` tonal status pill when a game directory is configured).
     2. **Appearance**: **Theme Mode** (`Follow System` / `Light` / `Dark`), **Accent Color** (6 curated Material 3 Expressive circular color swatches with a crisp selection ring & check icon), and **Interface Density** (`Compact` / `Standard` / `Comfortable`), persisted and hot-applied live.
     3. **General**: Merges **Deployment Strategy** (`Auto Hardlink / Junction` vs. `Always Copy`) and **Interface Language** (`简体中文` / `English`, instant runtime switching).
