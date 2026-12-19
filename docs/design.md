# Product design and UI specification

English | [中文](design.zh.md)

This document defines:
1. **Feature scope and triage** across War Thunder's official file-level customization workflows, clearly separating **P0 essential core / P1 high-value daily workflows / P2 optional enhancements / Drop out-of-scope or anti-cheat-risk items**;
2. **The streamlined desktop UX and UI specification** built with GPUI and [`gpui-material`](https://github.com/wangdiandao/gpui-material) (Material 3 Expressive).

<a id="part-1-feature-scope-and-triage"></a>

## Part 1: Feature scope and triage

Priority levels:
- **P0 (Essential Core)**: Minimum complete loop to safely manage War Thunder skins, sound mods, sights, and custom localization without manual folder juggling.
- **P1 (Daily High-Value)**: High-impact quality-of-life capabilities that solve the biggest War Thunder modding pain points (sound `.bank` conflict layering, post-patch localization re-compilation, sight preview, smart archive import, loadouts).
- **P2 (Optional / Advanced)**: Useful workflows tucked cleanly into secondary drawers or settings without cluttering the main canvas.
- **Drop (Explicitly Excluded)**: Features that risk Easy Anti-Cheat / BattlEye or ToS compliance, rely on brittle web scrapers, or duplicate heavyweight external tools.

### 1. Global shell, game discovery, and safety

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Auto-detect War Thunder installation (Steam `libraryfolders.vdf` + Gaijin Launcher registry + manual folder picker) | **P0** | Support multiple client directories (e.g. Live + Dev Server) with one active target |
| Game process detection (`aces.exe`) and write-lock guard | **P0** | Warn and guard `config.blk` / active `.bank` / `lang/` deployment while the game is running |
| Non-destructive `config.blk` switch management (`sound.enable_mod`, `debug.testLocalization`) | **P0** | Preserve comments and untouched blocks; always create `config.blk.wt-wingman.bak` before editing; detect and surface read-only attribute cleanly |
| Managed external library + transactional deployment (NTFS hardlinks/junctions on same volume, verified copy cross-volume) | **P0** | Keep original mod archives/files safe outside `<WT_ROOT>`; enable/disable without deleting user assets or duplicating gigabytes of textures |
| One-click **Vanilla Mode** (clean restore) & mod **Loadouts** (presets) | **P1** | Temporarily deactivate all managed mods (keeping library intact) to diagnose post-patch crashes, or switch between themed loadouts |
| Light / Dark / Follow System theme with Material 3 dynamic accent colors & interface density | **P0** | Native `gpui-material` dynamic seed color (`DynamicVariant::Expressive`) + `Compact` / `Standard` / `Comfortable` density |
| Bilingual UI (`zh-CN` / `en-US`) via `rust-i18n` | **P0** | Instant runtime switching without hardcoded language branches |
| Command Palette (`Ctrl+K`) & in-app route shortcuts (`Ctrl+1`..`Ctrl+6`) | **P1** | Keyboard-first navigation, quick loadout switch, Vanilla toggle, open game folder |
| Single-instance guard, optional launch-game shortcut, in-app SHA-256 verified GitHub Release updates | **P1** | Clean desktop hygiene without background resident bloat |
| Always-on background daemon / system tray polling | **Drop** | WT-Wingman is a launch-when-needed companion, not a background proxy service; close window to exit cleanly |
| Memory reading, process injection, HUD overlay hooks, input macros, or anti-cheat bypasses | **Drop** | **Hard safety boundary**: strictly prohibited; only official file-level customization is supported |

### 2. User Skins (`UserSkins/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Smart import from `.zip` / `.7z` / `.rar` or folder (drag-and-drop or file picker) | **P0** | Auto-detect skin `.blk` manifests, flatten redundant wrapper directories, reject path traversal (Zip-Slip), handle multi-variant archives cleanly |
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
| Import sound mod archives (`.zip` / `.7z` / `.rar` or folder) containing FMOD `.bank` files | **P0** | Detect `.bank` payload layout (root or nested `sound/mod/`), classify bank categories (crew voices, guns, engines, UI/RWR, music) |
| Enable / disable sound mods & auto-sync `config.blk` `sound { enable_mod:b=yes }` | **P0** | Automatically enable the game flag when >= 1 sound mod is active, with explicit indicator and one-click toggle |
| **`.bank` conflict detection & priority layering** | **P0** | Detect overlapping `.bank` filenames across enabled packs; allow priority ordering (higher-priority pack wins conflicting `.bank`, or per-pack `.bank` include/exclude toggles) so a crew voice pack and an engine/gun SFX pack coexist cleanly |
| Inspect deployed `sound/mod/` effective file map (which pack provides each `.bank`) | **P1** | Read-only effective resolution drawer for instant conflict verification |
| Game version compatibility badge / stale-bank warning after major War Thunder updates | **P1** | Record the War Thunder version when a sound mod was last verified; show a calm notice banner when the game version advances |
| FMOD `.bank` binary decompiler / audio studio editor | **Drop** | Specialized authoring workflow outside a mod manager's scope |

### 4. Custom Gun Sights (`UserSights/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Import sight `.blk` files or archives into managed library | **P0** | Auto-detect target vehicle folder names (`all_tanks`, specific tank IDs, `matchExpClass` metadata) |
| Organize & deploy sights per vehicle, vehicle class, or universal `all_tanks` | **P0** | Deploy to `<WT_ROOT>/UserSights/<target>/<sight>.blk` cleanly without orphaned files |
| Native 2D GPUI Canvas reticle preview | **P1** | Lightweight Canvas renderer parsing `drawLines`, `drawCircles`, `drawTexts`, and rangefinder ticks from `.blk` |
| Structured `.blk` sight parameter inspector & raw `.blk` quick edit | **P1** | Adjust common parameters (font size, line thickness, crosshair colors) or inspect raw `.blk` in a `SideSheet` |
| Automatic sight-to-vehicle binding templates (`all_tanks` / nation / vehicle class) | **P2** | Quickly deploy one sight preset to multiple vehicles |
| Full visual CAD reticle designer | **Drop** | Specialized niche authoring tool; focus on previewing, parameter tweaking, and deployment |

### 5. Custom Localization (`lang/`)

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Manage `config.blk` `debug { testLocalization:b=yes }` & inspect `<WT_ROOT>/lang/*.csv` base status | **P0** | Guide first-time base CSV generation cleanly and detect stale/missing `lang/` files |
| **Declarative Localization Overlay Compiler** | **P0** | Keep base `lang/*.csv` untouched (snapshotted as base) and apply ordered declarative patch packs (JSON/TOML overlay files or imported community CSV diffs) to produce clean semicolon-delimited UTF-8 CSVs |
| **Kill & Hit Message Quick Editor** | **P0** | Curated form for the most popular battle strings (target destroyed, critical hit, severe damage, aircraft destroyed, assist, hit, ricochet, etc.) backed directly by a managed overlay pack |
| Key-value search & custom entry editor across `menu.csv`, `units.csv`, `units_weaponry.csv`, `hud.csv`, etc. | **P1** | Virtualized table filtering by file, key ID, original text, or overridden text across tens of thousands of rows with zero lag |
| **One-click Post-Update Rebase / Recompile** | **P1** | After a War Thunder patch refreshes base `lang/*.csv`, re-apply all enabled overlays onto the new base and report any removed/changed upstream keys so new vehicles never show raw IDs |
| Import / export shareable overlay packs & diff legacy community full `.csv` packs into clean overlays | **P1** | Convert bulky legacy community `menu.csv` / `units.csv` packs into minimal diffs against the game base so they survive future updates |
| Built-in machine translation API client | **Drop** | External network dependency & quality issues; users import community packs or author overrides directly |

### 6. Settings & Maintenance

| Feature | Decision | Notes and handling |
| :--- | :---: | :--- |
| Game installation paths (auto-detect, multiple profiles, manual override) & managed library path | **P0** | Clear volume indicator (same-volume hardlink vs. cross-volume copy) |
| Deployment strategy preference (`Auto Hardlink/Copy`, `Always Copy`) & `config.blk` backup policy | **P1** | Safe defaults with explicit transparency |
| Appearance (Light / Dark / System, M3 `ColorPicker` seed color, `Compact`/`Standard`/`Comfortable` density) & Language (`zh-CN` / `en-US`) | **P0** | Native `gpui-material` controls |
| Backup & export metadata/overlays (`.zip`), open data/logs/game folders, sanitized diagnostics bundle, About & in-app update check | **P1** | Matches Verve's maintenance ergonomics |

---

<a id="part-2-streamlined-product-and-ui-design"></a>

## Part 2: Streamlined product and UI design (Material 3 Expressive)

### 1. Design philosophy

- **Native Material 3 Expressive via `gpui-material`**:
  - **Expressive spring motion (`MotionScheme::Expressive`)**: Spatial springs for layout/container/shape transitions and critically damped Effects springs for color and opacity; smooth `Collapsible` disclosures, `Button::loading` (`ButtonLoadingStyle::Expressive`), full exit animations on `SideSheet` / `ConfirmDialog` / `ModalDialog`, strict respect for OS Reduced Motion, and `0fps` idle settling.
  - **Tonal surface hierarchy instead of nested 1px borders**: Establish visual hierarchy using M3 tonal surfaces (`Surface`, `SurfaceContainerLowest`..`SurfaceContainerHighest`) with `DynamicVariant::Expressive` (`Spec2025`), paired with segmented containment lists (`ListSection` + `ListVariant::Segmented`, `24dp` outer / `4dp` inner corners) and filled active `gpui-material-symbols` icons.
  - **Strong typographic hierarchy & readability floor**: Use `gpui-material` `TypeRole` (`Display` / `Headline` / `Title` / `Body` / `Label`) with tabular numerals (`tnum`) for counts, disk sizes, and versions; minimum readable font size `>= 12px`.
- **Zero-explanatory-copy principle**:
  - Avoid paragraphs of pale gray tutorial text beneath headers, toggles, or cards. Keep labels direct and verb-first (e.g. `Import Mod`, `Resolve Conflicts`, `Recompile Lang`, `Switch to Vanilla`).
  - Surface status through tonal containers, icon weight, status pills, and progressive disclosure (`Collapsible`, hover tooltips, `SideSheet`).
  - **Clear feedback hierarchy (no modal-on-modal)**:
    - Simple toggles, options, and paths → inline segmented rows (`ListSection`, `SwitchTile`, `ChoiceTile`).
    - Game-running locks, `.bank` conflicts, missing textures, or stale `lang/` base → native `Banner`.
    - Instant confirmations and peripheral errors → bottom `Snackbar`.
    - Mod details, `.blk`/reticle previews, kill-message/CSV editors, conflict resolvers, and import wizards → floating rounded modal `SideSheet` (`SheetPlacement::Floating`).
    - Destructive confirmations (delete from library, restore Vanilla, reset `config.blk`) → `ConfirmDialog`.
    - Empty states → borderless `EmptyView` with `SoftBurst` icon container and a clear primary CTA (plus drag-and-drop hint).
- **Zero fake data**: Every control binds strictly to `wingman-core` domain snapshot slices and `AppCommand` dispatches.

### 2. Information architecture and shell layout (3-item collapsible sidebar)

```mermaid
flowchart LR
    Shell["WT-Wingman Main Window (Minimal TitleBar + Collapsible Sidebar)"]
    Shell --> P1["1. Home"]
    Shell --> P2["2. Manage (Top Pill ButtonGroup: Skins / Sounds / Sights / Localization)"]
    Shell --> P3["3. Settings (Language)"]
```

- **Minimal client-drawn TitleBar**: Displays only the sidebar collapse/expand button, app emblem + name on the left, and native OS window caption buttons on the right (no top-right status pill clutter).
- **Collapsible 3-item sidebar (`Home` / `Manage` / `Settings`)**: Starts expanded (`196px`) with compact top spacing and animates smoothly to a `68px` icon rail with hover tooltips; no bottom version badge clutter.
- **Zero redundant page headlines**: Because the active sidebar destination already indicates the current page, individual pages omit top-left `Headline` titles.
- **Manage page top category switcher**: Uses a centered connected Material 3 `ButtonGroup` (`sliding_indicator(true)`) inside a rounded tonal pill track (`SurfaceContainerHigh`) switching between **Skins**, **Sounds**, **Sights**, and **Localization**, with all items rendered as minimalist 2-column `Card` grids showing only essential file-derivable metadata and a clean switch (no static "Enabled / Disabled" label beside switches; version compatibility expressed through color-coded version pills rather than verbose status text).

### 3. Per-page specifications

1. **Home**:
   - Hero War Thunder card showing client/version, path, and the **Vanilla Mode** switch.
   - 4 clickable category summary cards (**Skins**, **Sounds**, **Sights**, **Localization**) jumping directly to the corresponding Manage tab.
   - Compact `config.blk` flags (`enable_mod`, `testLocalization`) + quick loadout chips and recent sync log card.
2. **Manage**:
   - Centered connected pill `ButtonGroup` switching **Skins / Sounds / Sights / Localization**, paired with `All / Enabled / Disabled` filter chips and an **Import** action.
   - **Skins Cards**: Name, target vehicle ID, disk size, and switch.
   - **Sounds Cards**: Priority rank (`#1`, `#2`, ...) & up/down priority buttons for `.bank` conflict layering, name, author, `.bank` count + size, color-coded version pill (version number only), live conflict banner/chips when overlapping `.bank` files exist, and switch.
   - **Sights Cards**: Name, `.blk` filename, target scope (`all_tanks` or vehicle ID), and switch.
   - **Localization Cards**: Name, target `.csv` pills, color-coded base version pill, overridden entry count, and switch.
3. **Settings**:
   - Segmented `ListSection` containing the **Language** selector (`简体中文` / `English`) with immediate runtime UI switching (additional settings will be introduced only when backed by real `wingman-core` config).
