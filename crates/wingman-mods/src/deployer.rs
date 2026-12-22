use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::ops::{BitAnd, BitOr, BitOrAssign};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use wingman_blk::ConfigSwitches;
use wingman_config::{
    DeployMethod, DeployStrategy, DeployedEntry, DeploymentLedger, HangarRecord, LibraryLookup,
    ManagedSurface, MissionRecord, ModLibrary, Playset, SightRecord, SightScope,
    normalize_ledger_key,
};
use wingman_game::{ConfigBlkManager, ConfigPatchRequest, GamePaths};
use wingman_loc::{
    LocOverlay, LocWorkspace, WINGMAN_MODULAR_DIR, deploy_modular_overlays,
    deploy_workspace_modular, undeploy_modular_overlays,
};
use wingman_sys::{
    DeployedLinkMethod, LinkStrategy, ProcessChecker, RunningProcess,
    can_create_directory_junction, deploy_directory_with_junction_hint, deploy_file_with_hints,
    is_directory_junction, is_file_symlink, is_same_volume, probe_unprivileged_file_symlink,
    remove_directory_junction,
};

use crate::error::ModsError;
use crate::importer::unix_timestamp_secs;
use crate::sight::{SightConflict, compute_sight_conflicts};
use crate::sound::{SoundConflictGraph, compute_sound_conflicts};

/// Minimum number of file deployment or removal tasks before spawning a bounded worker pool.
const PARALLEL_DEPLOY_THRESHOLD: usize = 32;
/// Maximum number of concurrent worker threads for batch deployment and bulk deletion.
const MAX_DEPLOY_THREADS: usize = 8;

static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Bitmask selecting which War Thunder customization surfaces [`reconcile_playset`] should
/// plan, diff, remove, and deploy.
///
/// Untouched surfaces keep their existing ledger entries verbatim without statting or walking
/// their library directories or rewriting unrelated `config.blk` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SurfaceMask(u8);

impl SurfaceMask {
    /// Empty mask (no surfaces selected).
    pub const NONE: Self = Self(0);
    /// `UserSkins/` surface.
    pub const USER_SKINS: Self = Self(1 << 0);
    /// `sound/mod/` surface.
    pub const SOUND_MOD: Self = Self(1 << 1);
    /// `UserSights/` surface (legacy or modern per-UID root).
    pub const USER_SIGHTS: Self = Self(1 << 2);
    /// `lang/` modular localization surface.
    pub const LANG: Self = Self(1 << 3);
    /// Root hangar `.blk` and `content/` custom hangar assets.
    pub const HANGAR: Self = Self(1 << 4);
    /// `UserMissions/` and mission `content/` assets.
    pub const USER_MISSIONS: Self = Self(1 << 5);
    /// All six managed War Thunder customization surfaces.
    pub const ALL: Self = Self(
        Self::USER_SKINS.0
            | Self::SOUND_MOD.0
            | Self::USER_SIGHTS.0
            | Self::LANG.0
            | Self::HANGAR.0
            | Self::USER_MISSIONS.0,
    );

    /// Returns the single-surface mask corresponding to a [`ManagedSurface`].
    #[must_use]
    pub const fn from_surface(surface: ManagedSurface) -> Self {
        match surface {
            ManagedSurface::UserSkins => Self::USER_SKINS,
            ManagedSurface::SoundMod => Self::SOUND_MOD,
            ManagedSurface::UserSights => Self::USER_SIGHTS,
            ManagedSurface::Lang => Self::LANG,
            ManagedSurface::Hangar => Self::HANGAR,
            ManagedSurface::UserMissions => Self::USER_MISSIONS,
        }
    }

    /// Returns `true` if every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` if `surface` is included in `self`.
    #[must_use]
    pub const fn contains_surface(self, surface: ManagedSurface) -> bool {
        self.contains(Self::from_surface(surface))
    }

    /// Returns `true` if `self` and `other` share at least one surface bit.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Returns the bitwise union of `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if all six managed surfaces are enabled in `self`.
    #[must_use]
    pub const fn is_all(self) -> bool {
        (self.0 & Self::ALL.0) == Self::ALL.0
    }

    /// Returns `true` if no managed surfaces are enabled in `self`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        (self.0 & Self::ALL.0) == 0
    }

    /// Returns the raw underlying bitfield value.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }
}

impl Default for SurfaceMask {
    fn default() -> Self {
        Self::ALL
    }
}

