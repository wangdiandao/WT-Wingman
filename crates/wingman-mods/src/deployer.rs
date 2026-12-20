use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::ConfigSwitches;
use wingman_config::{
    DeployMethod, DeployStrategy, DeployedEntry, DeploymentLedger, HangarRecord, ManagedSurface,
    MissionRecord, ModLibrary, Playset, SightRecord, SightScope,
};
use wingman_game::{ConfigBlkManager, ConfigPatchRequest, GamePaths};
use wingman_loc::{LocOverlay, deploy_modular_overlays, undeploy_modular_overlays};
use wingman_sys::{
    DeployedLinkMethod, LinkStrategy, ProcessChecker, deploy_directory, deploy_file,
    is_directory_junction, remove_directory_junction,
};

use crate::error::ModsError;
use crate::importer::unix_timestamp_secs;
use crate::sound::{SoundConflictGraph, compute_sound_conflicts};

/// Options controlling how a playset (or Vanilla mode) is reconciled against `<WT_ROOT>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileOptions {
    /// Physical deployment strategy (same-volume hardlink/junction vs always verified copy).
    pub strategy: DeployStrategy,
    /// Optional explicit `UserSights` root (e.g. modern `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights`).
    /// When `None`, deploys sights to legacy `<WT_ROOT>/UserSights`.
    pub user_sights_dir: Option<PathBuf>,
    /// Whether to automatically synchronize `sound.enable_mod` and `debug.testLocalization` in
    /// `<WT_ROOT>/config.blk`.
    pub sync_config_blk: bool,
}

impl Default for ReconcileOptions {
    fn default() -> Self {
        Self {
            strategy: DeployStrategy::AutoHardlink,
            user_sights_dir: None,
            sync_config_blk: true,
        }
    }
}

/// Summary report returned after reconciling the game directory to a target playset or Vanilla.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileReport {
    pub active_playset_id: Option<String>,
    pub is_vanilla: bool,
    pub removed_paths: Vec<PathBuf>,
    pub deployed_paths: Vec<PathBuf>,
    pub sound_conflicts: SoundConflictGraph,
    pub config_blk_updated: bool,
    pub config_switches: Option<ConfigSwitches>,
    pub effective_sights_dir: PathBuf,
    pub warnings: Vec<String>,
}

