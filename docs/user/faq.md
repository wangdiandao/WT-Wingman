# FAQ and troubleshooting

English | [中文](faq.zh.md)

<a id="anti-cheat"></a>

## Is WT-Wingman safe with Easy Anti-Cheat / BattlEye?

Yes. WT-Wingman strictly uses War Thunder's official file-level customization features (`UserSkins/`, `sound/mod/`, `UserSights/`, `lang/`, and documented `config.blk` options `sound.enable_mod` and `debug.testLocalization`). It runs as a normal user process, never reads game memory, never injects DLLs or overlays, and never modifies game executables or anti-cheat files.

<a id="game-running"></a>

## Why does WT-Wingman block changes while War Thunder is running?

When `aces.exe` is running, War Thunder actively locks loaded `.bank` sound files and overwrites `config.blk` when exiting. Blocking deployments while the game is open prevents file-lock errors and ensures your `config.blk` flags are not silently reverted on exit. Close War Thunder first, apply your changes, and then relaunch.

<a id="config-blk-readonly"></a>

## `config.blk` is marked read-only

Some players mark `config.blk` read-only to prevent the launcher from resetting graphics tweaks. WT-Wingman never silently strips your read-only flag; instead it alerts you and lets you confirm whether to temporarily unlock, patch cleanly (with a `config.blk.wt-wingman.bak` backup), and optionally restore read-only afterwards.

<a id="sound-conflicts"></a>

## Two sound mods conflict or silence each other

War Thunder loads all `.bank` files from a single flat `sound/mod/` directory, so two packs containing the same `.bank` name (for example `crew_dialogs_ground_zh.bank`) cannot both occupy that filename. Open **Sounds**, review the conflict banner, reorder pack priority (higher pack wins), or disable conflicting individual `.bank` files in the lower-priority pack.

<a id="sound-crash-after-patch"></a>

## War Thunder crashes or has no audio after a major update

Major War Thunder updates occasionally upgrade the FMOD audio engine, making older `.bank` sound mods incompatible until their authors rebuild them. Switch **Vanilla Mode** on in **Overview** (or disable sound mods in **Sounds**) to restore clean audio immediately while waiting for updated packs.

<a id="raw-localization-keys"></a>

## New vehicles or menus show raw localization keys (e.g. `us_m1a2_...`) after a patch

This happens whenever an outdated full `lang/*.csv` file from an earlier game version overrides the new patch's strings. In WT-Wingman's **Localization** page, refresh the game-generated base `lang/` files and click **Refresh Base & Recompile**. Because WT-Wingman applies declarative overlays on top of the latest base CSVs, all new game strings remain intact.

<a id="logs"></a>

## Where are logs and diagnostics stored?

- Installed build: `%LOCALAPPDATA%\WT-Wingman\WT-Wingman\data\logs`
- Portable build: `<app_dir>\WT-Wingman\data\logs`

When reporting an issue, use **Settings → Data & Maintenance** to export a sanitized diagnostic bundle.
