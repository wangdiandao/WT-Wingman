use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use wingman_blk::ConfigSwitches;
use wingman_config::{
    DeployMethod, DeployStrategy, DeployedEntry, DeploymentLedger, HangarRecord, ManagedSurface,
    MissionRecord, ModLibrary, Playset, SightRecord, SightScope,
};
use wingman_game::{ConfigBlkManager, ConfigPatchRequest, GamePaths};
use wingman_loc::{LocOverlay, LocWorkspace, deploy_modular_overlays, undeploy_modular_overlays};
use wingman_sys::{
    DeployedLinkMethod, LinkStrategy, ProcessChecker, RunningProcess,
    deploy_directory_with_volume_hint, deploy_file_in_existing_dir, is_directory_junction,
    is_same_volume, remove_directory_junction,
};

use crate::error::ModsError;
use crate::importer::unix_timestamp_secs;
use crate::sound::{SoundConflictGraph, compute_sound_conflicts};

/// Minimum number of file deployment tasks before spawning a bounded worker pool.
const PARALLEL_DEPLOY_THRESHOLD: usize = 32;
/// Maximum number of concurrent worker threads for cross-volume batch deployment.
const MAX_DEPLOY_THREADS: usize = 8;

/// Options controlling how a playset (or Vanilla mode) is reconciled against `<WT_ROOT>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileOptions {
    /// Physical deployment strategy (same-volume hardlink/junction vs always copy).
    pub strategy: DeployStrategy,
    /// Optional explicit `UserSights` root (e.g. modern `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights`).
    /// When `None`, deploys sights to legacy `<WT_ROOT>/UserSights`.
    pub user_sights_dir: Option<PathBuf>,
    /// Whether to automatically synchronize `sound.enable_mod`, `debug.testLocalization`, and
    /// `hangarBlk` in `<WT_ROOT>/config.blk`.
    pub sync_config_blk: bool,
    /// Optional directory containing per-playset direct CSV localization workspaces
    /// (`<data_root>/library/loc_workspaces`). When set and a playset workspace exists with
    /// overrides, it is compiled to pure Paradigm A CSVs (stripping all origin metadata) and
    /// mounted via `localization.blk`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_workspaces_dir: Option<PathBuf>,
}