/// Transactionally reconciles `<WT_ROOT>` (and optional modern per-UID `UserSights`) to match
/// `playset` (`None` = **Vanilla / 纯净模式**, `Some(ps)` = active playset).
///
/// Safety guarantees:
/// - Refuses immediately if War Thunder (`aces.exe`, etc.) is running.
/// - Removes ONLY paths tracked in `ledger` (never touches player's unmanaged skins, sights, or
///   official War Thunder files).
/// - Unmounts ONLY WT-Wingman-managed `localization.blk` entries.
/// - Synchronizes `config.blk` (`sound.enable_mod` & `debug.testLocalization`) via
///   [`ConfigBlkManager`] with automatic pre-write backup and read-only refusal.
/// - Updates `ledger` with the exact resulting deployed state.
pub fn reconcile_playset<P: ProcessChecker>(
    playset: Option<&Playset>,
    game_paths: &GamePaths,
    library: &ModLibrary,
    ledger: &mut DeploymentLedger,
    process_checker: &P,
    options: &ReconcileOptions,
) -> Result<ReconcileReport, ModsError> {
    // 1. Refuse if War Thunder is running.
    let running = process_checker.running_war_thunder_processes();
    if !running.is_empty() {
        return Err(ModsError::GameRunning {
            processes: running.into_iter().map(|p| p.name).collect(),
        });
    }

    let now = unix_timestamp_secs();
    let link_strategy = match options.strategy {
        DeployStrategy::AutoHardlink => LinkStrategy::AutoHardlink,
        DeployStrategy::AlwaysCopy => LinkStrategy::AlwaysCopy,
    };
    let effective_sights_dir = options
        .user_sights_dir
        .clone()
        .unwrap_or_else(|| game_paths.user_sights_dir());

    let mut warnings = Vec::new();
    let mut removed_paths = Vec::new();
    let mut deployed_paths = Vec::new();

    // 2. Unmount any previously managed localization.blk entries cleanly first.
    if !ledger.managed_blk_entries.is_empty() && game_paths.localization_blk().is_file() {
        undeploy_modular_overlays(&game_paths.lang_dir(), &ledger.managed_blk_entries)?;
    }

    // 3. Remove all currently ledger-tracked entries safely (ONLY tracked paths!).
    let previous_entries = std::mem::take(&mut ledger.entries);
    for entry in &previous_entries {
        let full_path = resolve_ledger_entry_path(entry, game_paths, &effective_sights_dir)?;
        if remove_managed_path(&full_path, entry.is_dir)? {
            removed_paths.push(entry.relative_path.clone());
        }
        // Prune empty intermediate dirs created by WT-Wingman inside `lang/wt_wingman` or `UserSights/<target>`.
        prune_empty_parents(&full_path, entry.surface, game_paths, &effective_sights_dir);
    }
    ledger.managed_blk_entries.clear();

    // 4. Compute & deploy desired state for the target playset (or zero mods for Vanilla).
    let mut sound_conflicts = SoundConflictGraph::default();
    let mut enabled_overlays: Vec<LocOverlay> = Vec::new();
    let mut desired_hangar_blk: Option<String> = None;

    if let Some(ps) = playset {
        // 4a. Skins -> `<WT_ROOT>/UserSkins/<skin.id>`
        for skin_id in &ps.enabled_skins {
            let Some(skin) = library.get_skin(skin_id) else {
                warnings.push(format!("Skipped missing skin mod in library: {skin_id}"));
                continue;
            };
            if !skin.stored_path.is_dir() {
                warnings.push(format!(
                    "Skin library directory missing on disk: {}",
                    skin.stored_path.display()
                ));
                continue;
            }

            let rel = PathBuf::from("UserSkins").join(&skin.id);
            let dst = game_paths.root().join(&rel);
            ensure_allowed_game_path(game_paths, &dst)?;

            // Never clobber an unmanaged pre-existing player skin folder with the same name.
            if dst.exists() {
                warnings.push(format!(
                    "Skipped skin {} because unmanaged folder already exists at {}",
                    skin.display_name,
                    dst.display()
                ));
                continue;
            }

            let method = deploy_directory(&skin.stored_path, &dst, link_strategy)?;
            ledger.record_entry(DeployedEntry {
                relative_path: rel.clone(),
                surface: ManagedSurface::UserSkins,
                mod_id: skin.id.clone(),
                method: map_deploy_method(method),
                byte_size: skin.byte_size,
                deployed_at: now,
                is_dir: true,
            })?;
            deployed_paths.push(rel);
        }

        // 4b. Sounds -> `<WT_ROOT>/sound/mod/<bank_name>` (deterministic priority conflict resolution)
        sound_conflicts =
            compute_sound_conflicts(&ps.enabled_sounds, library, &ps.disabled_sound_banks);
        for bank in &sound_conflicts.effective_banks {
            if !bank.source_path.is_file() {
                warnings.push(format!(
                    "Sound bank file missing in library: {}",
                    bank.source_path.display()
                ));
                continue;
            }
            let rel = PathBuf::from("sound").join("mod").join(&bank.bank_name);
            let dst = game_paths.root().join(&rel);
            ensure_allowed_game_path(game_paths, &dst)?;

            let method = deploy_file(&bank.source_path, &dst, link_strategy)?;
            let byte_size = fs::metadata(&bank.source_path)
                .map(|m| m.len())
                .unwrap_or(0);
            ledger.record_entry(DeployedEntry {
                relative_path: rel.clone(),
                surface: ManagedSurface::SoundMod,
                mod_id: bank.winner_mod_id.clone(),
                method: map_deploy_method(method),
                byte_size,
                deployed_at: now,
                is_dir: false,
            })?;
            deployed_paths.push(rel);
        }

        // 4c. Sights -> `<effective_sights_dir>/<target>/<file>.blk`
        let mut deployed_sight_rel_set: BTreeSet<String> = BTreeSet::new();
        for sight_id in &ps.enabled_sights {
            let Some(sight) = library.get_sight(sight_id) else {
                warnings.push(format!("Skipped missing sight mod in library: {sight_id}"));
                continue;
            };
            deploy_sight_record(
                sight,
                &effective_sights_dir,
                link_strategy,
                now,
                ledger,
                &mut deployed_paths,
                &mut deployed_sight_rel_set,
                &mut warnings,
            )?;
        }

        // 4d. Localization overlays -> native `localization.blk` mounting via `wingman-loc`
        for loc_id in &ps.enabled_locs {
            let Some(loc_rec) = library.get_loc(loc_id) else {
                warnings.push(format!("Skipped missing loc mod in library: {loc_id}"));
                continue;
            };
            let overlay_json = if loc_rec.stored_path.is_dir() {
                loc_rec.stored_path.join("overlay.json")
            } else {
                loc_rec.stored_path.clone()
            };
            if !overlay_json.is_file() {
                warnings.push(format!(
                    "Localization overlay JSON missing: {}",
                    overlay_json.display()
                ));
                continue;
            }
            enabled_overlays.push(LocOverlay::load_json(&overlay_json)?);
        }

        if !enabled_overlays.is_empty() {
            if game_paths.localization_blk().is_file() {
                let loc_report =
                    deploy_modular_overlays(&game_paths.lang_dir(), &enabled_overlays, &[])?;
                for rel in &loc_report.written_relative_paths {
                    let full = game_paths.root().join(rel);
                    let byte_size = fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
                    ledger.record_entry(DeployedEntry {
                        relative_path: rel.clone(),
                        surface: ManagedSurface::Lang,
                        mod_id: "localization".to_string(),
                        method: DeployMethod::Compiled,
                        byte_size,
                        deployed_at: now,
                        is_dir: false,
                    })?;
                    deployed_paths.push(rel.clone());
                }
                ledger.set_managed_blk_entries(loc_report.mounted_blk_entries);
            } else {
                warnings.push(
                    "lang/localization.blk not found yet; enabled debug.testLocalization in config.blk so War Thunder generates lang/ on next launch.".to_string(),
                );
            }
        }

        // 4e. Custom Hangar (single-active) -> `<WT_ROOT>/<entry_blk>`, optional `<mission_blk>`,
        //     and optional `content/...` assets + `config.blk` `hangarBlk:t="<entry_blk>"`.
        if let Some(hangar_id) = &ps.enabled_hangar {
            if let Some(hangar) = library.get_hangar(hangar_id) {
                desired_hangar_blk = deploy_hangar_record(
                    hangar,
                    game_paths,
                    link_strategy,
                    now,
                    ledger,
                    &mut deployed_paths,
                    &mut warnings,
                )?;
            } else {
                warnings.push(format!(
                    "Skipped missing hangar mod in library: {hangar_id}"
                ));
            }
        }

        // 4f. Custom Missions / Test Drives (multi-select) -> `<WT_ROOT>/UserMissions/<mission.id>/...`
        //     (+ optional `<WT_ROOT>/content/...` assets).
        for mission_id in &ps.enabled_missions {
            if let Some(mission) = library.get_mission(mission_id) {
                deploy_mission_record(
                    mission,
                    game_paths,
                    link_strategy,
                    now,
                    ledger,
                    &mut deployed_paths,
                    &mut warnings,
                )?;
            } else {
                warnings.push(format!(
                    "Skipped missing mission mod in library: {mission_id}"
                ));
            }
        }
    }

    // 5. Synchronize `config.blk` flags safely (with backup & read-only guard).
    let mut config_blk_updated = false;
    let mut config_switches = None;

    if options.sync_config_blk && game_paths.config_blk().is_file() {
        let mgr = ConfigBlkManager::with_process_checker(
            game_paths.root(),
            BorrowedProcessChecker(process_checker),
        );
        let outcome = mgr.apply_patch(&ConfigPatchRequest {
            enable_sound_mod: Some(!sound_conflicts.effective_banks.is_empty()),
            test_localization: Some(!enabled_overlays.is_empty()),
            hangar_blk: Some(desired_hangar_blk),
        })?;
        config_blk_updated = outcome.changed;
        config_switches = Some(outcome.switches);
    }

    // 6. Update ledger metadata.
    ledger.game_dir = Some(game_paths.root().to_path_buf());
    ledger.active_playset_id = playset.map(|p| p.id.clone());

    Ok(ReconcileReport {
        active_playset_id: ledger.active_playset_id.clone(),
        is_vanilla: playset.is_none(),
        removed_paths,
        deployed_paths,
        sound_conflicts,
        config_blk_updated,
        config_switches,
        effective_sights_dir,
        warnings,
    })
}