impl BitOr for SurfaceMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for SurfaceMask {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for SurfaceMask {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

/// Options controlling how a playset (or Vanilla mode) is reconciled against `<WT_ROOT>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileOptions {
    /// Physical deployment strategy (same-volume hardlink/junction vs always copy).
    pub strategy: DeployStrategy,
    /// Optional explicit `UserSights` root (e.g. modern `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights`).
    /// When `None`, deploys sights to legacy `<WT_ROOT>/UserSights`.
    pub user_sights_dir: Option<PathBuf>,
    /// Optional additional `UserSights` roots (e.g. for multi-account War Thunder installations
    /// with multiple `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` folders).
    /// Active sights are deployed to both `user_sights_dir` (or legacy `<WT_ROOT>/UserSights`) and
    /// every unique directory listed here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_user_sights_dirs: Vec<PathBuf>,
    /// Whether to automatically synchronize `sound.enable_mod`, `debug.testLocalization`, and
    /// `hangarBlk` in `<WT_ROOT>/config.blk`.
    pub sync_config_blk: bool,
    /// Optional directory containing per-playset direct CSV localization workspaces
    /// (`<data_root>/library/loc_workspaces`). When set and a playset workspace exists with
    /// overrides, it is compiled to pure Paradigm A CSVs (stripping all origin metadata) and
    /// mounted via `localization.blk`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_workspaces_dir: Option<PathBuf>,
    /// Surfaces to reconcile. Defaults to [`SurfaceMask::ALL`]. When a subset is provided,
    /// untouched surfaces are preserved verbatim from the ledger without touching disk.
    #[serde(default)]
    pub surfaces: SurfaceMask,
    /// Optional pre-loaded in-memory [`LocWorkspace`] for the active playset, avoiding disk
    /// reads and JSON deserialization during reconciliation.
    #[serde(skip)]
    pub cached_loc_workspace: Option<Arc<LocWorkspace>>,
    /// Optional set of dirty target CSV filenames (e.g. `{"units.csv"}`) for incremental
    /// workspace localization deployment via [`deploy_workspace_modular`].
    #[serde(skip)]
    pub dirty_loc_csvs: Option<BTreeSet<String>>,
    /// Optional same-volume cache pool directory on the game's volume used to mirror cross-volume
    /// single files (e.g. `.bank`, hangar assets) once and hardlink them instantaneously across
    /// playset/Vanilla toggles when unprivileged file symlinks are unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross_volume_cache_dir: Option<PathBuf>,
}

impl Default for ReconcileOptions {
    fn default() -> Self {
        Self {
            strategy: DeployStrategy::AutoHardlink,
            user_sights_dir: None,
            extra_user_sights_dirs: Vec::new(),
            sync_config_blk: true,
            loc_workspaces_dir: None,
            surfaces: SurfaceMask::ALL,
            cached_loc_workspace: None,
            dirty_loc_csvs: None,
            cross_volume_cache_dir: None,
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
    /// Detected `(target_dir, blk_name)` overlaps across enabled sight mods.
    #[serde(default)]
    pub sight_conflicts: Vec<SightConflict>,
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
    sights_root: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct DesiredLocOverlay {
    mod_id: String,
    json_path: PathBuf,
    fingerprint: String,
    workspace: Option<Arc<LocWorkspace>>,
}

#[derive(Debug, Clone)]
struct FileDeployHint {
    same_volume: bool,
    allow_file_symlink: bool,
    cache_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct RemoveTask {
    key: String,
    full_path: PathBuf,
    relative_path: PathBuf,
    surface: ManagedSurface,
    is_dir: bool,
    sights_root: Option<PathBuf>,
}

/// Transactionally reconciles `<WT_ROOT>` (and optional modern per-UID `UserSights`) to match
/// `playset` (`None` = **Vanilla / 纯净模式**, `Some(ps)` = active playset) using diff-based
/// surface-scoped fast reconciliation.
///
/// Performance & safety guarantees:
/// - Refuses immediately if War Thunder (`aces.exe`, etc.) is running.
/// - When [`ReconcileOptions::surfaces`] is a subset, skips planning/diffing/statting all
///   untouched surfaces and preserves their ledger entries verbatim.
/// - Computes the full desired deployment plan FIRST before touching disk.
/// - **Keeps unchanged managed entries in place** (zero delete, zero copy) whenever destination
///   exists and matches `mod_id`, `source_path`, `byte_size`, `source_mtime_secs`, and strategy.
/// - Removes ONLY stale or changed entries tracked in `ledger` (parallelized across bounded
///   worker threads for large deletions), never touching unmanaged player files.
/// - Deploys ONLY new or changed entries, using cross-volume local NTFS directory junctions for
///   skins, exclusive structured sight target folders, and content-free missions; same-volume
///   hardlinks, unprivileged file symlinks, or same-volume cache-pool hardlinks for single files.
/// - Skips `localization.blk` / `lang/` rebuilds when `overrides_fingerprint()` is unchanged and
///   streams only dirty target CSVs via [`deploy_workspace_modular`].
/// - Skips `config.blk` backup and rewrite when touched surfaces' switches already match.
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
    let surfaces = options.surfaces;
    let link_strategy = match options.strategy {
        DeployStrategy::AutoHardlink => LinkStrategy::AutoHardlink,
        DeployStrategy::AlwaysCopy => LinkStrategy::AlwaysCopy,
    };
    let effective_sights_dir = options
        .user_sights_dir
        .clone()
        .unwrap_or_else(|| game_paths.user_sights_dir());

    let ledger_has_different_game_dir = ledger
        .game_dir
        .as_deref()
        .is_some_and(|prev| prev != game_paths.root());
    let same_game_dir = ledger.game_dir.as_deref() == Some(game_paths.root());
    let same_sights_dir = ledger
        .user_sights_dir
        .as_deref()
        .is_none_or(|prev| prev == effective_sights_dir.as_path());
    let old_sights_dir = ledger
        .user_sights_dir
        .clone()
        .unwrap_or_else(|| effective_sights_dir.clone());

    let (all_sights_roots, extra_sights_by_tag) =
        build_sights_roots(&effective_sights_dir, &options.extra_user_sights_dirs);

    let mut warnings = Vec::new();
    let mut removed_paths = Vec::new();
    let mut deployed_paths = Vec::new();
    let mut kept_paths = Vec::new();

    // 2. Snapshot previous ledger entries WITHOUT mutating `ledger` before disk mutations succeed.
    // When `ledger.game_dir` belongs to a different War Thunder installation, detach all entries
    // from that old directory so we NEVER resolve them against `game_paths.root()` to delete
    // unmanaged files in the new game directory or suppress unmanaged-file collision checks.
    let (
        previous_entries,
        previous_managed_blk,
        previous_loc_mod_ids,
        previous_loc_fingerprints,
        previous_loc_overrides_fingerprint,
        previous_hangar_blk_managed,
    ) = if ledger_has_different_game_dir {
        if !ledger.entries.is_empty() || !ledger.managed_blk_entries.is_empty() {
            warnings.push(format!(
                "Detached {} ledger entries from previous game directory {} before reconciling {}",
                ledger.entries.len(),
                ledger
                    .game_dir
                    .as_deref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                game_paths.root().display()
            ));
        }
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), None, false)
    } else {
        (
            ledger.entries.clone(),
            ledger.managed_blk_entries.clone(),
            ledger.managed_loc_mod_ids.clone(),
            ledger.managed_loc_fingerprints.clone(),
            ledger.loc_overrides_fingerprint.clone(),
            ledger.hangar_blk_managed,
        )
    };

    let mut untouched_entries: Vec<DeployedEntry> = Vec::new();
    let mut untouched_non_lang: BTreeMap<String, DeployedEntry> = BTreeMap::new();
    let mut existing_non_lang: BTreeMap<String, DeployedEntry> = BTreeMap::new();
    let mut existing_lang: Vec<DeployedEntry> = Vec::new();
    for entry in previous_entries {
        if !surfaces.contains_surface(entry.surface) {
            kept_paths.push(entry.relative_path.clone());
            if entry.surface != ManagedSurface::Lang {
                untouched_non_lang
                    .insert(normalize_ledger_key(&entry.relative_path), entry.clone());
            }
            untouched_entries.push(entry);
        } else if entry.surface == ManagedSurface::Lang {
            existing_lang.push(entry);
        } else {
            existing_non_lang.insert(normalize_ledger_key(&entry.relative_path), entry);
        }
    }

    // 3. Plan the desired deployment state for selected surfaces before mutating disk.
    let mut desired_map: BTreeMap<String, DesiredEntry> = BTreeMap::new();
    let mut sound_conflicts = SoundConflictGraph::default();
    let mut sight_conflicts = Vec::new();
    let mut desired_locs: Vec<DesiredLocOverlay> = Vec::new();
    let mut desired_loc_overrides_fingerprint: Option<String> = None;
    let mut desired_hangar_blk: Option<String> = None;

    if let Some(ps) = playset {
        let lib_lookup = library.lookup();

        // 3a. Skins -> `<WT_ROOT>/UserSkins/<effective_deploy_folder>`
        if surfaces.contains(SurfaceMask::USER_SKINS) {
            for skin_id in &ps.enabled_skins {
                let Some(skin) = lib_lookup.get_skin(skin_id) else {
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
                let key = normalize_ledger_key(&rel);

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
                        sights_root: None,
                    },
                );
            }
        }

        // 3b. Sounds -> `<WT_ROOT>/sound/mod/<bank_name>` (deterministic priority conflict resolution)
        if surfaces.contains(SurfaceMask::SOUND_MOD) {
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
                let key = normalize_ledger_key(&rel);

                // Never clobber an unmanaged pre-existing player sound bank with the same name.
                if !existing_non_lang.contains_key(&key)
                    && (dst.exists() || dst.symlink_metadata().is_ok())
                {
                    warnings.push(format!(
                        "Skipped sound bank {} because an unmanaged file already exists at {}",
                        bank.bank_name,
                        dst.display()
                    ));
                    continue;
                }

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
                        sights_root: None,
                    },
                );
            }
        }

        // 3c. Sights -> `<effective_sights_dir>/<target>` (+ any `extra_user_sights_dirs`)
        if surfaces.contains(SurfaceMask::USER_SIGHTS) {
            sight_conflicts = compute_sight_conflicts(&ps.enabled_sights, library);
            plan_all_sights(
                &ps.enabled_sights,
                &lib_lookup,
                &all_sights_roots,
                link_strategy,
                &existing_non_lang,
                &mut desired_map,
                &mut warnings,
            )?;
        }

        // 3d. Localization workspace (preferred, zero double-load) and legacy overlays
        if surfaces.contains(SurfaceMask::LANG) {
            let mut workspace_loaded = false;
            let loaded_ws: Option<(Arc<LocWorkspace>, PathBuf)> = if let Some(cached) = options
                .cached_loc_workspace
                .as_ref()
                .filter(|ws| ws.playset_id == ps.id)
            {
                let path = options
                    .loc_workspaces_dir
                    .as_deref()
                    .map(|d| loc_workspace_path(d, &ps.id))
                    .unwrap_or_default();
                Some((Arc::clone(cached), path))
            } else if let Some(ws_dir) = &options.loc_workspaces_dir {
                let ws_path = loc_workspace_path(ws_dir, &ps.id);
                if ws_path.is_file() {
                    match LocWorkspace::load_or_default(&ws_path, &ps.id) {
                        Ok(ws) => Some((Arc::new(ws), ws_path)),
                        Err(err) => {
                            warnings.push(format!(
                                "Failed to read localization workspace {}: {err}",
                                ws_path.display()
                            ));
                            None
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };

            if let Some((ws, ws_path)) = loaded_ws {
                workspace_loaded = true;
                if !ws.is_empty() {
                    let overrides_fp = ws.overrides_fingerprint();
                    desired_loc_overrides_fingerprint = Some(overrides_fp.clone());
                    let fingerprint = format!("ws:{}:{}", ps.id, overrides_fp);
                    desired_locs.push(DesiredLocOverlay {
                        mod_id: format!("ws_{}", ps.id),
                        json_path: ws_path,
                        fingerprint,
                        workspace: Some(ws),
                    });
                }
            }

            if !workspace_loaded {
                for loc_id in &ps.enabled_locs {
                    let Some(loc_rec) = lib_lookup.get_loc(loc_id) else {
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
                        workspace: None,
                    });
                }
            }
        }

        // 3e. Custom Hangar (single-active)
        if surfaces.contains(SurfaceMask::HANGAR)
            && let Some(hangar_id) = &ps.enabled_hangar
        {
            if let Some(hangar) = lib_lookup.get_hangar(hangar_id) {
                desired_hangar_blk = plan_hangar_record(
                    hangar,
                    game_paths,
                    &existing_non_lang,
                    &untouched_non_lang,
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
        if surfaces.contains(SurfaceMask::USER_MISSIONS) {
            for mission_id in &ps.enabled_missions {
                if let Some(mission) = lib_lookup.get_mission(mission_id) {
                    plan_mission_record(
                        mission,
                        game_paths,
                        link_strategy,
                        &existing_non_lang,
                        &untouched_non_lang,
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
    }

    // 4. Diff `existing_non_lang` vs `desired_map`: keep unchanged, remove stale, deploy delta.
    let has_desired_sound = desired_map
        .values()
        .any(|d| d.surface == ManagedSurface::SoundMod);
    let mut kept_keys: BTreeSet<String> = BTreeSet::new();
    let mut to_deploy_dirs: Vec<DesiredEntry> = Vec::new();
    let mut to_deploy_files: Vec<DesiredEntry> = Vec::new();
    // Tracks the exact set of scoped non-Lang entries currently present on disk so any
    // mid-reconcile I/O error can reconstruct `ledger.entries` accurately without data loss.
    let mut live_non_lang: BTreeMap<String, DeployedEntry> = existing_non_lang.clone();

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
        } else if desired.is_dir {
            to_deploy_dirs.push(desired);
        } else {
            to_deploy_files.push(desired);
        }
    }

    // 5. Remove ONLY stale or changed non-Lang entries (parallelized for large batches).
    let mut remove_tasks: Vec<RemoveTask> = Vec::new();
    for (key, entry) in existing_non_lang {
        if kept_keys.contains(&key) {
            continue;
        }
        let remove_sights_root = if entry.surface == ManagedSurface::UserSights {
            &old_sights_dir
        } else {
            &effective_sights_dir
        };
        let Some((full_path, resolved_sights_root)) = resolve_ledger_entry_path(
            &entry,
            game_paths,
            remove_sights_root,
            &extra_sights_by_tag,
        )?
        else {
            warnings.push(format!(
                "Skipped removing unmapped extra UserSights entry: {}",
                entry.relative_path.display()
            ));
            continue;
        };
        remove_tasks.push(RemoveTask {
            key,
            full_path,
            relative_path: entry.relative_path,
            surface: entry.surface,
            is_dir: entry.is_dir,
            sights_root: resolved_sights_root,
        });
    }

    if !remove_tasks.is_empty() {
        let (removed_results, remove_err) = remove_managed_paths_batch_partial(&remove_tasks);
        let mut prune_candidates: BTreeSet<(PathBuf, ManagedSurface, Option<PathBuf>)> =
            BTreeSet::new();
        for (task, res) in remove_tasks.into_iter().zip(removed_results) {
            if let Some(was_removed) = res {
                live_non_lang.remove(&task.key);
                if was_removed {
                    removed_paths.push(task.relative_path);
                }
                if let Some(parent) = task.full_path.parent() {
                    prune_candidates.insert((parent.to_path_buf(), task.surface, task.sights_root));
                }
            }
        }
        prune_empty_parents_batch(&prune_candidates, game_paths, &old_sights_dir);
        if let Some(err) = remove_err {
            persist_partial_ledger(
                ledger,
                &untouched_entries,
                &live_non_lang,
                &existing_lang,
                game_paths.root(),
                &effective_sights_dir,
                surfaces,
                ledger_has_different_game_dir,
            );
            return Err(err);
        }
    }

    // 6. Deploy ONLY new / changed non-Lang entries.
    // Cache `is_same_volume` and `can_create_directory_junction` per `(mod_id, sights_root)` so
    // multi-thousand-file packs perform at most ONE Win32 volume query per mod/root.
    let mut volume_cache: HashMap<(String, Option<PathBuf>), bool> = HashMap::new();
    let mut resolve_same_volume = |mod_id: &str,
                                   src_path: &Path,
                                   surface: ManagedSurface,
                                   sights_root: Option<&Path>|
     -> bool {
        if link_strategy == LinkStrategy::AlwaysCopy {
            return false;
        }
        let is_sights = surface == ManagedSurface::UserSights;
        let root_key = if is_sights {
            Some(sights_root.unwrap_or(&effective_sights_dir).to_path_buf())
        } else {
            None
        };
        let cache_key = (mod_id.to_string(), root_key.clone());
        if let Some(&cached) = volume_cache.get(&cache_key) {
            return cached;
        }
        let dst_anchor = root_key.as_deref().unwrap_or_else(|| game_paths.root());
        let same = is_same_volume(src_path, dst_anchor).unwrap_or(false);
        volume_cache.insert(cache_key, same);
        same
    };

    // 6a. Deploy directory entries (skins, exclusive sight target subdirs, content-free missions).
    // Uses cross-volume local NTFS directory junctions whenever `can_create_directory_junction`
    // succeeds (0-byte write!).
    if !to_deploy_dirs.is_empty() {
        let mut junction_cache: HashMap<(String, Option<PathBuf>), bool> = HashMap::new();
        for task in to_deploy_dirs {
            let allow_junction = if link_strategy == LinkStrategy::AlwaysCopy {
                false
            } else {
                let root_key = if task.surface == ManagedSurface::UserSights {
                    Some(
                        task.sights_root
                            .clone()
                            .unwrap_or_else(|| effective_sights_dir.clone()),
                    )
                } else {
                    None
                };
                let cache_key = (task.mod_id.clone(), root_key);
                if let Some(&cached) = junction_cache.get(&cache_key) {
                    cached
                } else {
                    let supported = can_create_directory_junction(&task.src_path, &task.dst_path);
                    junction_cache.insert(cache_key, supported);
                    supported
                }
            };

            let method = match deploy_directory_with_junction_hint(
                &task.src_path,
                &task.dst_path,
                link_strategy,
                allow_junction,
            ) {
                Ok(m) => m,
                Err(err) => {
                    persist_partial_ledger(
                        ledger,
                        &untouched_entries,
                        &live_non_lang,
                        &existing_lang,
                        game_paths.root(),
                        &effective_sights_dir,
                        surfaces,
                        ledger_has_different_game_dir,
                    );
                    return Err(err.into());
                }
            };
            deployed_paths.push(task.relative_path.clone());
            let key = normalize_ledger_key(&task.relative_path);
            live_non_lang.insert(
                key,
                DeployedEntry {
                    relative_path: task.relative_path,
                    surface: task.surface,
                    mod_id: task.mod_id,
                    method: map_deploy_method(method),
                    byte_size: task.src_len,
                    deployed_at: now,
                    is_dir: true,
                    source_path: Some(task.src_path),
                    source_mtime_secs: task.src_mtime_secs,
                },
            );
        }
    }

    // 6b. Deploy file entries (pre-create unique parent dirs once, probe unprivileged symlinks
    // once per target root, use same-volume cache pool when cross-volume symlinks are unavailable,
    // and parallelize large batches).
    if !to_deploy_files.is_empty() {
        let mut unique_parents: BTreeSet<&Path> = BTreeSet::new();
        for task in &to_deploy_files {
            if let Some(parent) = task.dst_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                unique_parents.insert(parent);
            }
        }
        for parent in unique_parents {
            if let Err(e) = fs::create_dir_all(parent) {
                persist_partial_ledger(
                    ledger,
                    &untouched_entries,
                    &live_non_lang,
                    &existing_lang,
                    game_paths.root(),
                    &effective_sights_dir,
                    surfaces,
                    ledger_has_different_game_dir,
                );
                return Err(ModsError::io(parent, e));
            }
        }

        let mut game_root_symlink_ok: Option<bool> = None;
        let mut sights_root_symlink_ok: HashMap<PathBuf, bool> = HashMap::new();
        let mut game_cache_same_vol: Option<bool> = None;
        let mut sights_cache_same_vol: HashMap<PathBuf, bool> = HashMap::new();

        let mut hints: Vec<FileDeployHint> = Vec::with_capacity(to_deploy_files.len());
        let mut cache_parents: BTreeSet<PathBuf> = BTreeSet::new();

        for task in &to_deploy_files {
            let same_vol = resolve_same_volume(
                &task.mod_id,
                &task.src_path,
                task.surface,
                task.sights_root.as_deref(),
            );
            let is_sights = task.surface == ManagedSurface::UserSights;
            let task_sights_root = task.sights_root.as_deref().unwrap_or(&effective_sights_dir);

            let allow_file_symlink = if link_strategy == LinkStrategy::AutoHardlink && !same_vol {
                if is_sights {
                    *sights_root_symlink_ok
                        .entry(task_sights_root.to_path_buf())
                        .or_insert_with(|| probe_unprivileged_file_symlink(task_sights_root))
                } else {
                    *game_root_symlink_ok
                        .get_or_insert_with(|| probe_unprivileged_file_symlink(game_paths.root()))
                }
            } else {
                false
            };

            let cache_path = if link_strategy == LinkStrategy::AutoHardlink
                && !same_vol
                && !allow_file_symlink
                && let Some(cache_dir) = &options.cross_volume_cache_dir
            {
                let cache_on_dst_vol = if is_sights {
                    *sights_cache_same_vol
                        .entry(task_sights_root.to_path_buf())
                        .or_insert_with(|| {
                            is_same_volume(cache_dir, task_sights_root).unwrap_or(false)
                        })
                } else {
                    *game_cache_same_vol.get_or_insert_with(|| {
                        is_same_volume(cache_dir, game_paths.root()).unwrap_or(false)
                    })
                };
                if cache_on_dst_vol {
                    let path = cache_entry_path(cache_dir, &task.mod_id, &task.relative_path);
                    if let Some(parent) = path.parent() {
                        cache_parents.insert(parent.to_path_buf());
                    }
                    Some(path)
                } else {
                    None
                }
            } else {
                None
            };

            hints.push(FileDeployHint {
                same_volume: same_vol,
                allow_file_symlink,
                cache_path,
            });
        }

        for parent in &cache_parents {
            if let Err(e) = fs::create_dir_all(parent) {
                persist_partial_ledger(
                    ledger,
                    &untouched_entries,
                    &live_non_lang,
                    &existing_lang,
                    game_paths.root(),
                    &effective_sights_dir,
                    surfaces,
                    ledger_has_different_game_dir,
                );
                return Err(ModsError::io(parent, e));
            }
        }

        let (deploy_results, deploy_err) =
            deploy_files_batch_partial(&to_deploy_files, &hints, link_strategy);

        for (task, res) in to_deploy_files.into_iter().zip(deploy_results) {
            if let Some(method) = res {
                deployed_paths.push(task.relative_path.clone());
                let key = normalize_ledger_key(&task.relative_path);
                live_non_lang.insert(
                    key,
                    DeployedEntry {
                        relative_path: task.relative_path,
                        surface: task.surface,
                        mod_id: task.mod_id,
                        method: map_deploy_method(method),
                        byte_size: task.src_len,
                        deployed_at: now,
                        is_dir: false,
                        source_path: Some(task.src_path),
                        source_mtime_secs: task.src_mtime_secs,
                    },
                );
            }
        }

        if let Some(err) = deploy_err {
            persist_partial_ledger(
                ledger,
                &untouched_entries,
                &live_non_lang,
                &existing_lang,
                game_paths.root(),
                &effective_sights_dir,
                surfaces,
                ledger_has_different_game_dir,
            );
            return Err(err);
        }
    }

    // 7. Diff-based Localization overlay handling (skip completely if LANG not in SurfaceMask!).
    let mut final_lang_entries: Vec<DeployedEntry> = Vec::new();
    let mut next_managed_blk = previous_managed_blk.clone();
    let mut next_loc_mod_ids = previous_loc_mod_ids.clone();
    let mut next_loc_fingerprints = previous_loc_fingerprints.clone();
    let mut next_loc_overrides_fingerprint = previous_loc_overrides_fingerprint.clone();

    if surfaces.contains(SurfaceMask::LANG) {
        let desired_loc_ids: Vec<String> = desired_locs.iter().map(|l| l.mod_id.clone()).collect();
        let desired_loc_fingerprints: Vec<String> =
            desired_locs.iter().map(|l| l.fingerprint.clone()).collect();

        let loc_unchanged = can_keep_localization(
            same_game_dir,
            game_paths,
            &desired_loc_ids,
            &desired_loc_fingerprints,
            desired_loc_overrides_fingerprint.as_deref(),
            &previous_loc_mod_ids,
            &previous_loc_fingerprints,
            previous_loc_overrides_fingerprint.as_deref(),
            &previous_managed_blk,
            &existing_lang,
        );

        if loc_unchanged {
            for entry in existing_lang {
                kept_paths.push(entry.relative_path.clone());
                final_lang_entries.push(entry);
            }
        } else if desired_locs.len() == 1
            && let Some(ws) = desired_locs[0].workspace.as_deref()
            && game_paths.localization_blk().is_file()
        {
            // Incremental zero-clone Paradigm A workspace deployment:
            // Preserve existing clean CSVs belonging to THIS workspace so `deploy_workspace_modular`
            // rewrites ONLY dirty/missing targets and deletes obsolete ones.
            let ws_safe_id = sanitize_loc_dir_segment(&format!("ws_{}", ws.playset_id));
            let ws_dir_prefix =
                format!("lang/{WINGMAN_MODULAR_DIR}/{ws_safe_id}/").to_ascii_lowercase();

            let mut existing_ws_keys: HashSet<String> = HashSet::new();
            let mut live_lang_map: BTreeMap<String, DeployedEntry> = BTreeMap::new();
            let mut stale_other_lang: Vec<RemoveTask> = Vec::new();
            for entry in existing_lang {
                let norm_key = normalize_ledger_key(&entry.relative_path);
                live_lang_map.insert(norm_key.clone(), entry.clone());
                if norm_key.starts_with(&ws_dir_prefix) {
                    existing_ws_keys.insert(norm_key);
                } else {
                    let Some((full_path, resolved_root)) = (match resolve_ledger_entry_path(
                        &entry,
                        game_paths,
                        &effective_sights_dir,
                        &extra_sights_by_tag,
                    ) {
                        Ok(p) => p,
                        Err(err) => {
                            let remaining_lang: Vec<DeployedEntry> =
                                live_lang_map.into_values().collect();
                            persist_partial_ledger(
                                ledger,
                                &untouched_entries,
                                &live_non_lang,
                                &remaining_lang,
                                game_paths.root(),
                                &effective_sights_dir,
                                surfaces,
                                ledger_has_different_game_dir,
                            );
                            return Err(err);
                        }
                    }) else {
                        continue;
                    };
                    stale_other_lang.push(RemoveTask {
                        key: norm_key,
                        full_path,
                        relative_path: entry.relative_path,
                        surface: ManagedSurface::Lang,
                        is_dir: entry.is_dir,
                        sights_root: resolved_root,
                    });
                }
            }

            if !stale_other_lang.is_empty() {
                let (removed_results, remove_err) =
                    remove_managed_paths_batch_partial(&stale_other_lang);
                let mut lang_prune: BTreeSet<(PathBuf, ManagedSurface, Option<PathBuf>)> =
                    BTreeSet::new();
                for (task, res) in stale_other_lang.into_iter().zip(removed_results) {
                    if let Some(was_removed) = res {
                        live_lang_map.remove(&task.key);
                        if was_removed {
                            removed_paths.push(task.relative_path);
                        }
                        if let Some(parent) = task.full_path.parent() {
                            lang_prune.insert((
                                parent.to_path_buf(),
                                ManagedSurface::Lang,
                                task.sights_root,
                            ));
                        }
                    }
                }
                prune_empty_parents_batch(&lang_prune, game_paths, &effective_sights_dir);
                if let Some(err) = remove_err {
                    let remaining_lang: Vec<DeployedEntry> = live_lang_map.into_values().collect();
                    persist_partial_ledger(
                        ledger,
                        &untouched_entries,
                        &live_non_lang,
                        &remaining_lang,
                        game_paths.root(),
                        &effective_sights_dir,
                        surfaces,
                        ledger_has_different_game_dir,
                    );
                    return Err(err);
                }
            }

            let loc_report = match deploy_workspace_modular(
                &game_paths.lang_dir(),
                ws,
                &previous_managed_blk,
                options.dirty_loc_csvs.as_ref(),
            ) {
                Ok(rep) => rep,
                Err(err) => {
                    let remaining_lang: Vec<DeployedEntry> = live_lang_map.into_values().collect();
                    persist_partial_ledger(
                        ledger,
                        &untouched_entries,
                        &live_non_lang,
                        &remaining_lang,
                        game_paths.root(),
                        &effective_sights_dir,
                        surfaces,
                        ledger_has_different_game_dir,
                    );
                    return Err(err.into());
                }
            };

            let mut active_keys: HashSet<String> =
                HashSet::with_capacity(loc_report.written_relative_paths.len());
            let file_prefix = format!("{ws_safe_id}_");
            for rel in &loc_report.written_relative_paths {
                let norm_key = normalize_ledger_key(rel);
                let full = game_paths.root().join(rel);
                let byte_size = fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
                final_lang_entries.push(DeployedEntry {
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

                let was_kept_clean = existing_ws_keys.contains(&norm_key)
                    && options.dirty_loc_csvs.as_ref().is_some_and(|dirty| {
                        let fname = rel.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                        let target_csv = fname.strip_prefix(&file_prefix).unwrap_or(fname);
                        !dirty.contains(target_csv)
                    });
                if was_kept_clean {
                    kept_paths.push(rel.clone());
                } else {
                    deployed_paths.push(rel.clone());
                }
                active_keys.insert(norm_key);
            }

            for old_key in existing_ws_keys {
                if !active_keys.contains(&old_key) {
                    removed_paths.push(PathBuf::from(old_key));
                }
            }

            next_managed_blk = loc_report.mounted_blk_entries;
            next_loc_mod_ids = desired_loc_ids;
            next_loc_fingerprints = desired_loc_fingerprints;
            next_loc_overrides_fingerprint = desired_loc_overrides_fingerprint;
        } else {
            // Remove stale compiled localization CSV files first.
            let mut lang_prune: BTreeSet<(PathBuf, ManagedSurface, Option<PathBuf>)> =
                BTreeSet::new();
            let mut remaining_lang: Vec<DeployedEntry> = existing_lang.clone();
            for entry in existing_lang {
                let Some((full_path, resolved_root)) = (match resolve_ledger_entry_path(
                    &entry,
                    game_paths,
                    &effective_sights_dir,
                    &extra_sights_by_tag,
                ) {
                    Ok(p) => p,
                    Err(err) => {
                        persist_partial_ledger(
                            ledger,
                            &untouched_entries,
                            &live_non_lang,
                            &remaining_lang,
                            game_paths.root(),
                            &effective_sights_dir,
                            surfaces,
                            ledger_has_different_game_dir,
                        );
                        return Err(err);
                    }
                }) else {
                    continue;
                };
                match remove_managed_path(&full_path, entry.is_dir) {
                    Ok(was_removed) => {
                        let key = normalize_ledger_key(&entry.relative_path);
                        remaining_lang.retain(|e| normalize_ledger_key(&e.relative_path) != key);
                        if was_removed {
                            removed_paths.push(entry.relative_path.clone());
                        }
                        if let Some(parent) = full_path.parent() {
                            lang_prune.insert((
                                parent.to_path_buf(),
                                ManagedSurface::Lang,
                                resolved_root,
                            ));
                        }
                    }
                    Err(err) => {
                        prune_empty_parents_batch(&lang_prune, game_paths, &effective_sights_dir);
                        persist_partial_ledger(
                            ledger,
                            &untouched_entries,
                            &live_non_lang,
                            &remaining_lang,
                            game_paths.root(),
                            &effective_sights_dir,
                            surfaces,
                            ledger_has_different_game_dir,
                        );
                        return Err(err);
                    }
                }
            }
            prune_empty_parents_batch(&lang_prune, game_paths, &effective_sights_dir);

            if desired_locs.is_empty() {
                if !previous_managed_blk.is_empty()
                    && game_paths.localization_blk().is_file()
                    && let Err(err) =
                        undeploy_modular_overlays(&game_paths.lang_dir(), &previous_managed_blk)
                {
                    persist_partial_ledger(
                        ledger,
                        &untouched_entries,
                        &live_non_lang,
                        &remaining_lang,
                        game_paths.root(),
                        &effective_sights_dir,
                        surfaces,
                        ledger_has_different_game_dir,
                    );
                    return Err(err.into());
                }
                next_managed_blk.clear();
                next_loc_mod_ids.clear();
                next_loc_fingerprints.clear();
                next_loc_overrides_fingerprint = None;
            } else if game_paths.localization_blk().is_file() {
                let mut enabled_overlays = Vec::with_capacity(desired_locs.len());
                for loc in &desired_locs {
                    if let Some(ws) = loc.workspace.as_deref() {
                        let pure = ws.to_pure_overlay();
                        if !pure.patches.is_empty() {
                            enabled_overlays.push(pure);
                        }
                    } else {
                        match LocOverlay::load_json(&loc.json_path) {
                            Ok(ov) => enabled_overlays.push(ov),
                            Err(err) => {
                                persist_partial_ledger(
                                    ledger,
                                    &untouched_entries,
                                    &live_non_lang,
                                    &remaining_lang,
                                    game_paths.root(),
                                    &effective_sights_dir,
                                    surfaces,
                                    ledger_has_different_game_dir,
                                );
                                return Err(err.into());
                            }
                        }
                    }
                }
                // Single atomic update of localization.blk: unmounts previous entries & mounts new ones.
                let loc_report = match deploy_modular_overlays(
                    &game_paths.lang_dir(),
                    &enabled_overlays,
                    &previous_managed_blk,
                ) {
                    Ok(rep) => rep,
                    Err(err) => {
                        persist_partial_ledger(
                            ledger,
                            &untouched_entries,
                            &live_non_lang,
                            &remaining_lang,
                            game_paths.root(),
                            &effective_sights_dir,
                            surfaces,
                            ledger_has_different_game_dir,
                        );
                        return Err(err.into());
                    }
                };
                for rel in &loc_report.written_relative_paths {
                    let full = game_paths.root().join(rel);
                    let byte_size = fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
                    final_lang_entries.push(DeployedEntry {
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
                next_managed_blk = loc_report.mounted_blk_entries;
                next_loc_mod_ids = desired_loc_ids;
                next_loc_fingerprints = desired_loc_fingerprints;
                next_loc_overrides_fingerprint = desired_loc_overrides_fingerprint;
            } else {
                warnings.push(
                    "lang/localization.blk not found yet; enabled debug.testLocalization in config.blk so War Thunder generates lang/ on next launch.".to_string(),
                );
                next_managed_blk.clear();
                next_loc_mod_ids.clear();
                next_loc_fingerprints.clear();
                next_loc_overrides_fingerprint = None;
            }
        }
    }

    // Commit deployed filesystem state to `ledger` BEFORE syncing `config.blk`, so even if
    // `config.blk` fails (e.g. read-only), every file currently on disk stays tracked in `ledger`.
    let mut final_entries: Vec<DeployedEntry> = Vec::with_capacity(
        untouched_entries.len() + live_non_lang.len() + final_lang_entries.len(),
    );
    final_entries.extend(untouched_entries);
    final_entries.extend(live_non_lang.into_values());
    final_entries.extend(final_lang_entries);
    final_entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    ledger.replace_entries(final_entries)?;
    ledger.set_managed_blk_entries(next_managed_blk);
    ledger.managed_loc_mod_ids = next_loc_mod_ids;
    ledger.managed_loc_fingerprints = next_loc_fingerprints;
    ledger.loc_overrides_fingerprint = next_loc_overrides_fingerprint;
    ledger.game_dir = Some(game_paths.root().to_path_buf());
    if surfaces.contains(SurfaceMask::USER_SIGHTS) || ledger.user_sights_dir.is_none() {
        ledger.user_sights_dir = Some(effective_sights_dir.clone());
    }
    if ledger_has_different_game_dir {
        ledger.hangar_blk_managed = false;
    }

    // 8. Synchronize `config.blk` flags safely — skip completely unless SOUND_MOD | LANG | HANGAR
    // is in `surfaces`, and pass `None` for untouched flags so they are never overwritten!
    let mut config_blk_updated = false;
    let mut config_switches = None;
    let config_surfaces = SurfaceMask::SOUND_MOD | SurfaceMask::LANG | SurfaceMask::HANGAR;

    if options.sync_config_blk
        && surfaces.intersects(config_surfaces)
        && game_paths.config_blk().is_file()
    {
        let req_sound = surfaces
            .contains(SurfaceMask::SOUND_MOD)
            .then_some(has_desired_sound);
        let req_loc = surfaces
            .contains(SurfaceMask::LANG)
            .then_some(!desired_locs.is_empty());
        // Only strip `hangarBlk` if WT-Wingman itself previously set it (`hangar_blk_managed`),
        // never clobbering a player's pre-existing manual `hangarBlk`.
        let req_hangar = if surfaces.contains(SurfaceMask::HANGAR) {
            if desired_hangar_blk.is_some() {
                Some(desired_hangar_blk.clone())
            } else if previous_hangar_blk_managed {
                Some(None)
            } else {
                None
            }
        } else {
            None
        };

        // Process check was already verified at step 1; avoid duplicate OS process enumeration.
        let mgr = ConfigBlkManager::with_process_checker(game_paths.root(), AlreadyVerifiedIdle);
        let status = mgr.inspect()?;
        let sound_matches = req_sound.is_none_or(|d| {
            status.switches.enable_sound_mod == Some(d)
                || (!d && status.switches.enable_sound_mod.is_none())
        });
        let loc_matches = req_loc.is_none_or(|d| status.switches.test_localization == Some(d));
        let hangar_matches = req_hangar
            .as_ref()
            .is_none_or(|d| &status.switches.hangar_blk == d);

        if sound_matches && loc_matches && hangar_matches {
            config_blk_updated = false;
            config_switches = Some(status.switches);
        } else {
            let outcome = mgr.apply_patch(&ConfigPatchRequest {
                enable_sound_mod: req_sound,
                test_localization: req_loc,
                hangar_blk: req_hangar,
            })?;
            config_blk_updated = outcome.changed;
            config_switches = Some(outcome.switches);
        }

        if surfaces.contains(SurfaceMask::HANGAR) {
            ledger.hangar_blk_managed = desired_hangar_blk.is_some();
        }
    }

    // 9. Record active playset ID once the entire reconcile completes.
    ledger.active_playset_id = playset.map(|p| p.id.clone());

    Ok(ReconcileReport {
        active_playset_id: ledger.active_playset_id.clone(),
        is_vanilla: playset.is_none(),
        removed_paths,
        deployed_paths,
        kept_paths,
        sound_conflicts,
        sight_conflicts,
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
    if desired.surface == ManagedSurface::UserSights {
        let is_tagged_extra = existing.relative_path.components().next().is_some_and(|c| {
            c.as_os_str()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("usersights@")
        });
        if !is_tagged_extra && !same_sights_dir {
            return false;
        }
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
    } else if existing.method == DeployMethod::Symlink {
        is_file_symlink(&desired.dst_path)
            && fs::metadata(&desired.dst_path)
                .map(|m| m.is_file() && m.len() == desired.src_len)
                .unwrap_or(false)
    } else {
        !is_file_symlink(&desired.dst_path)
            && fs::metadata(&desired.dst_path)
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
    desired_loc_overrides_fingerprint: Option<&str>,
    previous_loc_mod_ids: &[String],
    previous_loc_fingerprints: &[String],
    previous_loc_overrides_fingerprint: Option<&str>,
    previous_managed_blk: &[String],
    existing_lang: &[DeployedEntry],
) -> bool {
    if desired_loc_ids.is_empty() {
        return existing_lang.is_empty() && previous_managed_blk.is_empty();
    }
    if !same_game_dir
        || previous_loc_mod_ids != desired_loc_ids
        || previous_loc_fingerprints != desired_loc_fingerprints
        || (desired_loc_overrides_fingerprint.is_some()
            && previous_loc_overrides_fingerprint != desired_loc_overrides_fingerprint)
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

#[allow(clippy::too_many_arguments)]
fn persist_partial_ledger(
    ledger: &mut DeploymentLedger,
    untouched_entries: &[DeployedEntry],
    live_non_lang: &BTreeMap<String, DeployedEntry>,
    live_lang: &[DeployedEntry],
    game_root: &Path,
    effective_sights_dir: &Path,
    surfaces: SurfaceMask,
    detached_from_old_game_dir: bool,
) {
    let mut reconstructed =
        Vec::with_capacity(untouched_entries.len() + live_non_lang.len() + live_lang.len());
    reconstructed.extend(untouched_entries.iter().cloned());
    reconstructed.extend(live_non_lang.values().cloned());
    reconstructed.extend(live_lang.iter().cloned());
    reconstructed.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    if ledger.replace_entries(reconstructed).is_ok() {
        ledger.game_dir = Some(game_root.to_path_buf());
        if surfaces.contains(SurfaceMask::USER_SIGHTS) || ledger.user_sights_dir.is_none() {
            ledger.user_sights_dir = Some(effective_sights_dir.to_path_buf());
        }
        if detached_from_old_game_dir {
            ledger.managed_blk_entries.clear();
            ledger.managed_loc_mod_ids.clear();
            ledger.managed_loc_fingerprints.clear();
            ledger.loc_overrides_fingerprint = None;
            ledger.hangar_blk_managed = false;
        }
    }
}

/// Returns `true` if `relative_path` is directly tracked in `existing_non_lang` OR lies beneath
/// an already-managed directory entry (e.g. a directory junction transitioning to file-level deploy).
fn is_owned_by_existing_entry(
    relative_path: &Path,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
) -> bool {
    let key = normalize_ledger_key(relative_path);
    if existing_non_lang.contains_key(&key) {
        return true;
    }
    let mut cur = relative_path.parent();
    while let Some(parent) = cur {
        if parent.as_os_str().is_empty() {
            break;
        }
        let parent_key = normalize_ledger_key(parent);
        if existing_non_lang.get(&parent_key).is_some_and(|e| e.is_dir) {
            return true;
        }
        cur = parent.parent();
    }
    false
}

fn remove_managed_paths_batch_partial(
    tasks: &[RemoveTask],
) -> (Vec<Option<bool>>, Option<ModsError>) {
    if tasks.len() < PARALLEL_DEPLOY_THRESHOLD {
        let mut results = vec![None; tasks.len()];
        for (idx, task) in tasks.iter().enumerate() {
            match remove_managed_path(&task.full_path, task.is_dir) {
                Ok(removed) => results[idx] = Some(removed),
                Err(err) => return (results, Some(err)),
            }
        }
        return (results, None);
    }

    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, MAX_DEPLOY_THREADS)
        .min(tasks.len());

    let next_idx = AtomicUsize::new(0);
    let aborted = AtomicBool::new(false);

    let worker_outputs: Vec<Vec<(usize, Result<bool, ModsError>)>> = std::thread::scope(|scope| {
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
                        match remove_managed_path(&task.full_path, task.is_dir) {
                            Ok(removed) => local.push((idx, Ok(removed))),
                            Err(err) => {
                                aborted.store(true, Ordering::Relaxed);
                                local.push((idx, Err(err)));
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
            .map(|h| h.join().expect("remove worker thread panicked"))
            .collect()
    });

    let mut ordered: Vec<Option<bool>> = vec![None; tasks.len()];
    let mut first_error: Option<ModsError> = None;
    for chunk in worker_outputs {
        for (idx, res) in chunk {
            match res {
                Ok(removed) => ordered[idx] = Some(removed),
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
    }

    (ordered, first_error)
}

fn deploy_files_batch_partial(
    tasks: &[DesiredEntry],
    hints: &[FileDeployHint],
    link_strategy: LinkStrategy,
) -> (Vec<Option<DeployedLinkMethod>>, Option<ModsError>) {
    if tasks.len() < PARALLEL_DEPLOY_THRESHOLD {
        let mut results = vec![None; tasks.len()];
        for (idx, (task, hint)) in tasks.iter().zip(hints).enumerate() {
            match deploy_single_file_resolved(
                &task.src_path,
                &task.dst_path,
                link_strategy,
                hint.same_volume,
                hint.allow_file_symlink,
                task.src_len,
                task.src_mtime_secs,
                hint.cache_path.as_deref(),
            ) {
                Ok(method) => results[idx] = Some(method),
                Err(err) => return (results, Some(err)),
            }
        }
        return (results, None);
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
                            let hint = &hints[idx];
                            match deploy_single_file_resolved(
                                &task.src_path,
                                &task.dst_path,
                                link_strategy,
                                hint.same_volume,
                                hint.allow_file_symlink,
                                task.src_len,
                                task.src_mtime_secs,
                                hint.cache_path.as_deref(),
                            ) {
                                Ok(method) => local.push((idx, Ok(method))),
                                Err(err) => {
                                    aborted.store(true, Ordering::Relaxed);
                                    local.push((idx, Err(err)));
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
    let mut first_error: Option<ModsError> = None;
    for chunk in worker_outputs {
        for (idx, res) in chunk {
            match res {
                Ok(method) => ordered[idx] = Some(method),
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
    }

    (ordered, first_error)
}

#[allow(clippy::too_many_arguments)]
fn deploy_single_file_resolved(
    src: &Path,
    dst: &Path,
    link_strategy: LinkStrategy,
    same_volume: bool,
    allow_file_symlink: bool,
    expected_len: u64,
    src_mtime_secs: Option<u64>,
    cache_path: Option<&Path>,
) -> Result<DeployedLinkMethod, ModsError> {
    if link_strategy == LinkStrategy::AutoHardlink
        && !same_volume
        && !allow_file_symlink
        && let Some(cached) = cache_path
        && let Ok(method) =
            deploy_via_cross_volume_cache(src, dst, cached, expected_len, src_mtime_secs)
    {
        return Ok(method);
    }

    Ok(deploy_file_with_hints(
        src,
        dst,
        link_strategy,
        same_volume,
        allow_file_symlink,
        expected_len,
    )?)
}

/// Mirrors `src` into a same-volume `cache_path` (skipping the copy whenever `cache_path` already
/// matches `expected_len` and `src_mtime_secs`) and hardlinks `cache_path` -> `dst`.
fn deploy_via_cross_volume_cache(
    src: &Path,
    dst: &Path,
    cache_path: &Path,
    expected_len: u64,
    src_mtime_secs: Option<u64>,
) -> Result<DeployedLinkMethod, ModsError> {
    let cache_hit = fs::metadata(cache_path)
        .map(|m| {
            m.is_file()
                && m.len() == expected_len
                && src_mtime_secs.is_some()
                && metadata_mtime_secs(&m) == src_mtime_secs
        })
        .unwrap_or(false);

    if !cache_hit {
        let parent = cache_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if !parent.is_dir() {
            fs::create_dir_all(parent).map_err(|e| ModsError::io(parent, e))?;
        }
        let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".cache-tmp-{}-{seq}", std::process::id()));
        let copied = fs::copy(src, &tmp_path).map_err(|e| ModsError::io(&tmp_path, e))?;
        if copied != expected_len {
            let _ = fs::remove_file(&tmp_path);
            return Err(ModsError::io(
                &tmp_path,
                std::io::Error::other(format!(
                    "cross-volume cache copy size mismatch: expected {expected_len}, got {copied}"
                )),
            ));
        }
        if let Some(secs) = src_mtime_secs
            && let Ok(file) = fs::OpenOptions::new().write(true).open(&tmp_path)
        {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(secs));
        }
        if cache_path.symlink_metadata().is_ok() {
            let _ = fs::remove_file(cache_path);
        }
        if let Err(err) = fs::rename(&tmp_path, cache_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(ModsError::io(cache_path, err));
        }
    }

    if dst.symlink_metadata().is_ok() {
        let _ = fs::remove_file(dst);
    }
    fs::hard_link(cache_path, dst).map_err(|e| ModsError::io(dst, e))?;
    Ok(DeployedLinkMethod::Hardlink)
}

fn cache_entry_path(cache_dir: &Path, mod_id: &str, relative_path: &Path) -> PathBuf {
    let safe_mod = sanitize_loc_dir_segment(mod_id);
    let norm_rel = normalize_ledger_key(relative_path);
    let hash = fnv1a_64(norm_rel.as_bytes());
    let file_name = relative_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(sanitize_loc_dir_segment)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "asset".to_string());
    cache_dir
        .join(safe_mod)
        .join(format!("{hash:016x}_{file_name}"))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn sanitize_loc_dir_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "mod".to_string()
    } else {
        cleaned
    }
}

struct PreparedSight<'a> {
    sight: &'a SightRecord,
    has_subdir_layout: bool,
    selected_filter: Option<BTreeSet<String>>,
    /// Direct child directories `(dir_name, full_path, metadata)` when `has_subdir_layout`.
    target_dirs: Vec<(String, PathBuf, fs::Metadata)>,
    /// Loose top-level `.blk` files directly under `sight.stored_path`.
    top_level_blks: Vec<(PathBuf, u64, Option<u64>)>,
}

fn build_sights_roots(
    primary_sights_dir: &Path,
    extra_user_sights_dirs: &[PathBuf],
) -> (Vec<(PathBuf, String)>, HashMap<String, PathBuf>) {
    let mut roots = Vec::with_capacity(1 + extra_user_sights_dirs.len());
    let mut seen: HashSet<String> = HashSet::new();
    let mut extra_by_tag: HashMap<String, PathBuf> = HashMap::new();

    let primary_norm = normalize_sights_root_key(primary_sights_dir);
    seen.insert(primary_norm);
    roots.push((primary_sights_dir.to_path_buf(), "UserSights".to_owned()));

    for extra in extra_user_sights_dirs {
        let norm = normalize_sights_root_key(extra);
        if norm.is_empty() || !seen.insert(norm.clone()) {
            continue;
        }
        let tag = format!("UserSights@{:016x}", fnv1a_64(norm.as_bytes()));
        extra_by_tag.insert(tag.to_ascii_lowercase(), extra.clone());
        roots.push((extra.clone(), tag));
    }

    (roots, extra_by_tag)
}

fn normalize_sights_root_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn plan_all_sights(
    enabled_sight_ids: &[String],
    lib_lookup: &LibraryLookup<'_>,
    all_sights_roots: &[(PathBuf, String)],
    link_strategy: LinkStrategy,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
    desired_map: &mut BTreeMap<String, DesiredEntry>,
    warnings: &mut Vec<String>,
) -> Result<(), ModsError> {
    if enabled_sight_ids.is_empty() || all_sights_roots.is_empty() {
        return Ok(());
    }

    // Pass 1: inspect top-level layouts and count how many enabled sights claim each `<target>`.
    let mut prepared: Vec<PreparedSight<'_>> = Vec::with_capacity(enabled_sight_ids.len());
    let mut target_claim_counts: HashMap<String, usize> = HashMap::new();

    for sight_id in enabled_sight_ids {
        let Some(sight) = lib_lookup.get_sight(sight_id) else {
            warnings.push(format!("Skipped missing sight mod in library: {sight_id}"));
            continue;
        };
        if !sight.stored_path.is_dir() {
            warnings.push(format!(
                "Sight library directory missing on disk: {}",
                sight.stored_path.display()
            ));
            continue;
        }

        let mut entries: Vec<fs::DirEntry> = fs::read_dir(&sight.stored_path)
            .map_err(|e| ModsError::io(&sight.stored_path, e))?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(fs::DirEntry::file_name);

        let mut target_dirs: Vec<(String, PathBuf, fs::Metadata)> = Vec::new();
        let mut top_level_blks: Vec<(PathBuf, u64, Option<u64>)> = Vec::new();

        for entry in entries {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if let Some(name) = entry.file_name().to_str()
                    && let Ok(meta) = entry.metadata()
                {
                    target_dirs.push((name.to_owned(), path, meta));
                }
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
                top_level_blks.push((path, len, mtime));
            }
        }

        let has_subdir_layout = if sight.has_usersights_structure {
            !target_dirs.is_empty()
        } else {
            target_dirs
                .iter()
                .any(|(_, dir, _)| has_any_blk_in_dir(dir))
        };

        let selected_filter: Option<BTreeSet<String>> = sight.selected_targets.as_ref().map(|vs| {
            vs.iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        });

        let mut claimed_by_this_sight: HashSet<String> = HashSet::new();
        if has_subdir_layout {
            for (name, _, _) in &target_dirs {
                let lower = name.to_ascii_lowercase();
                if selected_filter
                    .as_ref()
                    .is_none_or(|allowed| allowed.contains(&lower))
                {
                    claimed_by_this_sight.insert(lower);
                }
            }
        } else {
            match &sight.scope {
                SightScope::AllTanks => {
                    claimed_by_this_sight.insert("all_tanks".to_string());
                }
                SightScope::Vehicles(vs) => {
                    for v in vs {
                        claimed_by_this_sight.insert(v.to_ascii_lowercase());
                    }
                }
            }
        }

        for target in claimed_by_this_sight {
            *target_claim_counts.entry(target).or_insert(0) += 1;
        }

        prepared.push(PreparedSight {
            sight,
            has_subdir_layout,
            selected_filter,
            target_dirs,
            top_level_blks,
        });
    }

    // Pass 2: plan exclusive structured sight target subdirs as single directory junctions;
    // fall back cleanly to file-level planning for shared targets, unmanaged collisions, or AlwaysCopy.
    let mut junction_support_cache: HashMap<(PathBuf, PathBuf), bool> = HashMap::new();

    for (sights_root, ledger_prefix) in all_sights_roots {
        for prep in &prepared {
            if prep.has_subdir_layout {
                let allow_junction = if link_strategy == LinkStrategy::AutoHardlink {
                    let anchor = prep
                        .sight
                        .stored_path
                        .parent()
                        .unwrap_or(&prep.sight.stored_path)
                        .to_path_buf();
                    *junction_support_cache
                        .entry((anchor, sights_root.clone()))
                        .or_insert_with(|| {
                            can_create_directory_junction(&prep.sight.stored_path, sights_root)
                        })
                } else {
                    false
                };

                for (dir_name, dir_path, dir_meta) in &prep.target_dirs {
                    let target_lower = dir_name.to_ascii_lowercase();
                    if prep
                        .selected_filter
                        .as_ref()
                        .is_some_and(|allowed| !allowed.contains(&target_lower))
                    {
                        continue;
                    }

                    let is_exclusive =
                        target_claim_counts.get(&target_lower).copied().unwrap_or(0) == 1;
                    let ledger_dir_rel = PathBuf::from(ledger_prefix).join(dir_name);
                    let dst_dir = sights_root.join(dir_name);

                    if is_exclusive
                        && allow_junction
                        && is_target_dir_safe_for_junction(
                            &dst_dir,
                            &ledger_dir_rel,
                            existing_non_lang,
                        )
                        && has_any_blk_in_dir(dir_path)
                    {
                        let key = normalize_ledger_key(&ledger_dir_rel);
                        desired_map.entry(key).or_insert_with(|| DesiredEntry {
                            relative_path: ledger_dir_rel,
                            dst_path: dst_dir,
                            src_path: dir_path.clone(),
                            surface: ManagedSurface::UserSights,
                            mod_id: prep.sight.id.clone(),
                            is_dir: true,
                            src_len: 0,
                            src_mtime_secs: metadata_mtime_secs(dir_meta),
                            sights_root: Some(sights_root.clone()),
                        });
                    } else {
                        let mut blk_files = Vec::new();
                        collect_blk_files_with_meta(dir_path, &mut blk_files)?;
                        for (src, len, mtime) in blk_files {
                            let Ok(sub_rel) = src.strip_prefix(&prep.sight.stored_path) else {
                                continue;
                            };
                            let ledger_rel = PathBuf::from(ledger_prefix).join(sub_rel);
                            let key = normalize_ledger_key(&ledger_rel);
                            if desired_map.contains_key(&key) {
                                continue;
                            }
                            let dst = sights_root.join(sub_rel);
                            if !is_owned_by_existing_entry(&ledger_rel, existing_non_lang)
                                && (dst.exists() || dst.symlink_metadata().is_ok())
                            {
                                warnings.push(format!(
                                    "Skipped sight file {} because an unmanaged file already exists at {}",
                                    ledger_rel.display(),
                                    dst.display()
                                ));
                                continue;
                            }
                            desired_map.insert(
                                key,
                                DesiredEntry {
                                    relative_path: ledger_rel,
                                    dst_path: dst,
                                    src_path: src,
                                    surface: ManagedSurface::UserSights,
                                    mod_id: prep.sight.id.clone(),
                                    is_dir: false,
                                    src_len: len,
                                    src_mtime_secs: mtime,
                                    sights_root: Some(sights_root.clone()),
                                },
                            );
                        }
                    }
                }

                // Loose top-level `.blk` files (outside any target subdir).
                if prep.selected_filter.is_none() {
                    for (src, len, mtime) in &prep.top_level_blks {
                        let Ok(sub_rel) = src.strip_prefix(&prep.sight.stored_path) else {
                            continue;
                        };
                        let ledger_rel = PathBuf::from(ledger_prefix).join(sub_rel);
                        let key = normalize_ledger_key(&ledger_rel);
                        if desired_map.contains_key(&key) {
                            continue;
                        }
                        let dst = sights_root.join(sub_rel);
                        if !is_owned_by_existing_entry(&ledger_rel, existing_non_lang)
                            && (dst.exists() || dst.symlink_metadata().is_ok())
                        {
                            warnings.push(format!(
                                "Skipped sight file {} because an unmanaged file already exists at {}",
                                ledger_rel.display(),
                                dst.display()
                            ));
                            continue;
                        }
                        desired_map.insert(
                            key,
                            DesiredEntry {
                                relative_path: ledger_rel,
                                dst_path: dst,
                                src_path: src.clone(),
                                surface: ManagedSurface::UserSights,
                                mod_id: prep.sight.id.clone(),
                                is_dir: false,
                                src_len: *len,
                                src_mtime_secs: *mtime,
                                sights_root: Some(sights_root.clone()),
                            },
                        );
                    }
                }
            } else {
                let targets: Vec<String> = match &prep.sight.scope {
                    SightScope::AllTanks => vec!["all_tanks".to_string()],
                    SightScope::Vehicles(vs) => vs.clone(),
                };

                let blk_files = if prep.target_dirs.is_empty() {
                    prep.top_level_blks.clone()
                } else {
                    let mut all = Vec::new();
                    collect_blk_files_with_meta(&prep.sight.stored_path, &mut all)?;
                    all
                };

                for target in targets {
                    for (src, len, mtime) in &blk_files {
                        let Some(fname) = src.file_name() else {
                            continue;
                        };
                        let sub_rel = PathBuf::from(&target).join(fname);
                        let ledger_rel = PathBuf::from(ledger_prefix).join(&sub_rel);
                        let key = normalize_ledger_key(&ledger_rel);
                        if desired_map.contains_key(&key) {
                            continue;
                        }
                        let dst = sights_root.join(&sub_rel);
                        if !is_owned_by_existing_entry(&ledger_rel, existing_non_lang)
                            && (dst.exists() || dst.symlink_metadata().is_ok())
                        {
                            warnings.push(format!(
                                "Skipped sight file {} because an unmanaged file already exists at {}",
                                ledger_rel.display(),
                                dst.display()
                            ));
                            continue;
                        }
                        desired_map.insert(
                            key,
                            DesiredEntry {
                                relative_path: ledger_rel,
                                dst_path: dst,
                                src_path: src.clone(),
                                surface: ManagedSurface::UserSights,
                                mod_id: prep.sight.id.clone(),
                                is_dir: false,
                                src_len: *len,
                                src_mtime_secs: *mtime,
                                sights_root: Some(sights_root.clone()),
                            },
                        );
                    }
                }
            }
        }
    }

    Ok(())
}

/// Returns `true` when `dst` can safely be replaced with a managed directory junction without
/// ever clobbering an unmanaged player directory or unmanaged files.
fn is_target_dir_safe_for_junction(
    dst: &Path,
    ledger_dir_rel: &Path,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
) -> bool {
    let dir_key = normalize_ledger_key(ledger_dir_rel);
    if existing_non_lang.get(&dir_key).is_some_and(|e| e.is_dir) {
        return true;
    }
    if dst.symlink_metadata().is_err() {
        return true;
    }
    if !dst.is_dir() || is_directory_junction(dst) {
        return false;
    }
    let mut managed_count = 0usize;
    dir_all_entries_managed(dst, ledger_dir_rel, existing_non_lang, &mut managed_count)
        && managed_count > 0
}

fn dir_all_entries_managed(
    disk_dir: &Path,
    ledger_rel: &Path,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
    managed_count: &mut usize,
) -> bool {
    let Ok(entries) = fs::read_dir(disk_dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let child_path = entry.path();
        let child_rel = ledger_rel.join(entry.file_name());
        let Ok(ft) = entry.file_type() else {
            return false;
        };
        if ft.is_dir() {
            let before = *managed_count;
            if !dir_all_entries_managed(&child_path, &child_rel, existing_non_lang, managed_count)
                || *managed_count == before
            {
                return false;
            }
        } else {
            let key = normalize_ledger_key(&child_rel);
            if existing_non_lang.contains_key(&key) {
                *managed_count += 1;
            } else {
                return false;
            }
        }
    }
    true
}

fn has_any_blk_in_dir(dir: &Path) -> bool {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return false;
    };
    for entry in read_dir.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("blk"))
        {
            return true;
        }
        if ft.is_dir() && has_any_blk_in_dir(&path) {
            return true;
        }
    }
    false
}

fn plan_hangar_record(
    hangar: &HangarRecord,
    game_paths: &GamePaths,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
    untouched_non_lang: &BTreeMap<String, DeployedEntry>,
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
        let key = normalize_ledger_key(&rel_buf);

        if let Some(other) = untouched_non_lang.get(&key) {
            warnings.push(format!(
                "Skipped hangar {} because {} is already managed by active {:?} mod {}",
                hangar.display_name,
                rel_buf.display(),
                other.surface,
                other.mod_id
            ));
            return Ok(None);
        }

        if let Some(other) = desired_map.get(&key) {
            warnings.push(format!(
                "Skipped hangar {} because {} is already claimed by active {:?} mod {}",
                hangar.display_name,
                rel_buf.display(),
                other.surface,
                other.mod_id
            ));
            return Ok(None);
        }

        if !is_owned_by_existing_entry(&rel_buf, existing_non_lang)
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
                sights_root: None,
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
    link_strategy: LinkStrategy,
    existing_non_lang: &BTreeMap<String, DeployedEntry>,
    untouched_non_lang: &BTreeMap<String, DeployedEntry>,
    desired_map: &mut BTreeMap<String, DesiredEntry>,
    warnings: &mut Vec<String>,
) -> Result<(), ModsError> {
    let Ok(dir_meta) = fs::metadata(&mission.stored_path) else {
        warnings.push(format!(
            "Mission library directory missing on disk: {}",
            mission.stored_path.display()
        ));
        return Ok(());
    };
    if !dir_meta.is_dir() {
        warnings.push(format!(
            "Mission library directory missing on disk: {}",
            mission.stored_path.display()
        ));
        return Ok(());
    }

    // Fast cross-volume junction path when the mission has NO `content/` subtree inside
    // `stored_path` (so junctioning `stored_path` -> `UserMissions/<mission.id>` never exposes
    // `content/` under `UserMissions/`).
    if !mission.has_custom_content
        && link_strategy == LinkStrategy::AutoHardlink
        && can_create_directory_junction(&mission.stored_path, game_paths.root())
    {
        let mut has_any_entry = false;
        let mut has_content_dir = false;
        if let Ok(read_dir) = fs::read_dir(&mission.stored_path) {
            for entry in read_dir.filter_map(Result::ok) {
                has_any_entry = true;
                if entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("content")
                {
                    has_content_dir = true;
                    break;
                }
            }
        }

        if has_any_entry && !has_content_dir {
            let rel = PathBuf::from("UserMissions").join(&mission.id);
            let dst = game_paths.root().join(&rel);
            ensure_allowed_game_path(game_paths, &dst)?;
            if is_target_dir_safe_for_junction(&dst, &rel, existing_non_lang) {
                let key = normalize_ledger_key(&rel);
                desired_map.insert(
                    key,
                    DesiredEntry {
                        relative_path: rel,
                        dst_path: dst,
                        src_path: mission.stored_path.clone(),
                        surface: ManagedSurface::UserMissions,
                        mod_id: mission.id.clone(),
                        is_dir: true,
                        src_len: mission.byte_size,
                        src_mtime_secs: metadata_mtime_secs(&dir_meta),
                        sights_root: None,
                    },
                );
                return Ok(());
            }
        }
    }

    let mut files = Vec::new();
    collect_all_files_with_meta(&mission.stored_path, &mut files)?;

    let mut planned: Vec<(String, DesiredEntry)> = Vec::with_capacity(files.len());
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
        let key = normalize_ledger_key(&wt_rel);

        if let Some(other) = untouched_non_lang.get(&key) {
            warnings.push(format!(
                "Skipped mission {} because {} is already managed by active {:?} mod {}",
                mission.display_name,
                wt_rel.display(),
                other.surface,
                other.mod_id
            ));
            return Ok(());
        }

        if let Some(other) = desired_map.get(&key) {
            warnings.push(format!(
                "Skipped mission {} because {} is already claimed by active {:?} mod {}",
                mission.display_name,
                wt_rel.display(),
                other.surface,
                other.mod_id
            ));
            return Ok(());
        }

        if !is_owned_by_existing_entry(&wt_rel, existing_non_lang)
            && (dst.exists() || dst.symlink_metadata().is_ok())
        {
            warnings.push(format!(
                "Skipped mission {} because an unmanaged file already exists at {}",
                mission.display_name,
                dst.display()
            ));
            return Ok(());
        }

        planned.push((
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
                sights_root: None,
            },
        ));
    }

    for (key, entry) in planned {
        desired_map.insert(key, entry);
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

fn resolve_ledger_entry_path(
    entry: &DeployedEntry,
    game_paths: &GamePaths,
    effective_sights_dir: &Path,
    extra_sights_by_tag: &HashMap<String, PathBuf>,
) -> Result<Option<(PathBuf, Option<PathBuf>)>, ModsError> {
    if entry.surface == ManagedSurface::UserSights {
        let mut comps = entry.relative_path.components();
        if let Some(Component::Normal(first)) = comps.next() {
            let first_lower = first.to_string_lossy().to_ascii_lowercase();
            if first_lower == "usersights" {
                let rest = comps.as_path();
                let full = effective_sights_dir.join(rest);
                if !full.starts_with(effective_sights_dir) {
                    return Err(ModsError::UnsafeTargetPath(full));
                }
                return Ok(Some((full, Some(effective_sights_dir.to_path_buf()))));
            }
            if first_lower.starts_with("usersights@") {
                let Some(extra_root) = extra_sights_by_tag.get(&first_lower) else {
                    return Ok(None);
                };
                let rest = comps.as_path();
                let full = extra_root.join(rest);
                if !full.starts_with(extra_root) {
                    return Err(ModsError::UnsafeTargetPath(full));
                }
                return Ok(Some((full, Some(extra_root.clone()))));
            }
        }
        let full = effective_sights_dir.join(&entry.relative_path);
        if !full.starts_with(effective_sights_dir) {
            return Err(ModsError::UnsafeTargetPath(full));
        }
        return Ok(Some((full, Some(effective_sights_dir.to_path_buf()))));
    }

    let full = game_paths.root().join(&entry.relative_path);
    ensure_allowed_game_path(game_paths, &full)?;
    Ok(Some((full, None)))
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
    if is_file_symlink(path) {
        fs::remove_file(path).map_err(|e| ModsError::io(path, e))?;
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
    parents: &BTreeSet<(PathBuf, ManagedSurface, Option<PathBuf>)>,
    game_paths: &GamePaths,
    effective_sights_dir: &Path,
) {
    // Sort deepest paths first so child directories are removed before their parents.
    let mut ordered: Vec<&(PathBuf, ManagedSurface, Option<PathBuf>)> = parents.iter().collect();
    ordered.sort_by_key(|(a, _, _)| std::cmp::Reverse(a.components().count()));

    for (start_dir, surface, sights_root) in ordered {
        let stop_root = match surface {
            ManagedSurface::UserSkins => game_paths.user_skins_dir(),
            ManagedSurface::SoundMod => game_paths.sound_mod_dir(),
            ManagedSurface::UserSights => sights_root
                .clone()
                .unwrap_or_else(|| effective_sights_dir.to_path_buf()),
            ManagedSurface::Lang => game_paths.lang_dir(),
            ManagedSurface::Hangar => {
                let content_dir = game_paths.content_dir();
                let user_missions_dir = game_paths.user_missions_dir();
                if start_dir.starts_with(&content_dir) {
                    content_dir
                } else if start_dir.starts_with(&user_missions_dir) {
                    user_missions_dir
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
        DeployedLinkMethod::FileSymlink => DeployMethod::Symlink,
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn cross_volume_cache_pool_mirrors_once_and_reuses_hardlink_across_toggles() {
        let tmp = TempDir::new().unwrap();
        let src_dir = tmp.path().join("lib");
        let cache_dir = tmp.path().join("cache");
        let dst_dir = tmp.path().join("wt/sound/mod");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src = src_dir.join("crew.bank");
        let payload = b"CROSS_VOLUME_AUDIO_BANK_BYTES";
        fs::write(&src, payload).unwrap();
        let src_meta = fs::metadata(&src).unwrap();
        let src_mtime = metadata_mtime_secs(&src_meta);

        let rel = PathBuf::from("sound/mod/crew.bank");
        let cached = cache_entry_path(&cache_dir, "sound-1", &rel);
        let dst = dst_dir.join("crew.bank");

        // 1. Simulated cross-volume deploy (same_volume = false, allow_file_symlink = false):
        // copies into cache_dir once and hardlinks cache_dir -> dst.
        let m1 = deploy_single_file_resolved(
            &src,
            &dst,
            LinkStrategy::AutoHardlink,
            false,
            false,
            payload.len() as u64,
            src_mtime,
            Some(&cached),
        )
        .unwrap();
        assert_eq!(m1, DeployedLinkMethod::Hardlink);
        assert!(cached.is_file());
        assert_eq!(fs::read(&dst).unwrap(), payload);

        // Mutate the cached file's contents IN PLACE while preserving length & mtime so we can
        // prove the second deploy gets a cache HIT (zero copy from src!) and hardlinks `cached`.
        let sentinel = b"CACHED_HARDLINK_SENTINEL_DATA";
        assert_eq!(sentinel.len(), payload.len());
        fs::write(&cached, sentinel).unwrap();
        if let Some(secs) = src_mtime {
            let f = fs::OpenOptions::new().write(true).open(&cached).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        }

        // 2. Simulate Vanilla toggle (remove dst) and re-enable playset: must reuse cached file!
        fs::remove_file(&dst).unwrap();
        let m2 = deploy_single_file_resolved(
            &src,
            &dst,
            LinkStrategy::AutoHardlink,
            false,
            false,
            payload.len() as u64,
            src_mtime,
            Some(&cached),
        )
        .unwrap();
        assert_eq!(m2, DeployedLinkMethod::Hardlink);
        assert_eq!(
            fs::read(&dst).unwrap(),
            sentinel,
            "second deploy must hardlink existing cache entry without re-copying from src"
        );

        // 3. Changing src length invalidates cache and refreshes cleanly.
        let updated = b"UPDATED_AUDIO_BANK_PAYLOAD_LONGER";
        fs::write(&src, updated).unwrap();
        let new_mtime = metadata_mtime_secs(&fs::metadata(&src).unwrap());
        let m3 = deploy_single_file_resolved(
            &src,
            &dst,
            LinkStrategy::AutoHardlink,
            false,
            false,
            updated.len() as u64,
            new_mtime,
            Some(&cached),
        )
        .unwrap();
        assert_eq!(m3, DeployedLinkMethod::Hardlink);
        assert_eq!(fs::read(&dst).unwrap(), updated);
        assert_eq!(fs::read(&cached).unwrap(), updated);
    }

    #[test]
    fn multi_uid_user_sights_deployment_and_vanilla_cleanup() {
        let tmp = TempDir::new().unwrap();
        let game_root = tmp.path().join("wt");
        let uid1_sights = tmp.path().join("saves/111111/production/UserSights");
        let uid2_sights = tmp.path().join("saves/222222/production/UserSights");
        let sight1_dir = tmp.path().join("lib/sights/sight-1");
        let sight2_dir = tmp.path().join("lib/sights/sight-2");

        fs::create_dir_all(&game_root).unwrap();
        fs::create_dir_all(&uid1_sights).unwrap();
        fs::create_dir_all(&uid2_sights).unwrap();
        fs::create_dir_all(&sight1_dir).unwrap();
        fs::create_dir_all(&sight2_dir).unwrap();

        fs::write(sight1_dir.join("shared.blk"), "thousandth:t=\"ussr\"\n").unwrap();
        fs::write(sight2_dir.join("shared.blk"), "thousandth:t=\"nato\"\n").unwrap();
        fs::write(sight2_dir.join("second.blk"), "thousandth:t=\"nato\"\n").unwrap();

        let mut library = ModLibrary::default();
        library.upsert_sight(SightRecord {
            id: "sight-1".to_owned(),
            display_name: "Sight One".to_owned(),
            stored_path: sight1_dir,
            byte_size: 20,
            imported_at: 1,
            blk_files: vec!["shared.blk".to_owned()],
            scope: SightScope::AllTanks,
            has_usersights_structure: false,
            selected_targets: None,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: Vec::new(),
            source_url: None,
        });
        library.upsert_sight(SightRecord {
            id: "sight-2".to_owned(),
            display_name: "Sight Two".to_owned(),
            stored_path: sight2_dir,
            byte_size: 40,
            imported_at: 1,
            blk_files: vec!["shared.blk".to_owned(), "second.blk".to_owned()],
            scope: SightScope::AllTanks,
            has_usersights_structure: false,
            selected_targets: None,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: Vec::new(),
            source_url: None,
        });

        let mut playset = Playset::new("ps-multi", "Multi UID");
        playset.enabled_sights = vec!["sight-1".to_owned(), "sight-2".to_owned()];

        let game_paths = GamePaths::new(game_root);
        let mut ledger = DeploymentLedger::default();
        let opts = ReconcileOptions {
            strategy: DeployStrategy::AlwaysCopy,
            user_sights_dir: Some(uid1_sights.clone()),
            extra_user_sights_dirs: vec![uid2_sights.clone(), uid1_sights.clone()],
            sync_config_blk: false,
            surfaces: SurfaceMask::USER_SIGHTS,
            ..ReconcileOptions::default()
        };

        // 1. Deploy to both UID UserSights roots and report sight conflict.
        let report1 = reconcile_playset(
            Some(&playset),
            &game_paths,
            &library,
            &mut ledger,
            &AlreadyVerifiedIdle,
            &opts,
        )
        .unwrap();

        assert_eq!(report1.sight_conflicts.len(), 1);
        assert_eq!(report1.sight_conflicts[0].winner_mod_id, "sight-1");
        assert_eq!(
            report1.sight_conflicts[0].overridden_mod_ids,
            vec!["sight-2".to_owned()]
        );

        for root in [&uid1_sights, &uid2_sights] {
            let shared = root.join("all_tanks/shared.blk");
            let second = root.join("all_tanks/second.blk");
            assert!(shared.is_file(), "missing {}", shared.display());
            assert!(second.is_file(), "missing {}", second.display());
            assert_eq!(
                fs::read_to_string(&shared).unwrap(),
                "thousandth:t=\"ussr\"\n"
            );
        }
        // Ledger tracks 4 distinct entries (2 per UID root; duplicate uid1 deduplicated).
        assert_eq!(ledger.entries.len(), 4);

        // 2. Re-reconciling unchanged playset keeps all 4 entries with zero re-deploy.
        let report2 = reconcile_playset(
            Some(&playset),
            &game_paths,
            &library,
            &mut ledger,
            &AlreadyVerifiedIdle,
            &opts,
        )
        .unwrap();
        assert!(report2.deployed_paths.is_empty());
        assert!(report2.removed_paths.is_empty());
        assert_eq!(report2.kept_paths.len(), 4);

        // 3. Vanilla rollback cleans up BOTH UID UserSights roots cleanly.
        let report3 = reconcile_playset(
            None,
            &game_paths,
            &library,
            &mut ledger,
            &AlreadyVerifiedIdle,
            &opts,
        )
        .unwrap();
        assert_eq!(report3.removed_paths.len(), 4);
        assert!(ledger.entries.is_empty());
        for root in [&uid1_sights, &uid2_sights] {
            assert!(!root.join("all_tanks/shared.blk").exists());
            assert!(!root.join("all_tanks/second.blk").exists());
            assert!(root.is_dir(), "UID UserSights root itself must remain");
        }
    }
}