impl Default for ReconcileOptions {
    fn default() -> Self {
        Self {
            strategy: DeployStrategy::AutoHardlink,
            user_sights_dir: None,
            sync_config_blk: true,
            loc_workspaces_dir: None,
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
    /// Previously deployed managed paths verified unchanged and kept in place without deletion
    /// or re-copying.
    #[serde(default)]
    pub kept_paths: Vec<PathBuf>,
    pub sound_conflicts: SoundConflictGraph,
    pub config_blk_updated: bool,
    pub config_switches: Option<ConfigSwitches>,
    pub effective_sights_dir: PathBuf,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
struct DesiredEntry {
    relative_path: PathBuf,
    dst_path: PathBuf,
    src_path: PathBuf,
    surface: ManagedSurface,
    mod_id: String,
    is_dir: bool,
    src_len: u64,
    src_mtime_secs: Option<u64>,
}

#[derive(Debug, Clone)]
struct DesiredLocOverlay {
    mod_id: String,
    json_path: PathBuf,
    fingerprint: String,
    is_workspace: bool,
}

/// Transactionally reconciles `<WT_ROOT>` (and optional modern per-UID `UserSights`) to match
/// `playset` (`None` = **Vanilla / 纯净模式**, `Some(ps)` = active playset) using diff-based
/// fast reconciliation.
///
/// Performance & safety guarantees:
/// - Refuses immediately if War Thunder (`aces.exe`, etc.) is running.
/// - Computes the full desired deployment plan FIRST before touching disk.
/// - **Keeps unchanged managed entries in place** (zero delete, zero copy) whenever destination
///   exists and matches `mod_id`, `source_path`, `byte_size`, `source_mtime_secs`, and strategy.
/// - Removes ONLY stale or changed entries tracked in `ledger` (never touches player's unmanaged
///   skins, sights, missions, hangars, or official War Thunder files).
/// - Deploys ONLY new or changed entries, using instant same-volume hardlinks/junctions or fast
///   `std::fs::copy` + byte-length verification (with bounded multi-threaded parallelism on large
///   batches like multi-thousand-file sight packs).
/// - Skips `localization.blk` / `lang/` rebuilds when enabled localization overlays are unchanged.
/// - Skips `config.blk` backup and rewrite when `enable_mod`, `testLocalization`, and `hangarBlk`
///   already match the desired state.
pub fn reconcile_playset<P: ProcessChecker>(
    playset: Option<&Playset>,
    game_paths: &GamePaths,
    library: &ModLibrary,
    ledger: &mut DeploymentLedger,
    process_checker: &P,
    options: &ReconcileOptions,
) -> Result<ReconcileReport, ModsError> {
    // 1. Refuse if War Thunder is running (single OS process check for the whole reconcile).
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

    let same_game_dir = ledger.game_dir.as_deref() == Some(game_paths.root());
    let same_sights_dir = ledger
        .user_sights_dir
        .as_deref()
        .is_none_or(|prev| prev == effective_sights_dir.as_path());
    let old_sights_dir = ledger
        .user_sights_dir
        .clone()
        .unwrap_or_else(|| effective_sights_dir.clone());

    let mut warnings = Vec::new();
    let mut removed_paths = Vec::new();
    let mut deployed_paths = Vec::new();
    let mut kept_paths = Vec::new();

    // 2. Partition previous ledger entries into non-Lang vs Lang for clean diffing.
    let previous_entries = std::mem::take(&mut ledger.entries);
    let previous_managed_blk = std::mem::take(&mut ledger.managed_blk_entries);
    let previous_loc_mod_ids = std::mem::take(&mut ledger.managed_loc_mod_ids);
    let previous_loc_fingerprints = std::mem::take(&mut ledger.managed_loc_fingerprints);

    let mut existing_non_lang: BTreeMap<String, DeployedEntry> = BTreeMap::new();
    let mut existing_lang: Vec<DeployedEntry> = Vec::new();
    for entry in previous_entries {
        if entry.surface == ManagedSurface::Lang {
            existing_lang.push(entry);
        } else {
            existing_non_lang.insert(normalize_rel_key(&entry.relative_path), entry);
        }
    }

    // 3. Plan the full desired deployment state before mutating disk.
    let mut desired_map: BTreeMap<String, DesiredEntry> = BTreeMap::new();
    let mut sound_conflicts = SoundConflictGraph::default();
    let mut desired_locs: Vec<DesiredLocOverlay> = Vec::new();
    let mut desired_hangar_blk: Option<String> = None;

    if let Some(ps) = playset {
        // 3a. Skins -> `<WT_ROOT>/UserSkins/<skin.id>`
        for skin_id in &ps.enabled_skins {
            let Some(skin) = library.get_skin(skin_id) else {
                warnings.push(format!("Skipped missing skin mod in library: {skin_id}"));
                continue;
            };
            let Ok(meta) = fs::metadata(&skin.stored_path) else {
                warnings.push(format!(
                    "Skin library directory missing on disk: {}",
                    skin.stored_path.display()
                ));
                continue;
            };
            if !meta.is_dir() {
                warnings.push(format!(
                    "Skin library directory missing on disk: {}",
                    skin.stored_path.display()
                ));
                continue;
            }

            let rel = PathBuf::from("UserSkins").join(skin.effective_deploy_folder());
            let dst = game_paths.root().join(&rel);
            ensure_allowed_game_path(game_paths, &dst)?;
            let key = normalize_rel_key(&rel);

            // Never clobber an unmanaged pre-existing player skin folder with the same name.
            if !existing_non_lang.contains_key(&key)
                && (dst.exists() || dst.symlink_metadata().is_ok())
            {
                warnings.push(format!(
                    "Skipped skin {} because unmanaged folder already exists at {}",
                    skin.display_name,
                    dst.display()
                ));
                continue;
            }

            desired_map.insert(
                key,
                DesiredEntry {
                    relative_path: rel,
                    dst_path: dst,
                    src_path: skin.stored_path.clone(),
                    surface: ManagedSurface::UserSkins,
                    mod_id: skin.id.clone(),
                    is_dir: true,
                    src_len: skin.byte_size,
                    src_mtime_secs: metadata_mtime_secs(&meta),
                },
            );
        }

        // 3b. Sounds -> `<WT_ROOT>/sound/mod/<bank_name>` (deterministic priority conflict resolution)
        sound_conflicts =
            compute_sound_conflicts(&ps.enabled_sounds, library, &ps.disabled_sound_banks);
        for bank in &sound_conflicts.effective_banks {
            let Ok(meta) = fs::metadata(&bank.source_path) else {
                warnings.push(format!(
                    "Sound bank file missing in library: {}",
                    bank.source_path.display()
                ));
                continue;
            };
            if !meta.is_file() {
                warnings.push(format!(
                    "Sound bank file missing in library: {}",
                    bank.source_path.display()
                ));
                continue;
            }

            let rel = PathBuf::from("sound").join("mod").join(&bank.bank_name);
            let dst = game_paths.root().join(&rel);
            ensure_allowed_game_path(game_paths, &dst)?;
            let key = normalize_rel_key(&rel);

            desired_map.insert(
                key,
                DesiredEntry {
                    relative_path: rel,
                    dst_path: dst,
                    src_path: bank.source_path.clone(),
                    surface: ManagedSurface::SoundMod,
                    mod_id: bank.winner_mod_id.clone(),
                    is_dir: false,
                    src_len: meta.len(),
                    src_mtime_secs: metadata_mtime_secs(&meta),
                },
            );
        }

        // 3c. Sights -> `<effective_sights_dir>/<target>/<file>.blk`
        for sight_id in &ps.enabled_sights {
            let Some(sight) = library.get_sight(sight_id) else {
                warnings.push(format!("Skipped missing sight mod in library: {sight_id}"));
                continue;
            };
            plan_sight_record(
                sight,
                &effective_sights_dir,
                &mut desired_map,
                &mut warnings,
            )?;
        }

        // 3d. Localization workspace (preferred) and legacy overlays
        let mut workspace_loaded = false;
        if let Some(ws_dir) = &options.loc_workspaces_dir {
            let ws_path = loc_workspace_path(ws_dir, &ps.id);
            if let Ok(meta) = fs::metadata(&ws_path)
                && meta.is_file()
            {
                match LocWorkspace::load_or_default(&ws_path, &ps.id) {
                    Ok(ws) => {
                        workspace_loaded = true;
                        if !ws.is_empty() {
                            let mtime = metadata_mtime_secs(&meta).unwrap_or(0);
                            let fingerprint = format!("ws:{}:{}:{}", ps.id, meta.len(), mtime);
                            desired_locs.push(DesiredLocOverlay {
                                mod_id: format!("ws_{}", ps.id),
                                json_path: ws_path,
                                fingerprint,
                                is_workspace: true,
                            });
                        }
                    }
                    Err(err) => {
                        warnings.push(format!(
                            "Failed to read localization workspace {}: {err}",
                            ws_path.display()
                        ));
                    }
                }
            }
        }

        if !workspace_loaded {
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
                let Ok(meta) = fs::metadata(&overlay_json) else {
                    warnings.push(format!(
                        "Localization overlay JSON missing: {}",
                        overlay_json.display()
                    ));
                    continue;
                };
                if !meta.is_file() {
                    warnings.push(format!(
                        "Localization overlay JSON missing: {}",
                        overlay_json.display()
                    ));
                    continue;
                }
                let mtime = metadata_mtime_secs(&meta).unwrap_or(0);
                let fingerprint = format!("{}:{}:{}", loc_rec.id, meta.len(), mtime);
                desired_locs.push(DesiredLocOverlay {
                    mod_id: loc_rec.id.clone(),
                    json_path: overlay_json,
                    fingerprint,
                    is_workspace: false,
                });
            }
        }

        // 3e. Custom Hangar (single-active)
        if let Some(hangar_id) = &ps.enabled_hangar {
            if let Some(hangar) = library.get_hangar(hangar_id) {
                desired_hangar_blk = plan_hangar_record(
                    hangar,
                    game_paths,
                    &existing_non_lang,
                    &mut desired_map,
                    &mut warnings,
                )?;
            } else {
                warnings.push(format!(
                    "Skipped missing hangar mod in library: {hangar_id}"
                ));
            }
        }

        // 3f. Custom Missions / Test Drives (multi-select)
        for mission_id in &ps.enabled_missions {
            if let Some(mission) = library.get_mission(mission_id) {
                plan_mission_record(
                    mission,
                    game_paths,
                    &existing_non_lang,
                    &mut desired_map,
                    &mut warnings,
                )?;
            } else {
                warnings.push(format!(
                    "Skipped missing mission mod in library: {mission_id}"
                ));
            }
        }
    }

    // 4. Diff `existing_non_lang` vs `desired_map`: keep unchanged, remove stale, deploy delta.
    let mut kept_keys: BTreeSet<String> = BTreeSet::new();
    let mut final_entries: Vec<DeployedEntry> =
        Vec::with_capacity(desired_map.len() + existing_lang.len());
    let mut to_deploy_dirs: Vec<DesiredEntry> = Vec::new();
    let mut to_deploy_files: Vec<DesiredEntry> = Vec::new();

    for (key, desired) in desired_map {
        if let Some(existing) = existing_non_lang.get(&key)
            && can_keep_entry(
                existing,
                &desired,
                options.strategy,
                same_game_dir,
                same_sights_dir,
            )
        {
            kept_keys.insert(key);
            kept_paths.push(existing.relative_path.clone());
            final_entries.push(existing.clone());
        } else if desired.is_dir {
            to_deploy_dirs.push(desired);
        } else {
            to_deploy_files.push(desired);
        }
    }

    // 5. Remove ONLY stale or changed non-Lang entries.
    let mut prune_candidates: BTreeSet<(PathBuf, ManagedSurface)> = BTreeSet::new();
    for (key, entry) in existing_non_lang {
        if kept_keys.contains(&key) {
            continue;
        }
        let remove_sights_root = if entry.surface == ManagedSurface::UserSights {
            &old_sights_dir
        } else {
            &effective_sights_dir
        };
        let full_path = resolve_ledger_entry_path(&entry, game_paths, remove_sights_root)?;
        if remove_managed_path(&full_path, entry.is_dir)? {
            removed_paths.push(entry.relative_path.clone());
        }
        if let Some(parent) = full_path.parent() {
            prune_candidates.insert((parent.to_path_buf(), entry.surface));
        }
    }
    prune_empty_parents_batch(&prune_candidates, game_paths, &old_sights_dir);

    // 6. Deploy ONLY new / changed non-Lang entries.
    // Cache `is_same_volume` per `(mod_id, is_sights_surface)` so multi-thousand-file packs
    // perform at most ONE Win32 volume query per mod instead of thousands!
    let mut volume_cache: HashMap<(String, bool), bool> = HashMap::new();
    let mut resolve_same_volume =
        |mod_id: &str, src_path: &Path, surface: ManagedSurface| -> bool {
            if link_strategy == LinkStrategy::AlwaysCopy {
                return false;
            }
            let is_sights = surface == ManagedSurface::UserSights;
            let cache_key = (mod_id.to_string(), is_sights);
            if let Some(&cached) = volume_cache.get(&cache_key) {
                return cached;
            }
            let dst_anchor = if is_sights {
                effective_sights_dir.as_path()
            } else {
                game_paths.root()
            };
            let same = is_same_volume(src_path, dst_anchor).unwrap_or(false);
            volume_cache.insert(cache_key, same);
            same
        };

    // 6a. Deploy directory entries (skins -> same-volume junction or fast cross-volume copy).
    for task in to_deploy_dirs {
        let same_vol = resolve_same_volume(&task.mod_id, &task.src_path, task.surface);
        let method = deploy_directory_with_volume_hint(
            &task.src_path,
            &task.dst_path,
            link_strategy,
            same_vol,
        )?;
        deployed_paths.push(task.relative_path.clone());
        final_entries.push(DeployedEntry {
            relative_path: task.relative_path,
            surface: task.surface,
            mod_id: task.mod_id,
            method: map_deploy_method(method),
            byte_size: task.src_len,
            deployed_at: now,
            is_dir: true,
            source_path: Some(task.src_path),
            source_mtime_secs: task.src_mtime_secs,
        });
    }

    // 6b. Deploy file entries (pre-create unique parent dirs once + bounded parallel threads for large batches).
    if !to_deploy_files.is_empty() {
        let mut unique_parents: BTreeSet<&Path> = BTreeSet::new();
        for task in &to_deploy_files {
            if let Some(parent) = task.dst_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                unique_parents.insert(parent);
            }
        }
        for parent in unique_parents {
            fs::create_dir_all(parent).map_err(|e| ModsError::io(parent, e))?;
        }

        let same_vol_flags: Vec<bool> = to_deploy_files
            .iter()
            .map(|task| resolve_same_volume(&task.mod_id, &task.src_path, task.surface))
            .collect();

        let deployed_methods =
            deploy_files_batch(&to_deploy_files, &same_vol_flags, link_strategy)?;

        for (task, method) in to_deploy_files.into_iter().zip(deployed_methods) {
            deployed_paths.push(task.relative_path.clone());
            final_entries.push(DeployedEntry {
                relative_path: task.relative_path,
                surface: task.surface,
                mod_id: task.mod_id,
                method: map_deploy_method(method),
                byte_size: task.src_len,
                deployed_at: now,
                is_dir: false,
                source_path: Some(task.src_path),
                source_mtime_secs: task.src_mtime_secs,
            });
        }
    }

    // 7. Diff-based Localization overlay handling (skip rebuild when unchanged!).
    let desired_loc_ids: Vec<String> = desired_locs.iter().map(|l| l.mod_id.clone()).collect();
    let desired_loc_fingerprints: Vec<String> =
        desired_locs.iter().map(|l| l.fingerprint.clone()).collect();

    let loc_unchanged = can_keep_localization(
        same_game_dir,
        game_paths,
        &desired_loc_ids,
        &desired_loc_fingerprints,
        &previous_loc_mod_ids,
        &previous_loc_fingerprints,
        &previous_managed_blk,
        &existing_lang,
    );

    if loc_unchanged {
        for entry in existing_lang {
            kept_paths.push(entry.relative_path.clone());
            final_entries.push(entry);
        }
        ledger.set_managed_blk_entries(previous_managed_blk);
        ledger.managed_loc_mod_ids = previous_loc_mod_ids;
        ledger.managed_loc_fingerprints = previous_loc_fingerprints;
    } else {
        // Remove stale compiled localization CSV files first.
        let mut lang_prune: BTreeSet<(PathBuf, ManagedSurface)> = BTreeSet::new();
        for entry in existing_lang {
            let full_path = resolve_ledger_entry_path(&entry, game_paths, &effective_sights_dir)?;
            if remove_managed_path(&full_path, entry.is_dir)? {
                removed_paths.push(entry.relative_path.clone());
            }
            if let Some(parent) = full_path.parent() {
                lang_prune.insert((parent.to_path_buf(), ManagedSurface::Lang));
            }
        }
        prune_empty_parents_batch(&lang_prune, game_paths, &effective_sights_dir);

        if desired_locs.is_empty() {
            if !previous_managed_blk.is_empty() && game_paths.localization_blk().is_file() {
                undeploy_modular_overlays(&game_paths.lang_dir(), &previous_managed_blk)?;
            }
            ledger.managed_blk_entries.clear();
            ledger.managed_loc_mod_ids.clear();
            ledger.managed_loc_fingerprints.clear();
        } else if game_paths.localization_blk().is_file() {
            let mut enabled_overlays = Vec::with_capacity(desired_locs.len());
            for loc in &desired_locs {
                if loc.is_workspace {
                    let ws = LocWorkspace::load_or_default(&loc.json_path, &loc.mod_id)?;
                    let pure = ws.to_pure_overlay();
                    if !pure.patches.is_empty() {
                        enabled_overlays.push(pure);
                    }
                } else {
                    enabled_overlays.push(LocOverlay::load_json(&loc.json_path)?);
                }
            }
            // Single atomic update of localization.blk: unmounts previous entries & mounts new ones.
            let loc_report = deploy_modular_overlays(
                &game_paths.lang_dir(),
                &enabled_overlays,
                &previous_managed_blk,
            )?;
            for rel in &loc_report.written_relative_paths {
                let full = game_paths.root().join(rel);
                let byte_size = fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
                final_entries.push(DeployedEntry {
                    relative_path: rel.clone(),
                    surface: ManagedSurface::Lang,
                    mod_id: "localization".to_string(),
                    method: DeployMethod::Compiled,
                    byte_size,
                    deployed_at: now,
                    is_dir: false,
                    source_path: None,
                    source_mtime_secs: None,
                });
                deployed_paths.push(rel.clone());
            }
            ledger.set_managed_blk_entries(loc_report.mounted_blk_entries);
            ledger.managed_loc_mod_ids = desired_loc_ids;
            ledger.managed_loc_fingerprints = desired_loc_fingerprints;
        } else {
            warnings.push(
                "lang/localization.blk not found yet; enabled debug.testLocalization in config.blk so War Thunder generates lang/ on next launch.".to_string(),
            );
            ledger.managed_blk_entries.clear();
            ledger.managed_loc_mod_ids.clear();
            ledger.managed_loc_fingerprints.clear();
        }
    }

    // 8. Synchronize `config.blk` flags safely — skip backup & write when already matching!
    let mut config_blk_updated = false;
    let mut config_switches = None;

    if options.sync_config_blk && game_paths.config_blk().is_file() {
        let desired_sound = !sound_conflicts.effective_banks.is_empty();
        let desired_loc = !desired_locs.is_empty();

        // Process check was already verified at step 1; avoid duplicate OS process enumeration.
        let mgr = ConfigBlkManager::with_process_checker(game_paths.root(), AlreadyVerifiedIdle);
        let status = mgr.inspect()?;
        let already_matches = status.switches.enable_sound_mod == Some(desired_sound)
            && status.switches.test_localization == Some(desired_loc)
            && status.switches.hangar_blk == desired_hangar_blk;

        if already_matches {
            config_blk_updated = false;
            config_switches = Some(status.switches);
        } else {
            let outcome = mgr.apply_patch(&ConfigPatchRequest {
                enable_sound_mod: Some(desired_sound),
                test_localization: Some(desired_loc),
                hangar_blk: Some(desired_hangar_blk),
            })?;
            config_blk_updated = outcome.changed;
            config_switches = Some(outcome.switches);
        }
    }

    // 9. Persist updated ledger entries in O(N log N) time (eliminating O(N²) linear scans).
    final_entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    ledger.replace_entries(final_entries)?;
    ledger.game_dir = Some(game_paths.root().to_path_buf());
    ledger.user_sights_dir = Some(effective_sights_dir.clone());
    ledger.active_playset_id = playset.map(|p| p.id.clone());

    Ok(ReconcileReport {
        active_playset_id: ledger.active_playset_id.clone(),
        is_vanilla: playset.is_none(),
        removed_paths,
        deployed_paths,
        kept_paths,
        sound_conflicts,
        config_blk_updated,
        config_switches,
        effective_sights_dir,
        warnings,
    })
}

fn can_keep_entry(
    existing: &DeployedEntry,
    desired: &DesiredEntry,
    strategy: DeployStrategy,
    same_game_dir: bool,
    same_sights_dir: bool,
) -> bool {
    if !same_game_dir {
        return false;
    }
    if desired.surface == ManagedSurface::UserSights && !same_sights_dir {
        return false;
    }
    if existing.surface != desired.surface || existing.is_dir != desired.is_dir {
        return false;
    }
    if existing.mod_id != desired.mod_id {
        return false;
    }
    if existing.source_path.as_deref() != Some(desired.src_path.as_path()) {
        return false;
    }
    if existing.byte_size != desired.src_len {
        return false;
    }
    if desired.src_mtime_secs.is_none() || existing.source_mtime_secs != desired.src_mtime_secs {
        return false;
    }
    if strategy == DeployStrategy::AlwaysCopy && existing.method != DeployMethod::Copy {
        return false;
    }

    if desired.is_dir {
        if existing.method == DeployMethod::Junction {
            is_directory_junction(&desired.dst_path) && desired.dst_path.is_dir()
        } else {
            !is_directory_junction(&desired.dst_path) && desired.dst_path.is_dir()
        }
    } else {
        fs::metadata(&desired.dst_path)
            .map(|m| m.is_file() && m.len() == desired.src_len)
            .unwrap_or(false)
    }
}

#[allow(clippy::too_many_arguments)]
fn can_keep_localization(
    same_game_dir: bool,
    game_paths: &GamePaths,
    desired_loc_ids: &[String],
    desired_loc_fingerprints: &[String],
    previous_loc_mod_ids: &[String],
    previous_loc_fingerprints: &[String],
    previous_managed_blk: &[String],
    existing_lang: &[DeployedEntry],
) -> bool {
    if desired_loc_ids.is_empty() {
        return existing_lang.is_empty() && previous_managed_blk.is_empty();
    }
    if !same_game_dir
        || previous_loc_mod_ids != desired_loc_ids
        || previous_loc_fingerprints != desired_loc_fingerprints
        || previous_managed_blk.is_empty()
        || existing_lang.is_empty()
    {
        return false;
    }

    let blk_path = game_paths.localization_blk();
    let Ok(blk_text) = fs::read_to_string(&blk_path) else {
        return false;
    };
    if !previous_managed_blk
        .iter()
        .all(|entry| blk_text.contains(entry.as_str()))
    {
        return false;
    }

    existing_lang
        .iter()
        .all(|entry| game_paths.root().join(&entry.relative_path).is_file())
}

fn deploy_files_batch(
    tasks: &[DesiredEntry],
    same_vol_flags: &[bool],
    link_strategy: LinkStrategy,
) -> Result<Vec<DeployedLinkMethod>, ModsError> {
    if tasks.len() < PARALLEL_DEPLOY_THRESHOLD {
        let mut methods = Vec::with_capacity(tasks.len());
        for (task, &same_vol) in tasks.iter().zip(same_vol_flags) {
            let method = deploy_file_in_existing_dir(
                &task.src_path,
                &task.dst_path,
                link_strategy,
                same_vol,
                task.src_len,
            )?;
            methods.push(method);
        }
        return Ok(methods);
    }

    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, MAX_DEPLOY_THREADS)
        .min(tasks.len());