#[allow(clippy::too_many_arguments)]
fn deploy_sight_record(
    sight: &SightRecord,
    effective_sights_dir: &Path,
    link_strategy: LinkStrategy,
    now: u64,
    ledger: &mut DeploymentLedger,
    deployed_paths: &mut Vec<PathBuf>,
    seen_lower: &mut BTreeSet<String>,
    warnings: &mut Vec<String>,
) -> Result<(), ModsError> {
    if !sight.stored_path.is_dir() {
        warnings.push(format!(
            "Sight library directory missing on disk: {}",
            sight.stored_path.display()
        ));
        return Ok(());
    }

    // Collect all `.blk` files under `sight.stored_path`.
    let mut blk_paths = Vec::new();
    collect_blk_files_recursive(&sight.stored_path, &mut blk_paths)?;

    let has_subdir_layout = blk_paths.iter().any(|p| {
        p.strip_prefix(&sight.stored_path)
            .ok()
            .is_some_and(|rel| rel.components().count() >= 2)
    });

    if has_subdir_layout {
        // Structured pack (e.g. `#2035`, `#7706`): preserve `<target>/<file>.blk` subdirs!
        for src in blk_paths {
            let Ok(sub_rel) = src.strip_prefix(&sight.stored_path) else {
                continue;
            };
            let ledger_rel = PathBuf::from("UserSights").join(sub_rel);
            let key = ledger_rel.to_string_lossy().to_ascii_lowercase();
            if !seen_lower.insert(key) {
                continue;
            }
            let dst = effective_sights_dir.join(sub_rel);
            let method = deploy_file(&src, &dst, link_strategy)?;
            let byte_size = fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
            ledger.record_entry(DeployedEntry {
                relative_path: ledger_rel.clone(),
                surface: ManagedSurface::UserSights,
                mod_id: sight.id.clone(),
                method: map_deploy_method(method),
                byte_size,
                deployed_at: now,
                is_dir: false,
            })?;
            deployed_paths.push(ledger_rel);
        }
    } else {
        // Bare `.blk` file(s): deploy into `all_tanks/` or each vehicle target in `sight.scope`.
        let targets: Vec<String> = match &sight.scope {
            SightScope::AllTanks => vec!["all_tanks".to_string()],
            SightScope::Vehicles(vs) if vs.is_empty() => vec!["all_tanks".to_string()],
            SightScope::Vehicles(vs) => vs.clone(),
        };

        for target in targets {
            for src in &blk_paths {
                let Some(fname) = src.file_name() else {
                    continue;
                };
                let sub_rel = PathBuf::from(&target).join(fname);
                let ledger_rel = PathBuf::from("UserSights").join(&sub_rel);
                let key = ledger_rel.to_string_lossy().to_ascii_lowercase();
                if !seen_lower.insert(key) {
                    continue;
                }
                let dst = effective_sights_dir.join(&sub_rel);
                let method = deploy_file(src, &dst, link_strategy)?;
                let byte_size = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
                ledger.record_entry(DeployedEntry {
                    relative_path: ledger_rel.clone(),
                    surface: ManagedSurface::UserSights,
                    mod_id: sight.id.clone(),
                    method: map_deploy_method(method),
                    byte_size,
                    deployed_at: now,
                    is_dir: false,
                })?;
                deployed_paths.push(ledger_rel);
            }
        }
    }

    Ok(())
}

