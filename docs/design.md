# Product design and UI specification

English | [中文](design.zh.md)

This document defines:
1. **Feature scope and triage** across War Thunder's official file-level customization workflows, clearly separating **P0 essential core / P1 high-value daily workflows / P2 optional enhancements / Drop out-of-scope or anti-cheat-risk items**;
2. **The streamlined desktop UX and UI specification** built with GPUI and [`gpui-material`](https://github.com/wangdiandao/gpui-material) (Material 3 Expressive).

<a id="part-1-feature-scope-and-triage"></a>

## Part 1: Feature scope and triage

Priority levels:
- **P0 (Essential Core)**: Minimum complete loop to safely manage War Thunder skins, sound mods, sights, and custom localization without manual folder juggling.
- **P1 (Daily High-Value)**: High-impact quality-of-life capabilities that solve the biggest War Thunder modding pain points (sound `.bank` conflict layering, Paradigm A `localization.blk` modular mounting & post-patch rebase, sight Canvas preview, content-based archive sniffing with multi-variant selection, and Playset switching).
- **P2 (Optional / Advanced)**: Useful workflows tucked cleanly into secondary drawers or settings without cluttering the main canvas.
- **Drop (Explicitly Excluded)**: Features that risk Easy Anti-Cheat / BattlEye or ToS compliance, rely on brittle web scrapers, or duplicate heavyweight external tools.

### 1. Global shell, game discovery, and safety

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Multi-source War Thunder discovery (Steam `libraryfolders.vdf` + App `236390`, Gaijin standalone registry & `%LOCALAPPDATA%\WarThunder`, Epic Games manifests, common drive paths, manual browse) | **P0** | Supports one-click rescan and manual selection across multiple client directories (e.g. Live + Dev Server) with one active target |
| Game process detection (`aces.exe` / `aces-min-cpu.exe` / `aces-be.exe`) and write-lock guard | **P0** | Warn and guard `config.blk` / active `.bank` / `lang/` deployment while the game is running |
| Non-destructive `config.blk` switch management (`sound.enable_mod`, `debug.testLocalization`) | **P0** | Preserve comments and untouched blocks; always create `config.blk.wt-wingman.bak` before editing; detect and surface read-only attribute cleanly |
| Managed backup / external library (defaulting under the app install directory) + transactional deployment (NTFS hardlinks/junctions on same volume, verified copy cross-volume) | **P0** | Keep original mod archives/files safe outside `<WT_ROOT>`; enable/disable without deleting user assets or duplicating gigabytes of textures; customizable in Settings |
| **Playset** & built-in **`Vanilla Mode`** dropdown switching | **P0** | Switch cleanly via a unified Playset dropdown between `Vanilla` (zero managed mods deployed, clean restore) and any user-created Playset, with inline create & per-playset delete |
| Light / Dark / Follow System theme with Material 3 dynamic accent colors & interface density | **P0** | Native `gpui-material` dynamic seed color (`DynamicVariant::Expressive`) + `Compact` / `Standard` / `Comfortable` density |
| Bilingual UI (`zh-CN` / `en-US`) via `rust-i18n` | **P0** | Instant runtime switching without hardcoded language branches |
| Command Palette (`Ctrl+K`) & in-app route shortcuts (`Ctrl+1`..`Ctrl+3`) | **P1** | Keyboard-first navigation, quick Playset (incl. Vanilla) switch, open game folder |
| Single-instance guard, optional launch-game shortcut, in-app SHA-256 verified GitHub Release updates | **P1** | Clean desktop hygiene without background resident bloat |
| Always-on background daemon / system tray polling | **Drop** | WT-Wingman is a launch-when-needed companion, not a background proxy service; close window to exit cleanly |
| Memory reading, process injection, HUD overlay hooks, input macros, or anti-cheat bypasses | **Drop** | **Hard safety boundary**: strictly prohibited; only official file-level customization is supported |

### 2. User Skins (`UserSkins/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Content-based resource sniffing & multi-format import (`wingman-mods::sniff`: `.zip` with UTF-8 / Unicode extra field / GB18030 fallback, `.rar` RAR4 Solid & RAR5 via `unrar`, `.7z` via `sevenz-rust2`, raw folders, standalone `.blk`/`.csv`/`.bank`, and single-level nested archives) | **P0** | Multi-action import (separate file/archive picker & folder picker + global window drag-and-drop); semantic `.blk` disambiguation rejects hangars/missions/test drives, filters/rejects `.exe`/`.dll` executables, guards Zip-Slip, and splits multi-vehicle/multi-variant packs for explicit selection |
| Scan & adopt existing folders already inside `<WT_ROOT>/UserSkins/` | **P0** | Non-destructively index or import pre-existing skins so players can migrate smoothly |
| Enable / disable skins, rename, tag, and filter by vehicle ID / nation / status | **P0** | Searchable virtualized grid/list; disabling removes the link/deployment from `UserSkins/` while preserving files in the managed library |
| Skin detail drawer: `.blk` texture mapping summary, disk size, target vehicle, reveal in Explorer | **P1** | Slide-over `SideSheet` without modal nesting |
| Native 2D thumbnail / `.dds` / `.tga` / `.png` preview | **P1** | Lightweight texture preview (plus user-assigned preview image from archive) |
| Duplicate / broken skin validation (missing referenced texture files in `.blk`) | **P1** | Inline warning badge on skins whose `.blk` references missing `.dds`/`.tga` textures |
| Batch enable/disable & tagging | **P2** | Contextual multi-select actions for large skin libraries |
| Built-in 3D vehicle model viewer or Photoshop-style DDS editor | **Drop** | High maintenance bloat; provide "Open folder / Open in external editor" instead |
| Embedded WT Live web browser / automated scraper | **Drop** | Brittle against Cloudflare/login changes; support opening WT Live in the default browser and dropping downloaded archives directly onto the window |

### 3. Sound Mods & Voice Packs (`sound/mod/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Import sound mod archives (`.zip` / `.rar` / `.7z`), raw folders, or standalone `.bank` files | **P0** | Detect `.bank` payload layout (root or nested `sound/mod/`), classify bank categories (crew voices, guns, engines, UI/RWR, music); prompt explicit multi-variant selection when subdirectories contain multiple versions of the same `.bank` rather than silently overwriting |
| Enable / disable sound mods & auto-sync `config.blk` `sound { enable_mod:b=yes }` | **P0** | Automatically enable the game flag when >= 1 sound mod is active, with explicit indicator and one-click toggle |
| **`.bank` conflict detection & priority layering** | **P0** | Detect overlapping `.bank` filenames across enabled packs; allow priority ordering (higher-priority pack wins conflicting `.bank`, or per-pack `.bank` include/exclude toggles) so a crew voice pack and an engine/gun SFX pack coexist cleanly |
| Inspect deployed `sound/mod/` effective file map (which pack provides each `.bank`) | **P1** | Read-only effective resolution drawer for instant conflict verification |
| Game version compatibility badge / stale-bank warning after major War Thunder updates | **P1** | Record the War Thunder version when a sound mod was last verified; show a calm notice banner when the game version advances |
| FMOD `.bank` binary decompiler / audio studio editor | **Drop** | Specialized authoring workflow outside a mod manager's scope |

### 4. Custom Gun Sights (`UserSights/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Import sight `.blk` files, folders, or archives into managed library | **P0** | Semantic `.blk` classification accurately identifies sights (preventing hangar, mission, or test-drive misclassification) and parses target directory names (`all_tanks`, vehicle IDs, `matchExpClass` metadata) |
| Modern per-account UID & legacy `UserSights` dual-path deployment | **P0** | Discover and deploy cleanly to modern `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` alongside legacy `<WT_ROOT>/UserSights/` without orphaned files |
| Native 2D GPUI Canvas reticle preview | **P1** | Lightweight Canvas renderer parsing `drawLines`, `drawCircles`, `drawTexts`, and rangefinder ticks from `.blk` |
| Structured `.blk` sight parameter inspector & raw `.blk` quick edit | **P1** | Adjust common parameters (font size, line thickness, crosshair colors) or inspect raw `.blk` in a `SideSheet` |
| Automatic sight-to-vehicle binding templates (`all_tanks` / nation / vehicle class) | **P2** | Quickly deploy one sight preset to multiple vehicles |
| Full visual CAD reticle designer | **Drop** | Specialized niche authoring tool; focus on previewing, parameter tweaking, and deployment |

### 5. Custom Localization (`lang/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Manage `config.blk` `debug { testLocalization:b=yes }` & inspect `<WT_ROOT>/lang/` (`localization.blk` and `*.csv`) base status | **P0** | Guide first-time base CSV generation cleanly and detect stale/missing `lang/` files |
| **Paradigm A Native `localization.blk` Modular Mount + Full-Table CSV Diff/Compilation** | **P0** | Prefer mounting custom CSV overlays via `localization.blk` `locTable` **without overwriting official `lang/*.csv`**; also support full-table CSV diff/compilation, multi-variant CSV selection, `pack.json` bundles, `usr_*.csv` mission filtering, and verbatim preservation of `\t` and `U+200B` |
| **Kill & Hit Message Quick Editor** | **P0** | Curated form for the most popular battle strings (target destroyed, critical hit, severe damage, aircraft destroyed, assist, hit, ricochet, etc.) backed directly by a managed overlay pack |
| Key-value search & custom entry editor across `menu.csv`, `units.csv`, `units_weaponry.csv`, `hud.csv`, etc. | **P1** | Virtualized table filtering by file, key ID, original text, or overridden text across tens of thousands of rows with zero lag |
| **One-click Post-Update Rebase / Recompile** | **P1** | After a War Thunder patch refreshes base `lang/*.csv`, re-apply all enabled overlays onto the new base and report any removed/changed upstream keys so new vehicles never show raw IDs |
| Import / export shareable overlay packs & diff legacy community full `.csv` packs into clean overlays | **P1** | Convert bulky legacy community `menu.csv` / `units.csv` packs into minimal diffs against the game base so they survive future updates |
| Built-in machine translation API client | **Drop** | External network dependency & quality issues; users import community packs or author overrides directly |

### 6. Settings & Maintenance

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Game directory management (multi-source auto-discovery + rescan + manual browse) & Backup / Library directory (defaulting under the app install directory) | **P0** | Clearly shows client source, version, and same-volume hardlink vs. cross-volume copy status |
| Deployment strategy (`Auto Hardlink` / `Always Copy`) & `config.blk` backup policy | **P0** | Defaults to same-volume NTFS hardlinks/junctions with automatic cross-volume verified copy fallback |
| Interface Language (`简体中文` / `English`) | **P0** | Native `gpui-material` segmented control with immediate runtime switching |
| Appearance extensions (Light / Dark / System, M3 `ColorPicker` seed color, `Compact`/`Standard`/`Comfortable` density) | **P1** | Added incrementally as backed by real preferences |
| Backup & export metadata/overlays (`.zip`), open data/logs/game folders, sanitized diagnostics bundle, About & in-app update check | **P1** | Matches Verve's maintenance ergonomics |

---

<a id="part-2-streamlined-product-and-ui-design"></a>

## Part 2: Streamlined product and UI design (Material 3 Expressive)

### 1. Design philosophy

- **Native Material 3 Expressive via `gpui-material`**:
  - **Expressive spring motion (`MotionScheme::Expressive`)**: Spatial springs for layout/container/shape transitions and critically damped Effects springs for color and opacity; smooth `Collapsible` disclosures, `Button::loading` (`ButtonLoadingStyle::Expressive`), full exit animations on `SideSheet` / `ConfirmDialog` / `ModalDialog`, strict respect for OS Reduced Motion, and `0fps` idle settling.
  - **Tonal surface hierarchy instead of nested 1px borders**: Establish visual hierarchy using M3 tonal surfaces (`Surface`, `SurfaceContainerLowest`..`SurfaceContainerHighest`) with `DynamicVariant::Expressive` (`Spec2025`), paired with segmented containment lists (`ListSection` + `ListVariant::Segmented`, `24dp` outer / `4dp` inner corners) and filled active `gpui-material-symbols` icons.
  - **Strong typographic hierarchy & readability floor**: Use `gpui-material` `TypeRole` (`Display` / `Headline` / `Title` / `Body` / `Label`) with tabular numerals (`tnum`) for counts, disk sizes, and versions; minimum readable font size `>= 12px`.
- **Strict zero-small-text & self-explanatory affordance principle**:
  - Never place paragraphs of small pale-gray tutorial or helper text beneath headers, switches, dropdowns, or cards. Guide users through clear UI/UX affordances: direct verb-first labels (`Import Files`, `Import Folder`, `New Playset`, `Rescan`), tonal containers, icon weight, inline badges, drag-and-drop overlays, and structured variant-selection sheets.
  - **Clear feedback hierarchy (no modal-on-modal)**:
    - Paths, deployment strategy, and language options → inline segmented rows (`ListSection`, `SwitchTile`, `ChoiceTile`).
    - Game-running locks, `.bank` conflicts, missing textures, or stale `lang/` base → native `Banner`.
    - Instant confirmations and peripheral errors → bottom `Snackbar`.
    - Mod details, `.blk`/reticle previews, kill-message/CSV editors, conflict resolvers, and multi-variant import review → floating rounded modal `SideSheet` (`SheetPlacement::Floating`).
    - Destructive confirmations (remove from library, delete Playset, restore `config.blk`) → `ConfirmDialog`.
    - Empty states → borderless `EmptyView` with `SoftBurst` icon container, primary CTA, and drag-and-drop target.
- **Strict real-data-only principle (Zero Fake Data)**: Every control binds directly to `wingman-core` domain snapshot slices and `AppCommand` dispatches. **Cards display only fields actually extractable from real game/archive files** — never fabricate author, game version, or description fields when absent.

### 2. Information architecture and shell layout (3-item collapsible sidebar)

```mermaid
flowchart LR
    Shell["WT-Wingman Main Window (Minimal TitleBar + Collapsible Sidebar + Global Drop)"]
    Shell --> P1["1. Home (Game Status + Playset Dropdown + Category Summaries)"]
    Shell --> P2["2. Manage (Left-Aligned Category ButtonGroup + Right-Aligned Playset Dropdown)"]
    Shell --> P3["3. Settings (Game Directory / Backup & Library Directory / Deployment Strategy / Language)"]
```

- **Minimal client-drawn TitleBar**: Displays only the sidebar collapse/expand button, app emblem + name on the left, and native OS window caption buttons on the right (no top-right status pill clutter).
- **Collapsible 3-item sidebar (`Home` / `Manage` / `Settings`)**: Starts expanded (`196px`) with compact top spacing and animates smoothly to a `68px` icon rail with hover tooltips; no bottom version badge clutter.
- **Zero redundant page headlines**: Because the active sidebar destination already indicates the current page, individual pages omit top-left `Headline` titles.
- **Manage page split top bar**:
  - **Left-aligned**: Connected Material 3 `ButtonGroup` (`sliding_indicator(true)`) inside a rounded tonal pill track (`SurfaceContainerHigh`) switching between **Skins**, **Sounds**, **Sights**, and **Localization**;
  - **Right-aligned**: **Playset dropdown menu** switching between **`Vanilla`** and any user-created Playset. Each user playset row displays its **name on the left** and a **delete button on the right**, with a **"New Playset"** action anchored at the bottom below the playsets.
- **Multi-action import UX**: Toolbar import offers separate file/archive picker and folder picker actions (matching native Windows dialog semantics) alongside global **window drag-and-drop** (`ExternalPaths` / `DropTarget`). When `wingman-mods::sniff` detects multiple variants (multi-version `.bank`, multi-vehicle skins, multi-variant CSV) or stripped-executable warnings, a structured import review drawer lets the user confirm variants cleanly before committing.

### 3. Per-page specifications

1. **Home**:
   - Hero War Thunder card showing client source, version, install path, and the **Playset dropdown menu** (replacing the standalone Vanilla Mode toggle switch) to switch directly between `Vanilla` and any user-created Playset.
   - 4 clickable category summary cards (**Skins**, **Sounds**, **Sights**, **Localization**) showing real active/total counts and jumping directly to the corresponding Manage tab.
   - Compact `config.blk` flags summary (`enable_mod`, `testLocalization`) and real deployment status.
2. **Manage**:
   - **Top bar**: **Left-aligned** connected pill `ButtonGroup` switching **Skins / Sounds / Sights / Localization**; **right-aligned** **Playset dropdown menu** (`Vanilla` + user playsets where each row shows its **name on the left** and a **delete button on the right**, plus **"New Playset"** at the bottom below the playsets).
   - **Filter & import row**: `All / Enabled / Disabled` filter chips paired with a multi-action **Import** control (file/archive picker + folder picker) and global window drag-and-drop for archives, folders, and standalone `.blk`/`.csv`/`.bank` files.
   - **Real-data-only minimalist 2-column cards** (clean switches with no redundant "Enabled / Disabled" labels and zero fabricated fields):
     - **Skins Cards**: Name, `.blk`-extracted vehicle ID(s), disk size, missing-texture warning badge (only when referenced textures are missing), and switch.
     - **Sounds Cards**: Priority rank (`#1`, `#2`, ...) & up/down priority buttons for `.bank` conflict layering, name, `.bank` count + domain tags + disk size, live `.bank` conflict banner/badge when overlapping, and switch.
     - **Sights Cards**: Name, `.blk` filename(s), target scope (`all_tanks` or vehicle IDs), and switch.
     - **Localization Cards**: Name, detected paradigm & target `.csv` pills, overridden entry count, and switch.
3. **Settings**:
   - Segmented `ListSection` with four real-config-backed settings groups and zero small tutorial text:
     1. **Game Directory**: Multi-source auto-discovery (Steam `libraryfolders.vdf` + App `236390`, Gaijin standalone registry & `%LOCALAPPDATA%\WarThunder`, Epic Games manifests, common drive paths), one-click **Rescan**, **Manual Browse**, and client source/version + `UserSights` path status (modern per-account UID path alongside legacy path).
     2. **Backup / Library Directory**: **Defaults under the application install directory** (e.g. `<exe_dir>/WT-Wingman-Data`), with manual browse, reveal in Explorer, and same-volume vs. cross-volume link indicator.
     3. **Deployment Strategy**: **Auto Hardlink** (same-volume NTFS hardlink/junction with automatic cross-volume verified copy fallback) vs. **Always Copy**.
     4. **Interface Language**: `简体中文` / `English` with immediate runtime UI switching.