    let next_idx = AtomicUsize::new(0);
    let aborted = AtomicBool::new(false);

    let worker_outputs: Vec<Vec<(usize, Result<DeployedLinkMethod, ModsError>)>> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..worker_count)
                .map(|_| {
                    scope.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            if aborted.load(Ordering::Relaxed) {
                                break;
                            }
                            let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                            if idx >= tasks.len() {
                                break;
                            }
                            let task = &tasks[idx];
                            let same_vol = same_vol_flags[idx];
                            match deploy_file_in_existing_dir(
                                &task.src_path,
                                &task.dst_path,
                                link_strategy,
                                same_vol,
                                task.src_len,
                            ) {
                                Ok(method) => local.push((idx, Ok(method))),
                                Err(err) => {
                                    aborted.store(true, Ordering::Relaxed);
                                    local.push((idx, Err(ModsError::from(err))));
                                    break;
                                }
                            }
                        }
                        local
                    })
                })
                .collect();

            handles
                .into_iter()
                .map(|h| h.join().expect("deploy worker thread panicked"))
                .collect()
        });

    let mut ordered: Vec<Option<DeployedLinkMethod>> = vec![None; tasks.len()];
    for chunk in worker_outputs {
        for (idx, res) in chunk {
            ordered[idx] = Some(res?);
        }
    }

    Ok(ordered
        .into_iter()
        .map(|m| m.expect("all deploy tasks completed"))
        .collect())
}