fn collect_blk_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ModsError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| ModsError::io(dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_blk_files_recursive(&path, out)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("blk"))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn collect_all_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ModsError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| ModsError::io(dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_all_files_recursive(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn deploy_hangar_record(
    hangar: &HangarRecord,
    game_paths: &GamePaths,
    link_strategy: LinkStrategy,
    now: u64,
    ledger: &mut DeploymentLedger,
    deployed_paths: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<Option<String>, ModsError> {
    if !hangar.stored_path.is_dir() {
        warnings.push(format!(
            "Hangar library directory missing on disk: {}",
            hangar.stored_path.display()
        ));
        return Ok(None);
    }
    if !hangar.stored_path.join(&hangar.entry_blk).is_file() {
        warnings.push(format!(
            "Hangar entry BLK missing in library: {}",
            hangar.stored_path.join(&hangar.entry_blk).display()
        ));
        return Ok(None);
    }

    let mut files = Vec::new();
    collect_all_files_recursive(&hangar.stored_path, &mut files)?;

    // Validate all target paths & refuse to clobber any pre-existing untracked files cleanly.
    let mut planned: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::with_capacity(files.len());
    for src in files {
        let Ok(rel) = src.strip_prefix(&hangar.stored_path) else {
            continue;
        };
        let rel_buf = rel.to_path_buf();
        let dst = game_paths.root().join(&rel_buf);
        ensure_allowed_game_path(game_paths, &dst)?;
        if dst.exists() {
            warnings.push(format!(
                "Skipped hangar {} because an unmanaged file already exists at {}",
                hangar.display_name,
                dst.display()
            ));
            return Ok(None);
        }
        planned.push((src, rel_buf, dst));
    }

    for (src, rel, dst) in planned {
        let method = deploy_file(&src, &dst, link_strategy)?;
        let byte_size = fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
        ledger.record_entry(DeployedEntry {
            relative_path: rel.clone(),
            surface: ManagedSurface::Hangar,
            mod_id: hangar.id.clone(),
            method: map_deploy_method(method),
            byte_size,
            deployed_at: now,
            is_dir: false,
        })?;
        deployed_paths.push(rel);
    }

    Ok(Some(hangar.entry_blk.clone()))
}

fn deploy_mission_record(
    mission: &MissionRecord,
    game_paths: &GamePaths,
    link_strategy: LinkStrategy,
    now: u64,
    ledger: &mut DeploymentLedger,
    deployed_paths: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<(), ModsError> {
    if !mission.stored_path.is_dir() {
        warnings.push(format!(
            "Mission library directory missing on disk: {}",
            mission.stored_path.display()
        ));
        return Ok(());
    }

    let mut files = Vec::new();
    collect_all_files_recursive(&mission.stored_path, &mut files)?;

    for src in files {
        let Ok(sub_rel) = src.strip_prefix(&mission.stored_path) else {
            continue;
        };
        let is_content_asset = sub_rel.components().next().is_some_and(|c| {
            c.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case("content")
        });

        let wt_rel = if is_content_asset {
            sub_rel.to_path_buf()
        } else {
            PathBuf::from("UserMissions")
                .join(&mission.id)
                .join(sub_rel)
        };
        let dst = game_paths.root().join(&wt_rel);
        ensure_allowed_game_path(game_paths, &dst)?;

        if dst.exists() {
            warnings.push(format!(
                "Skipped mission file {} because an unmanaged file already exists at {}",
                wt_rel.display(),
                dst.display()
            ));
            continue;
        }

        let method = deploy_file(&src, &dst, link_strategy)?;
        let byte_size = fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
        ledger.record_entry(DeployedEntry {
            relative_path: wt_rel.clone(),
            surface: ManagedSurface::UserMissions,
            mod_id: mission.id.clone(),
            method: map_deploy_method(method),
            byte_size,
            deployed_at: now,
            is_dir: false,
        })?;
        deployed_paths.push(wt_rel);
    }

    Ok(())
}

fn resolve_ledger_entry_path(
    entry: &DeployedEntry,
    game_paths: &GamePaths,
    effective_sights_dir: &Path,
) -> Result<PathBuf, ModsError> {
    if entry.surface == ManagedSurface::UserSights {
        // Strip leading `UserSights` segment and resolve under `effective_sights_dir`.
        let mut comps = entry.relative_path.components();
        let rest = match comps.next() {
            Some(Component::Normal(first))
                if first.to_string_lossy().eq_ignore_ascii_case("UserSights") =>
            {
                comps.as_path()
            }
            _ => entry.relative_path.as_path(),
        };
        let full = effective_sights_dir.join(rest);
        if !full.starts_with(effective_sights_dir) {
            return Err(ModsError::UnsafeTargetPath(full));
        }
        return Ok(full);
    }

    let full = game_paths.root().join(&entry.relative_path);
    ensure_allowed_game_path(game_paths, &full)?;
    Ok(full)
}

fn ensure_allowed_game_path(game_paths: &GamePaths, path: &Path) -> Result<(), ModsError> {
    if !game_paths.is_within_allowed_surface(path) {
        return Err(ModsError::UnsafeTargetPath(path.to_path_buf()));
    }
    Ok(())
}

fn remove_managed_path(path: &Path, is_dir: bool) -> Result<bool, ModsError> {
    if is_directory_junction(path) {
        remove_directory_junction(path)?;
        return Ok(true);
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(false);
    };
    if is_dir || meta.is_dir() {
        fs::remove_dir_all(path).map_err(|e| ModsError::io(path, e))?;
    } else {
        fs::remove_file(path).map_err(|e| ModsError::io(path, e))?;
    }
    Ok(true)
}

fn prune_empty_parents(
    removed_file: &Path,
    surface: ManagedSurface,
    game_paths: &GamePaths,
    effective_sights_dir: &Path,
) {
    let stop_root = match surface {
        ManagedSurface::UserSkins => game_paths.user_skins_dir(),
        ManagedSurface::SoundMod => game_paths.sound_mod_dir(),
        ManagedSurface::UserSights => effective_sights_dir.to_path_buf(),
        ManagedSurface::Lang => game_paths.lang_dir(),
        ManagedSurface::Hangar => {
            let content_dir = game_paths.content_dir();
            if removed_file.starts_with(&content_dir) {
                content_dir
            } else {
                game_paths.root().to_path_buf()
            }
        }
        ManagedSurface::UserMissions => {
            let content_dir = game_paths.content_dir();
            if removed_file.starts_with(&content_dir) {
                content_dir
            } else {
                game_paths.user_missions_dir()
            }
        }
    };

    let mut cur = removed_file.parent();
    while let Some(dir) = cur {
        if dir == stop_root || !dir.starts_with(&stop_root) {
            break;
        }
        match fs::remove_dir(dir) {
            Ok(()) => cur = dir.parent(),
            Err(_) => break,
        }
    }
}

const fn map_deploy_method(method: DeployedLinkMethod) -> DeployMethod {
    match method {
        DeployedLinkMethod::Hardlink => DeployMethod::Hardlink,
        DeployedLinkMethod::DirectoryJunction => DeployMethod::Junction,
        DeployedLinkMethod::VerifiedCopy => DeployMethod::Copy,
    }
}

struct BorrowedProcessChecker<'a, P: ProcessChecker>(&'a P);

impl<P: ProcessChecker> ProcessChecker for BorrowedProcessChecker<'_, P> {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<wingman_sys::RunningProcess> {
        self.0.running_processes_matching(names)
    }

    fn running_war_thunder_processes(&self) -> Vec<wingman_sys::RunningProcess> {
        self.0.running_war_thunder_processes()
    }
}
