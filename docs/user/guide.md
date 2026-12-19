# WT-Wingman User Guide

English | [中文](guide.zh.md)

This guide covers planned daily workflows for WT-Wingman. See [Installing WT-Wingman](install.md) for installation details and [FAQ & Troubleshooting](faq.md) for common questions.

<a id="first-run"></a>

## First run & game directory setup

1. Launch WT-Wingman. It automatically scans Steam (`libraryfolders.vdf`) and Gaijin Launcher installations to locate your War Thunder folder (`<WT_ROOT>`).
2. Confirm the detected folder (or pick it manually under **Settings → Game & Library**). You can register multiple clients (such as Live and Dev Server) and switch between them at any time.
3. Choose where WT-Wingman stores its **Managed Library** (ideally on the same NTFS volume as War Thunder for instant zero-copy hardlink deployment).
4. If you already have skins, sound mods, or sights inside `<WT_ROOT>`, WT-Wingman lets you scan and adopt them non-destructively.

<a id="skins"></a>

## Managing User Skins (`UserSkins`)

- Drag and drop `.zip`, `.7z`, `.rar` archives (or folders) downloaded from WT Live anywhere onto the WT-Wingman window, or click **Import** on the **Skins** page.
- WT-Wingman inspects the `.blk` manifest, flattens extra wrapper folders automatically, flags missing texture files, and imports the skin into your managed library.
- Toggle a skin **On** to deploy it to `<WT_ROOT>/UserSkins/`, or **Off** to remove the link cleanly while keeping the files safe in your library.
- Select any skin to preview 2D textures, edit its display name/tags, or reveal its folder in Explorer.

<a id="sounds"></a>

## Managing Sound Mods & Voice Packs (`sound/mod`)

- Import archives containing FMOD `.bank` files on the **Sounds** page.
- Enabling any sound mod automatically offers to set `sound { enable_mod:b=yes }` in `config.blk` (creating `config.blk.wt-wingman.bak` first).
- **Combining voice packs and SFX mods**: When two enabled packs provide the same `.bank` file, WT-Wingman displays a conflict banner. Reorder pack priority (higher wins) or toggle individual `.bank` files inside a pack's detail drawer, then inspect the **Effective Map** to verify which pack provides every deployed `.bank`.

<a id="sights"></a>

## Managing Custom Gun Sights (`UserSights`)

- Import `.blk` sight files or sight archives on the **Sights** page.
- Assign each sight to `all_tanks`, a vehicle class, or specific vehicle IDs.
- Open the detail drawer to view the live 2D reticle preview, adjust common `.blk` parameters, or inspect the raw `.blk` text.

<a id="localization"></a>

## Managing Custom Localization (`lang`)

- Turn on `debug { testLocalization:b=yes }` in **Localization** (or **Overview**) and launch War Thunder once so the game generates its official base `lang/*.csv` files.
- WT-Wingman snapshots those official CSVs as a read-only base and compiles your customization layers on top:
  - **Kill & Hit Messages**: Customize popular combat strings (target destroyed, critical hit, severe damage, assist, etc.) directly from a clean form.
  - **Overlays**: Layer multiple declarative patch packs or convert legacy community full `.csv` packs into clean minimal diffs.
  - **All Entries**: Search and override any key across `menu.csv`, `units.csv`, `units_weaponry.csv`, and `hud.csv`.
- **After a War Thunder major update**: Delete/refresh the game's `lang/` folder so the game generates fresh official CSVs, then click **Refresh Base & Recompile** in WT-Wingman. All your custom strings are re-applied cleanly onto the new game version with zero raw-ID bugs.

<a id="loadouts-and-vanilla"></a>

## Loadouts & Vanilla Mode

- Save named **Loadouts** (e.g. *Historical Realism*, *Anime Crew + Custom Killfeed*) to switch skins, sound packs, sights, and localization overlays together.
- Toggle **Vanilla Mode** on **Overview** to cleanly withdraw all WT-Wingman-managed deployments while keeping your library untouched — ideal for checking whether a game crash after a patch is mod-related.

<a id="files-and-logs"></a>

## Where WT-Wingman keeps its files

- **Installed build**: `%LOCALAPPDATA%\WT-Wingman\WT-Wingman\data` (logs under `logs\`)
- **Portable build**: `<app_dir>\WT-Wingman\data` (logs under `logs\`)
- **`config.blk` backup**: `<WT_ROOT>\config.blk.wt-wingman.bak`