fn plan_sight_record(
    sight: &SightRecord,
    effective_sights_dir: &Path,
    desired_map: &mut BTreeMap<String, DesiredEntry>,
    warnings: &mut Vec<String>,
) -> Result<(), ModsError> {
    if !sight.stored_path.is_dir() {
        warnings.push(format!(
            "Sight library directory missing on disk: {}",
            sight.stored_path.display()
        ));
        return Ok(());
    }

    let mut blk_files = Vec::new();
    collect_blk_files_with_meta(&sight.stored_path, &mut blk_files)?;

    let has_subdir_layout = blk_files.iter().any(|(p, _, _)| {
        p.strip_prefix(&sight.stored_path)
            .ok()
            .is_some_and(|rel| rel.components().count() >= 2)
    });

    if has_subdir_layout {
        let selected_filter: Option<BTreeSet<String>> = sight.selected_targets.as_ref().map(|vs| {
            vs.iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        });
        for (src, len, mtime) in blk_files {
            let Ok(sub_rel) = src.strip_prefix(&sight.stored_path) else {
                continue;
            };
            if let Some(allowed) = &selected_filter {
                let top_dir = sub_rel
                    .components()
                    .next()
                    .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase());
                if !top_dir.is_some_and(|d| allowed.contains(&d)) {
                    continue;
                }
            }
            let ledger_rel = PathBuf::from("UserSights").join(sub_rel);
            let key = normalize_rel_key(&ledger_rel);
            if desired_map.contains_key(&key) {
                continue;
            }
            let dst = effective_sights_dir.join(sub_rel);
            desired_map.insert(
                key,
                DesiredEntry {
                    relative_path: ledger_rel,
                    dst_path: dst,
                    src_path: src,
                    surface: ManagedSurface::UserSights,
                    mod_id: sight.id.clone(),
                    is_dir: false,
                    src_len: len,
                    src_mtime_secs: mtime,
                },
            );
        }
    } else {
        let targets: Vec<String> = match &sight.scope {
            SightScope::AllTanks => vec!["all_tanks".to_string()],
            SightScope::Vehicles(vs) => vs.clone(),
        };

        for target in targets {
            for (src, len, mtime) in &blk_files {
                let Some(fname) = src.file_name() else {
                    continue;
                };
                let sub_rel = PathBuf::from(&target).join(fname);
                let ledger_rel = PathBuf::from("UserSights").join(&sub_rel);
                let key = normalize_rel_key(&ledger_rel);
                if desired_map.contains_key(&key) {
                    continue;
                }
                let dst = effective_sights_dir.join(&sub_rel);
                desired_map.insert(
                    key,
                    DesiredEntry {
                        relative_path: ledger_rel,
                        dst_path: dst,
                        src_path: src.clone(),
                        surface: ManagedSurface::UserSights,
                        mod_id: sight.id.clone(),
                        is_dir: false,
                        src_len: *len,
                        src_mtime_secs: *mtime,
                    },
                );
            }
        }
    }

    Ok(())
}

fn plan_hangar_record(
    hangar: &HangarRecord,
    game_paths: &GamePaths,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
    desired_map: &mut BTreeMap<String, DesiredEntry>,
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
    collect_all_files_with_meta(&hangar.stored_path, &mut files)?;

    let mut planned: Vec<(String, DesiredEntry)> = Vec::with_capacity(files.len());
    for (src, len, mtime) in files {
        let Ok(rel) = src.strip_prefix(&hangar.stored_path) else {
            continue;
        };
        let rel_buf = rel.to_path_buf();
        let dst = game_paths.root().join(&rel_buf);
        ensure_allowed_game_path(game_paths, &dst)?;
        let key = normalize_rel_key(&rel_buf);

        if !existing_non_lang.contains_key(&key)
            && !desired_map.contains_key(&key)
            && (dst.exists() || dst.symlink_metadata().is_ok())
        {
            warnings.push(format!(
                "Skipped hangar {} because an unmanaged file already exists at {}",
                hangar.display_name,
                dst.display()
            ));
            return Ok(None);
        }

        planned.push((
            key,
            DesiredEntry {
                relative_path: rel_buf,
                dst_path: dst,
                src_path: src,
                surface: ManagedSurface::Hangar,
                mod_id: hangar.id.clone(),
                is_dir: false,
                src_len: len,
                src_mtime_secs: mtime,
            },
        ));
    }

    for (key, entry) in planned {
        desired_map.insert(key, entry);
    }

    Ok(Some(hangar.entry_blk.clone()))
}

fn plan_mission_record(
    mission: &MissionRecord,
    game_paths: &GamePaths,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
    desired_map: &mut BTreeMap<String, DesiredEntry>,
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
    collect_all_files_with_meta(&mission.stored_path, &mut files)?;

    for (src, len, mtime) in files {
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
        let key = normalize_rel_key(&wt_rel);

        if !existing_non_lang.contains_key(&key)
            && !desired_map.contains_key(&key)
            && (dst.exists() || dst.symlink_metadata().is_ok())
        {
            warnings.push(format!(
                "Skipped mission file {} because an unmanaged file already exists at {}",
                wt_rel.display(),
                dst.display()
            ));
            continue;
        }

        desired_map.insert(
            key,
            DesiredEntry {
                relative_path: wt_rel,
                dst_path: dst,
                src_path: src,
                surface: ManagedSurface::UserMissions,
                mod_id: mission.id.clone(),
                is_dir: false,
                src_len: len,
                src_mtime_secs: mtime,
            },
        );
    }

    Ok(())
}

fn collect_blk_files_with_meta(
    dir: &Path,
    out: &mut Vec<(PathBuf, u64, Option<u64>)>,
) -> Result<(), ModsError> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(dir)
        .map_err(|e| ModsError::io(dir, e))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);

    for entry in entries {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_blk_files_with_meta(&path, out)?;
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("blk"))
        {
            let (len, mtime) = entry
                .metadata()
                .ok()
                .map(|m| (m.len(), metadata_mtime_secs(&m)))
                .unwrap_or((0, None));
            out.push((path, len, mtime));
        }
    }
    Ok(())
}

fn collect_all_files_with_meta(
    dir: &Path,
    out: &mut Vec<(PathBuf, u64, Option<u64>)>,
) -> Result<(), ModsError> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(dir)
        .map_err(|e| ModsError::io(dir, e))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);

    for entry in entries {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_all_files_with_meta(&path, out)?;
        } else if ft.is_file() {
            let (len, mtime) = entry
                .metadata()
                .ok()
                .map(|m| (m.len(), metadata_mtime_secs(&m)))
                .unwrap_or((0, None));
            out.push((path, len, mtime));
        }
    }
    Ok(())
}

fn metadata_mtime_secs(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn normalize_rel_key(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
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

fn prune_empty_parents_batch(
    parents: &BTreeSet<(PathBuf, ManagedSurface)>,
    game_paths: &GamePaths,
    effective_sights_dir: &Path,
) {
    // Sort deepest paths first so child directories are removed before their parents.
    let mut ordered: Vec<&(PathBuf, ManagedSurface)> = parents.iter().collect();
    ordered.sort_by_key(|(a, _)| std::cmp::Reverse(a.components().count()));

    for (start_dir, surface) in ordered {
        let stop_root = match surface {
            ManagedSurface::UserSkins => game_paths.user_skins_dir(),
            ManagedSurface::SoundMod => game_paths.sound_mod_dir(),
            ManagedSurface::UserSights => effective_sights_dir.to_path_buf(),
            ManagedSurface::Lang => game_paths.lang_dir(),
            ManagedSurface::Hangar => {
                let content_dir = game_paths.content_dir();
                if start_dir.starts_with(&content_dir) {
                    content_dir
                } else {
                    game_paths.root().to_path_buf()
                }
            }
            ManagedSurface::UserMissions => {
                let content_dir = game_paths.content_dir();
                if start_dir.starts_with(&content_dir) {
                    content_dir
                } else {
                    game_paths.user_missions_dir()
                }
            }
        };

        let mut cur = Some(start_dir.as_path());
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
}

fn loc_workspace_path(ws_dir: &Path, playset_id: &str) -> PathBuf {
    let safe_id: String = playset_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = if safe_id.is_empty() {
        "playset".to_string()
    } else {
        safe_id
    };
    ws_dir.join(format!("{stem}.json"))
}

const fn map_deploy_method(method: DeployedLinkMethod) -> DeployMethod {
    match method {
        DeployedLinkMethod::Hardlink => DeployMethod::Hardlink,
        DeployedLinkMethod::DirectoryJunction => DeployMethod::Junction,
        DeployedLinkMethod::VerifiedCopy => DeployMethod::Copy,
    }
}

/// Internal process checker used after `reconcile_playset` has already verified no War Thunder
/// process is running, avoiding redundant full OS process table scans during `config.blk` sync.
struct AlreadyVerifiedIdle;

impl ProcessChecker for AlreadyVerifiedIdle {
    fn running_processes_matching(&self, _names: &[&str]) -> Vec<RunningProcess> {
        Vec::new()
    }
}
