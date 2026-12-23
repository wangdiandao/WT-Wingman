use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::ops::{BitOr, BitOrAssign};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use wingman_blk::{
    HangarParamPatch, SightGeometry, SightParamPatch, decode_blk_bytes, parse_blk,
    patch_hangar_params as blk_patch_hangar_params, patch_mission_player_unit,
    patch_sight_params as blk_patch_sight_params,
};
use wingman_config::{
    BackupExportOptions, BackupExportReport, BackupImportReport, ConfigStore, DataPaths,
    DeployStrategy, DetectedGameDirRecord, DiagnosticsInfo, GameDirSource, HangarRecord, Language,
    LocParadigm, ManagedSurface, MissionRecord, Playset, SightRecord, SightScope, SkinRecord,
    SoundDomainTag, SoundModRecord, StoreNotice, ThemeMode, UiDensity, WindowGeometry,
    atomic_write_raw, backups_dir_for, export_config_backup_zip_with_options,
    export_diagnostics_zip as config_export_diagnostics_zip,
    import_config_backup_zip as config_import_config_backup_zip, library_dir_for,
    normalize_mod_tags, normalize_source_url, validate_relative_path,
};
use wingman_game::{
    ConfigBlkManager, ConfigBlkStatus, ConfigPatchRequest, DetectedInstallation, GamePaths,
    InstallSource, UserSightsLocation, discover_installations, discover_user_sights_dirs,
    launch_game, read_game_version, validate_game_root, validate_game_root_with_source,
};
use wingman_loc::{
    LocBaseCatalog, LocBaseFingerprint, LocDiffApplyItem, LocDiffPlan, LocExportReport, LocOverlay,
    LocQueryParams, LocRowView, LocSourceKind, LocSourceRecord, LocValidationIssue, LocWorkspace,
    MANUAL_SOURCE_ID, apply_diff_items_to_workspace, compile_overlays_onto_table,
    compute_pack_diff, export_workspace_as_paradigm_a_dir, is_base_stale, query_workspace_rows,
    validate_loc_entry,
};
use wingman_mods::{
    AdoptCommitOptions, AdoptCommitReport, ExtractBudget, ExtractedLocPackForDiff, ExtractedSource,
    HangarDetails, ImportOptions, ImportReport, ImportVariant, ImportedMod, LocalScanReport,
    MissionDetails, ModKind, ReconcileOptions, ReconcileReport, SavedPreview, SightDetails,
    SightPatchReport, SkinDetails, SkinFixReport, SkinOrphanCleanReport, SniffOutcome, SniffResult,
    SniffWarning, SurfaceMask, classify_bank_domain, classify_bank_locales,
    clean_skin_orphan_textures as mods_clean_skin_orphan_textures,
    commit_adopt_candidates as mods_commit_adopt_candidates, compute_sight_conflicts,
    compute_skin_dds_summary, compute_sound_conflicts, expand_paired_bank_names,
    extract_loc_pack_for_diff, extract_loc_pack_for_diff_from_extracted,
    fix_skin_extension_mismatches, generate_skin_dds_preview as mods_generate_skin_dds_preview,
    has_masterbank, import_from_extracted, import_from_path, inspect_game_fmod_version,
    inspect_hangar_record, inspect_mission_record, inspect_sight_record, inspect_skin_record,
    is_fmod_version_compatible, is_sound_version_stale,
    load_sight_geometry as mods_load_sight_geometry, normalize_sight_scope,
    patch_sight_dir_match_exp_class, populate_existing_matches, reconcile_playset, remove_preview,
    save_preview_from_bytes, save_preview_from_path, scan_and_adopt_hangar,
    scan_and_adopt_sound_mods, scan_and_adopt_user_missions, scan_and_adopt_user_sights,
    scan_and_adopt_user_skins, scan_local_game_surfaces, sniff_path,
    sniff_path_staged as mods_sniff_path_staged, thumb_rel_path, unique_skin_deploy_folder_name,
};
use wingman_sys::{ProcessChecker, SystemProcessChecker, open_path, reveal_in_file_explorer};

use crate::error::CoreError;
use crate::snapshot::{
    AppSnapshot, HangarItem, HangarsSlice, LocFileSummary, LocSlice, LocViewItem, MissionItem,
    MissionsSlice, OverviewSlice, PlaysetSummary, SettingsSlice, SightViewItem, SightsSlice,
    SkinViewItem, SkinsSlice, SoundViewItem, SoundsSlice,
};

/// Options passed to [`WingmanCore::commit_import`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommitImportOptions {
    /// Optional display name override (for single-variant imports).
    pub display_name_override: Option<String>,
    /// Optional sight scope override.
    pub sight_scope_override: Option<SightScope>,
    /// Automatically inject standard ground `matchExpClass` entries when importing bare sight
    /// `.blk` files targeting [`SightScope::AllTanks`].
    #[serde(default)]
    pub auto_add_match_exp_class: bool,
    /// Optional language column filter when importing Paradigm B/C/D localization packs.
    pub loc_languages: Option<Vec<String>>,
    /// Include unreferenced CSVs inside Paradigm A modular subdirectories.
    pub include_unreferenced_loc_csvs: bool,
    /// When `true`, automatically enables imported mod(s) in `target_playset_id` (or the active
    /// playset when `target_playset_id` is `None`). Reconciles `<WT_ROOT>` only when enabling in
    /// the active playset and War Thunder is not running.
    pub enable_in_active_playset: bool,
    /// Optional explicit playset ID to enable imported mod(s) into when
    /// `enable_in_active_playset` is `true`. When `None`, falls back to `active_playset_id`.
    #[serde(default)]
    pub target_playset_id: Option<String>,
    /// Optional existing library mod ID to replace in-place (valid for single-variant imports of
    /// matching [`ModKind`]). Preserves ID, display name (unless overridden), preview image
    /// (unless incoming package brings a fresh preview), favorite, tags, source URL, and all
    /// playset bindings / sound priority / sight target overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_existing_id: Option<String>,
}

/// Combined result of importing mod(s) and optionally enabling & reconciling them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitImportReport {
    pub import_report: ImportReport,
    pub enabled_in_playset_id: Option<String>,
    pub reconcile_report: Option<ReconcileReport>,
}

/// Maximum number of concurrent staged archive extractions retained in memory before evicting
/// the least-recently-used staging session.
const MAX_STAGED_IMPORTS: usize = 4;

/// Cached `(zh_cn_name, en_us_name)` map loaded read-only from `<WT_ROOT>/lang/units.csv`.
type VehicleNameCache = BTreeMap<String, (Option<String>, Option<String>)>;

/// Cached resolved `(main_preview_path, thumb_preview_path)` map keyed by relative preview path.
type PreviewPathCache = HashMap<String, (Option<PathBuf>, Option<PathBuf>)>;

/// Live staged archive extraction held across sniff → confirmation / Diff Review → commit so
/// archives are never extracted or CSV-parsed twice.
#[derive(Debug)]
struct StagedImportEntry {
    canonical_key: PathBuf,
    extracted: ExtractedSource,
    sniff: SniffResult,
    loc_pack_cache: Option<(Option<String>, bool, ExtractedLocPackForDiff)>,
}

/// Bitmask selecting which [`AppSnapshot`] domain slices need to be rebuilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DomainMask(u16);

impl DomainMask {
    const NONE: Self = Self(0);
    const OVERVIEW: Self = Self(1 << 0);
    const SKINS: Self = Self(1 << 1);
    const SOUNDS: Self = Self(1 << 2);
    const SIGHTS: Self = Self(1 << 3);
    const LOC: Self = Self(1 << 4);
    const HANGARS: Self = Self(1 << 5);
    const MISSIONS: Self = Self(1 << 6);
    const SETTINGS: Self = Self(1 << 7);
    const ALL: Self = Self(
        Self::OVERVIEW.0
            | Self::SKINS.0
            | Self::SOUNDS.0
            | Self::SIGHTS.0
            | Self::LOC.0
            | Self::HANGARS.0
            | Self::MISSIONS.0
            | Self::SETTINGS.0,
    );

    const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    const fn from_mod_kind(kind: ModKind) -> Self {
        match kind {
            ModKind::Skin => Self::SKINS,
            ModKind::Sound => Self::SOUNDS,
            ModKind::Sight => Self::SIGHTS,
            ModKind::Localization => Self::LOC,
            ModKind::Hangar => Self::HANGARS,
            ModKind::Mission => Self::MISSIONS,
        }
    }

    const fn from_surface_mask(surfaces: SurfaceMask) -> Self {
        let mut mask = Self::NONE.0;
        if surfaces.contains(SurfaceMask::USER_SKINS) {
            mask |= Self::SKINS.0;
        }
        if surfaces.contains(SurfaceMask::SOUND_MOD) {
            mask |= Self::SOUNDS.0;
        }
        if surfaces.contains(SurfaceMask::USER_SIGHTS) {
            mask |= Self::SIGHTS.0;
        }
        if surfaces.contains(SurfaceMask::LANG) {
            mask |= Self::LOC.0;
        }
        if surfaces.contains(SurfaceMask::HANGAR) {
            mask |= Self::HANGARS.0;
        }
        if surfaces.contains(SurfaceMask::USER_MISSIONS) {
            mask |= Self::MISSIONS.0;
        }
        Self(mask)
    }
}

impl BitOr for DomainMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for DomainMask {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

const fn mod_kind_to_surface(kind: ModKind) -> ManagedSurface {
    match kind {
        ModKind::Skin => ManagedSurface::UserSkins,
        ModKind::Sound => ManagedSurface::SoundMod,
        ModKind::Sight => ManagedSurface::UserSights,
        ModKind::Localization => ManagedSurface::Lang,
        ModKind::Hangar => ManagedSurface::Hangar,
        ModKind::Mission => ManagedSurface::UserMissions,
    }
}

const fn mod_kind_to_surface_mask(kind: ModKind) -> SurfaceMask {
    SurfaceMask::from_surface(mod_kind_to_surface(kind))
}

/// Per-language detail row for a single `(target_csv, key)` entry shown in the localization
/// detail `SideSheet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocCellDetail {
    pub language: String,
    pub base_value: String,
    pub current_value: String,
    pub is_modified: bool,
    pub source_id: Option<String>,
    pub source_label: Option<String>,
}

/// Complete preview payload for the full-width localization pack Diff Review workspace.
#[derive(Debug, Clone)]
pub struct LocPackDiffPreview {
    /// Original archive, folder, or `.csv` path on disk (for re-extracting on variant switch).
    pub source_path: PathBuf,
    /// Selectable variants discovered inside the package (multi-variant Paradigm C packs).
    pub variants: Vec<ImportVariant>,
    /// Currently selected variant ID.
    pub selected_variant_id: String,
    /// Whether variants are mutually exclusive.
    pub mutually_exclusive: bool,
    /// Sniff warnings (stripped executables, unreferenced CSVs, etc.).
    pub warnings: Vec<SniffWarning>,
    /// Active language filter applied to `plan` (`None` = all languages).
    pub language_filter: Option<String>,
    /// Whether unreferenced Paradigm A CSVs were included.
    pub include_unreferenced: bool,
    /// Computed 3-way diff plan against official base & viewed playset workspace.
    pub plan: LocDiffPlan,
}

/// Ergonomic headless coordinator managing WT-Wingman's configuration, discovery, mod library,
/// playsets, deployment ledger, and domain-sliced snapshots.
///
/// Designed to have ZERO GPUI dependencies so it can be called directly from GPUI background
/// executors, CLI tools, or headless integration tests.
#[derive(Debug)]
pub struct WingmanCore<P: ProcessChecker = SystemProcessChecker> {
    store: ConfigStore,
    process_checker: P,
    discovered_installations: Vec<DetectedInstallation>,
    discovered_user_sights: Vec<UserSightsLocation>,
    override_user_sights_dir: Option<PathBuf>,
    cached_config_blk: Option<ConfigBlkStatus>,
    cached_game_version: Option<String>,
    cached_game_fmod_version: Option<u32>,
    cached_running_processes: Vec<String>,
    cached_vehicle_names: VehicleNameCache,
    cached_active_vehicle_names_lang: Language,
    cached_active_vehicle_names: Arc<BTreeMap<String, String>>,
    cached_library_same_volume: Option<bool>,
    cached_has_lang_dir: bool,
    cached_has_localization_blk: bool,
    cached_loc_base_fingerprint: Option<LocBaseFingerprint>,
    cached_preview_paths: PreviewPathCache,
    cached_skin_dds_summaries: HashMap<String, (u64, Option<String>)>,
    loc_base_catalog: Arc<LocBaseCatalog>,
    loc_workspace_cache: HashMap<String, Arc<LocWorkspace>>,
    loc_workspace_bytes: HashMap<String, u64>,
    staged_imports: VecDeque<StagedImportEntry>,
    cached_local_scan: Option<LocalScanReport>,
    revision: u64,
    snapshot: AppSnapshot,
}

impl WingmanCore<SystemProcessChecker> {
    /// Opens or initializes [`WingmanCore`] using the standard data directory resolution
    /// (`--data-dir` / `WT_WINGMAN_DATA_DIR` / `.portable` / `<exe_dir>/WT-Wingman-Data`).
    pub fn open_default(cli_data_dir: Option<&Path>) -> Result<Self, CoreError> {
        let data_paths = DataPaths::resolve_default(cli_data_dir);
        Self::open(data_paths)
    }

    /// Opens or initializes [`WingmanCore`] at the given [`DataPaths`] using the live OS process
    /// checker.
    pub fn open(data_paths: DataPaths) -> Result<Self, CoreError> {
        Self::open_with_process_checker(data_paths, SystemProcessChecker)
    }
}

impl<P: ProcessChecker> WingmanCore<P> {
    /// Opens or initializes [`WingmanCore`] with an explicit [`ProcessChecker`] (ideal for
    /// deterministic headless testing).
    pub fn open_with_process_checker(
        data_paths: DataPaths,
        process_checker: P,
    ) -> Result<Self, CoreError> {
        data_paths.ensure_dirs()?;
        let store = ConfigStore::open(data_paths)?;
        let lib_paths = DataPaths::from_root(store.local.backup_dir.clone());
        lib_paths.ensure_dirs()?;
        cleanup_orphaned_staging_dir(&store.local.backup_dir);

        let initial_lang = store.syncable.language;
        let initial_sights_override = store.local.user_sights_dir_override.clone();
        let empty_names = VehicleNameCache::new();
        let empty_active_names = Arc::new(BTreeMap::new());
        let empty_preview_paths = PreviewPathCache::new();
        let empty_dds_cache: HashMap<String, (u64, Option<String>)> = HashMap::new();
        let empty_catalog = Arc::new(LocBaseCatalog::default());
        let empty_ws_cache = HashMap::new();
        let empty_ws_bytes = HashMap::new();
        let placeholder_snapshot = build_snapshot_full(
            1,
            &store,
            &[],
            &[],
            None,
            None,
            None,
            None,
            &[],
            &empty_names,
            &empty_active_names,
            None,
            false,
            false,
            None,
            &empty_preview_paths,
            &empty_dds_cache,
            &empty_catalog,
            &empty_ws_cache,
            &empty_ws_bytes,
            None,
        );

        let mut core = Self {
            store,
            process_checker,
            discovered_installations: Vec::new(),
            discovered_user_sights: Vec::new(),
            override_user_sights_dir: initial_sights_override,
            cached_config_blk: None,
            cached_game_version: None,
            cached_game_fmod_version: None,
            cached_running_processes: Vec::new(),
            cached_vehicle_names: empty_names,
            cached_active_vehicle_names_lang: initial_lang,
            cached_active_vehicle_names: empty_active_names,
            cached_library_same_volume: None,
            cached_has_lang_dir: false,
            cached_has_localization_blk: false,
            cached_loc_base_fingerprint: None,
            cached_preview_paths: empty_preview_paths,
            cached_skin_dds_summaries: empty_dds_cache,
            loc_base_catalog: empty_catalog,
            loc_workspace_cache: HashMap::new(),
            loc_workspace_bytes: HashMap::new(),
            staged_imports: VecDeque::new(),
            cached_local_scan: None,
            revision: 0,
            snapshot: placeholder_snapshot,
        };
        core.migrate_legacy_loc_playsets();
        core.refresh_environment();
        Ok(core)
    }

    /// Returns the latest immutable, domain-sliced [`AppSnapshot`] projected for the currently
    /// active (deployed) playset.
    #[must_use]
    pub fn snapshot(&self) -> AppSnapshot {
        self.snapshot.clone()
    }

    /// Returns an immutable, domain-sliced [`AppSnapshot`] whose category slices (`skins`,
    /// `sounds`, `sights`, `localization`, `hangars`, `missions`) are projected for
    /// `viewed_playset_id` (`None` = Vanilla), while `overview` always reflects the real deployed
    /// `active_playset_id`.
    #[must_use]
    pub fn snapshot_for_playset(&self, viewed_playset_id: Option<&str>) -> AppSnapshot {
        if viewed_playset_id == self.store.syncable.active_playset_id.as_deref() {
            return self.snapshot.clone();
        }
        let lib_paths = self.library_data_paths();
        let viewed_ps = viewed_playset_id.and_then(|id| self.store.syncable.get_playset(id));
        let skins = build_skins_slice(
            &self.store,
            viewed_ps,
            &self.cached_vehicle_names,
            &self.cached_preview_paths,
            &self.cached_skin_dds_summaries,
        );
        let sounds = build_sounds_slice(
            &self.store,
            viewed_ps,
            self.cached_game_version.as_deref(),
            self.cached_game_fmod_version,
            &self.cached_preview_paths,
        );
        let sights = build_sights_slice(&self.store, viewed_ps, &self.cached_preview_paths);
        let localization = build_loc_slice(
            &self.store,
            &lib_paths,
            viewed_playset_id,
            viewed_ps,
            self.cached_game_version.as_deref(),
            self.cached_has_lang_dir,
            self.cached_has_localization_blk,
            self.cached_loc_base_fingerprint.as_ref(),
            &self.loc_base_catalog,
            &self.loc_workspace_cache,
            &self.loc_workspace_bytes,
        );
        let hangars = build_hangars_slice(
            &self.store,
            viewed_ps,
            self.cached_config_blk.as_ref(),
            &self.cached_preview_paths,
        );
        let missions = build_missions_slice(&self.store, viewed_ps, &self.cached_preview_paths);

        AppSnapshot {
            revision: self.revision,
            overview: Arc::clone(&self.snapshot.overview),
            skins,
            sounds,
            sights,
            localization,
            hangars,
            missions,
            settings: Arc::clone(&self.snapshot.settings),
        }
    }

    /// Queries the underlying [`ProcessChecker`] directly for whether War Thunder is running.
    #[must_use]
    pub fn is_war_thunder_running(&self) -> bool {
        self.process_checker.is_war_thunder_running()
    }

    /// Exposes read-only access to the underlying [`ConfigStore`].
    #[must_use]
    pub fn store(&self) -> &ConfigStore {
        &self.store
    }

    /// Returns the active [`DataPaths`] for managed library assets (anchored at `backup_dir`).
    #[must_use]
    pub fn library_data_paths(&self) -> DataPaths {
        DataPaths::from_root(self.store.local.backup_dir.clone())
    }

    /// Takes and clears any startup config/library recovery notices.
    pub fn take_store_notices(&mut self) -> Vec<StoreNotice> {
        let notices = self.store.take_notices();
        self.rebuild_snapshot_domains(DomainMask::SETTINGS);
        notices
    }

    /// Lightweight refresh of live War Thunder process state (`aces.exe` / launcher), updating
    /// ONLY `cached_running_processes` and the `overview` snapshot slice without re-parsing
    /// `<WT_ROOT>/lang/*.csv` or crawling `UserSights` directories.
    pub fn refresh_running_processes(&mut self) -> AppSnapshot {
        self.cached_running_processes = self
            .process_checker
            .running_war_thunder_processes()
            .into_iter()
            .map(|p| p.name)
            .collect();
        self.rebuild_snapshot_domains(DomainMask::OVERVIEW);
        self.snapshot.clone()
    }

    /// Refreshes live environment signals (running `aces.exe` status, `config.blk` switches,
    /// client version, and discovered `UserSights` directories) and returns the refreshed snapshot.
    pub fn refresh_environment(&mut self) -> AppSnapshot {
        self.cached_running_processes = self
            .process_checker
            .running_war_thunder_processes()
            .into_iter()
            .map(|p| p.name)
            .collect();

        if let Some(game_dir) = &self.store.local.game_dir {
            let gp = GamePaths::new(game_dir.clone());
            self.cached_game_version = read_game_version(game_dir);
            self.cached_game_fmod_version = inspect_game_fmod_version(game_dir);
            let mgr = ConfigBlkManager::with_process_checker(
                game_dir,
                BorrowedProcessChecker(&self.process_checker),
            );
            self.cached_config_blk = mgr.inspect().ok();
            self.discovered_user_sights = discover_user_sights_dirs(Some(game_dir));
            let lang_dir = gp.lang_dir();
            self.cached_has_lang_dir = lang_dir.is_dir();
            self.cached_has_localization_blk = gp.localization_blk().is_file();
            self.loc_base_catalog =
                Arc::new(LocBaseCatalog::load_from_lang_dir(&lang_dir).unwrap_or_default());
            self.cached_loc_base_fingerprint = if self.cached_has_lang_dir {
                LocBaseFingerprint::compute(&lang_dir, self.cached_game_version.as_deref()).ok()
            } else {
                None
            };
            self.cached_vehicle_names = self.loc_base_catalog.extract_vehicle_names();
        } else {
            self.cached_game_version = None;
            self.cached_game_fmod_version = None;
            self.cached_config_blk = None;
            self.discovered_user_sights = discover_user_sights_dirs(None);
            self.cached_has_lang_dir = false;
            self.cached_has_localization_blk = false;
            self.cached_loc_base_fingerprint = None;
            self.cached_vehicle_names.clear();
            self.loc_base_catalog = Arc::new(LocBaseCatalog::default());
        }

        self.rebuild_active_vehicle_names_cache();
        self.refresh_library_same_volume_cache();
        self.rebuild_preview_paths_cache();
        self.rebuild_snapshot_domains(DomainMask::ALL);
        self.snapshot.clone()
    }

    /// Scans the machine for War Thunder installations across Steam, Gaijin Launcher, Epic, and
    /// common drive paths, recording discovered installations in `local.known_game_dirs`.
    ///
    /// If `game_dir` is currently unset and at least one installation is found, automatically
    /// selects the first discovered installation.
    pub fn discover_games(&mut self) -> Result<Vec<DetectedInstallation>, CoreError> {
        let found = discover_installations();
        let now = unix_timestamp_secs();

        for inst in &found {
            self.store
                .local
                .upsert_known_game_dir(DetectedGameDirRecord {
                    path: inst.root.clone(),
                    source: map_install_source(inst.source),
                    version: inst.version.clone(),
                    last_verified_at: Some(now),
                });
        }

        if self.store.local.game_dir.is_none()
            && let Some(first) = found.first()
        {
            self.store.local.game_dir = Some(first.root.clone());
        }

        self.discovered_installations = found.clone();
        self.store.save_local()?;
        self.refresh_environment();
        Ok(found)
    }

    /// Validates and sets the active War Thunder installation directory.
    pub fn set_game_dir(&mut self, dir: PathBuf) -> Result<DetectedInstallation, CoreError> {
        let validated = validate_game_root(&dir)?;
        let now = unix_timestamp_secs();
        self.store.local.game_dir = Some(validated.root.clone());
        self.store
            .local
            .upsert_known_game_dir(DetectedGameDirRecord {
                path: validated.root.clone(),
                source: map_install_source(validated.source),
                version: validated.version.clone(),
                last_verified_at: Some(now),
            });
        self.store.save_local()?;
        self.refresh_environment();
        Ok(validated)
    }

    /// Changes the managed library & backup root directory (`backup_dir`).
    ///
    /// When `migrate_existing` is `true`, copies existing `<old_backup_dir>/library/` files to
    /// `<new_backup_dir>/library/`, updates every `stored_path` in [`wingman_config::ModLibrary`],
    /// and reconciles the active playset if a game directory is configured (so junctions/links stay
    /// valid).
    pub fn set_backup_dir(
        &mut self,
        new_backup_dir: PathBuf,
        migrate_existing: bool,
    ) -> Result<(), CoreError> {
        let old_backup_dir = self.store.local.backup_dir.clone();
        if old_backup_dir == new_backup_dir {
            return Ok(());
        }

        let new_paths = DataPaths::from_root(new_backup_dir.clone());
        new_paths.ensure_dirs()?;

        if migrate_existing {
            let old_lib = library_dir_for(&old_backup_dir);
            let new_lib = library_dir_for(&new_backup_dir);
            if old_lib.is_dir() {
                copy_dir_recursive(&old_lib, &new_lib)?;
            }
            let old_ws = DataPaths::from_root(old_backup_dir.clone()).loc_workspaces_dir();
            let new_ws = new_paths.loc_workspaces_dir();
            if old_ws.is_dir() {
                copy_dir_recursive(&old_ws, &new_ws)?;
            }
            let old_previews = DataPaths::from_root(old_backup_dir.clone()).previews_dir();
            let new_previews = new_paths.previews_dir();
            if old_previews.is_dir() {
                copy_dir_recursive(&old_previews, &new_previews)?;
            }
            remap_library_paths(&mut self.store.library, &old_lib, &new_lib);
            self.store.save_library()?;
        }

        self.store.local.backup_dir = new_backup_dir;
        self.store.save_local()?;
        self.loc_workspace_cache.clear();
        self.loc_workspace_bytes.clear();
        self.staged_imports.clear();
        cleanup_orphaned_staging_dir(&self.store.local.backup_dir);
        self.refresh_library_same_volume_cache();
        self.rebuild_preview_paths_cache();

        // If a non-vanilla playset is active and game dir is set, re-reconcile so junctions point
        // to the updated library location.
        if migrate_existing
            && self.store.local.game_dir.is_some()
            && !self.store.syncable.is_vanilla()
        {
            let _ = self.reconcile_active_playset_scoped_with_domains(
                SurfaceMask::ALL,
                None,
                DomainMask::ALL,
            );
        } else {
            self.rebuild_snapshot_domains(DomainMask::ALL);
        }
        Ok(())
    }

    /// Updates the file deployment strategy (`AutoHardlink` vs `AlwaysCopy`) and immediately
    /// reconciles the active playset's non-localization surfaces so existing deployments adopt
    /// the new strategy without requiring a manual toggle or playset switch.
    ///
    /// Returns `Ok(None)` when the strategy is unchanged, no game directory is configured,
    /// Vanilla Mode is active, or there are no deployed/enabled non-localization mods to update.
    /// If the strategy is persisted but immediate reconciliation fails (e.g. War Thunder is
    /// running), the updated setting remains saved and the snapshot's settings domain is refreshed
    /// before returning the error.
    pub fn set_deploy_strategy(
        &mut self,
        strategy: DeployStrategy,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let effective_strategy = if self.cached_library_same_volume == Some(false) {
            DeployStrategy::AlwaysCopy
        } else {
            strategy
        };
        if self.store.syncable.deploy_strategy == effective_strategy {
            return Ok(None);
        }
        self.store.syncable.deploy_strategy = effective_strategy;
        self.store.save_settings()?;

        let non_lang_surfaces = SurfaceMask::USER_SKINS
            | SurfaceMask::SOUND_MOD
            | SurfaceMask::USER_SIGHTS
            | SurfaceMask::HANGAR
            | SurfaceMask::USER_MISSIONS;
        let has_active_non_lang = self.store.syncable.active_playset().is_some_and(|ps| {
            !ps.enabled_skins.is_empty()
                || !ps.enabled_sounds.is_empty()
                || !ps.enabled_sights.is_empty()
                || ps.enabled_hangar.is_some()
                || !ps.enabled_missions.is_empty()
        }) || self
            .store
            .ledger
            .entries
            .iter()
            .any(|e| e.surface != ManagedSurface::Lang);

        if self.store.local.game_dir.is_some()
            && !self.store.syncable.is_vanilla()
            && has_active_non_lang
        {
            match self.reconcile_active_playset_scoped_with_domains(
                non_lang_surfaces,
                None,
                DomainMask::SETTINGS,
            ) {
                Ok(report) => Ok(Some(report)),
                Err(err) => {
                    self.rebuild_snapshot_domains(DomainMask::SETTINGS);
                    Err(err)
                }
            }
        } else {
            self.rebuild_snapshot_domains(DomainMask::SETTINGS);
            Ok(None)
        }
    }

    /// Updates the UI language preference (`ZhCn` / `EnUs`).
    pub fn set_language(&mut self, language: Language) -> Result<(), CoreError> {
        self.store.syncable.language = language;
        self.store.save_settings()?;
        self.rebuild_active_vehicle_names_cache();
        self.rebuild_snapshot_domains(
            DomainMask::SETTINGS | DomainMask::OVERVIEW | DomainMask::SKINS,
        );
        Ok(())
    }

    /// Updates the color scheme / theme mode preference (`System` / `Light` / `Dark`), persisting
    /// atomically to `settings.toml` and bumping the snapshot revision.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) -> Result<(), CoreError> {
        self.store.syncable.theme_mode = mode;
        self.store.save_settings()?;
        self.rebuild_snapshot_domains(DomainMask::SETTINGS);
        Ok(())
    }

    /// Updates the theme accent seed color (ARGB `0xAARRGGBB`, default Steel Blue `0xFF2B_5E82`),
    /// persisting atomically to `settings.toml` and bumping the snapshot revision.
    pub fn set_theme_seed(&mut self, seed: u32) -> Result<(), CoreError> {
        self.store.syncable.theme_seed = seed;
        self.store.save_settings()?;
        self.rebuild_snapshot_domains(DomainMask::SETTINGS);
        Ok(())
    }

    /// Updates the UI density preference (`Compact` / `Standard` / `Comfortable`).
    pub fn set_ui_density(&mut self, density: UiDensity) -> Result<(), CoreError> {
        self.store.local.ui_density = density;
        self.store.save_local()?;
        self.rebuild_snapshot_domains(DomainMask::SETTINGS);
        Ok(())
    }

    /// Toggles whether WT-Wingman automatically checks for updates on startup.
    pub fn set_auto_check_updates(&mut self, enabled: bool) -> Result<(), CoreError> {
        self.store.local.auto_check_updates = enabled;
        self.store.save_local()?;
        self.rebuild_snapshot_domains(DomainMask::SETTINGS);
        Ok(())
    }

    /// Persists or clears the release version tag explicitly skipped by the user.
    pub fn set_skipped_update_version(&mut self, version: Option<String>) -> Result<(), CoreError> {
        self.store.local.skipped_update_version = version
            .map(|v| crate::updater::strip_v_prefix(&v).to_owned())
            .filter(|v| !v.is_empty());
        self.store.save_local()?;
        self.rebuild_snapshot_domains(DomainMask::SETTINGS);
        Ok(())
    }

    /// Returns the directory where downloaded update installers are staged.
    #[must_use]
    pub fn updates_dir(&self) -> PathBuf {
        self.store.paths().updates_dir()
    }

    /// Persists main window geometry.
    pub fn set_window_geometry(
        &mut self,
        geometry: Option<WindowGeometry>,
    ) -> Result<(), CoreError> {
        self.store.local.window_geometry = geometry;
        self.store.save_local()?;
        self.rebuild_snapshot_domains(DomainMask::SETTINGS);
        Ok(())
    }

    /// Sets an explicit `UserSights` deployment directory override (e.g. selecting a specific
    /// account UID under `Saves/<UID>/production/UserSights`, or `None` for automatic resolution)
    /// and persists it to `local.toml`.
    pub fn set_user_sights_dir(&mut self, dir: Option<PathBuf>) {
        self.override_user_sights_dir = dir.clone();
        self.store.local.user_sights_dir_override = dir;
        let _ = self.store.save_local();
        self.rebuild_snapshot_domains(DomainMask::OVERVIEW | DomainMask::SETTINGS);
    }

    /// Configures additional `UserSights` directories that receive mirrored sight deployments
    /// alongside the primary `UserSights` directory (e.g. multiple War Thunder account UIDs).
    pub fn set_extra_user_sights_dirs(&mut self, dirs: Vec<PathBuf>) -> Result<(), CoreError> {
        let mut deduped = Vec::new();
        let mut seen = BTreeSet::new();
        for dir in dirs {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let key = dir.to_string_lossy().to_ascii_lowercase();
            if seen.insert(key) {
                deduped.push(dir);
            }
        }
        self.store.local.extra_user_sights_dirs = deduped;
        self.store.save_local()?;
        self.rebuild_snapshot_domains(DomainMask::SETTINGS | DomainMask::OVERVIEW);
        Ok(())
    }

    /// Inspects any dropped or selected archive (`.zip`, `.rar`, `.7z`), raw folder, or single
    /// file (`.blk`, `.csv`, `.bank`) without mutating the library or game directory, populating
    /// duplicate/update matches against the current managed library.
    pub fn sniff_path(&self, path: &Path) -> Result<SniffResult, CoreError> {
        let mut res = sniff_path(path)?;
        populate_existing_matches(&mut res, &self.store.library);
        Ok(res)
    }

    /// Extracts `path` into `<backup_dir>/.staging/`, sniffs its contents, populates
    /// `existing_matches`, and retains the live [`ExtractedSource`] in a bounded LRU cache so a
    /// subsequent [`Self::commit_import`], [`Self::commit_imports_batch`], or
    /// [`Self::preview_loc_pack_diff_mut`] reuses the extracted files with zero second extraction.
    pub fn sniff_path_staged(&mut self, path: &Path) -> Result<SniffResult, CoreError> {
        let staging_parent = self.staging_dir();
        let (extracted, mut sniff) =
            mods_sniff_path_staged(path, Some(&staging_parent), ExtractBudget::default())?;
        populate_existing_matches(&mut sniff, &self.store.library);
        if matches!(sniff.outcome, SniffOutcome::Ready { .. }) {
            let key = canonical_staging_key(path);
            self.insert_staged_import(StagedImportEntry {
                canonical_key: key,
                extracted,
                sniff: sniff.clone(),
                loc_pack_cache: None,
            });
        }
        Ok(sniff)
    }

    /// Immediately drops and deletes any staged extraction cached for `path` (e.g. when the user
    /// cancels the Import Sheet or closes Localization Diff Review).
    pub fn discard_staged_import(&mut self, path: &Path) {
        let _ = self.take_staged_import(path);
    }

    /// Commits a sniffed [`SniffResult`] into the managed library, optionally replacing an
    /// existing mod in-place or enabling imported mod(s) in the active playset and reconciling
    /// `<WT_ROOT>`.
    ///
    /// Reuses any cached staged extraction from [`Self::sniff_path_staged`] (zero double
    /// extraction), falling back cleanly to `import_from_path` when uncached.
    pub fn commit_import(
        &mut self,
        plan: &SniffResult,
        selected_variants: Vec<String>,
        options: CommitImportOptions,
    ) -> Result<CommitImportReport, CoreError> {
        let mut reports =
            self.commit_imports_batch(vec![(plan.clone(), selected_variants, options)])?;
        Ok(reports
            .pop()
            .expect("single-item commit_imports_batch always returns one report"))
    }

    /// Imports multiple packages in one batch, reusing any staged extractions from
    /// [`Self::sniff_path_staged`], then performing ONE `save_library`, ONE `save_settings`, ONE
    /// surface-scoped `reconcile_active_playset_scoped`, and ONE incremental snapshot rebuild.
    pub fn commit_imports_batch(
        &mut self,
        items: Vec<(SniffResult, Vec<String>, CommitImportOptions)>,
    ) -> Result<Vec<CommitImportReport>, CoreError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }

        // Pre-check game-running guard for any active replacement before mutating library files.
        let mut active_replace_flags = Vec::with_capacity(items.len());
        for (plan, selected_variants, options) in &items {
            let replace_id = options
                .replace_existing_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let replaced_was_active = if let Some(target_id) = replace_id {
                let selected_kinds: Vec<ModKind> = match &plan.outcome {
                    SniffOutcome::Ready { kind, variants, .. } => {
                        let mut kinds: Vec<ModKind> = if selected_variants.is_empty() {
                            variants
                                .first()
                                .map(|v| vec![v.kind])
                                .unwrap_or_else(|| vec![*kind])
                        } else {
                            variants
                                .iter()
                                .filter(|v| selected_variants.iter().any(|id| id == &v.id))
                                .map(|v| v.kind)
                                .collect()
                        };
                        if kinds.is_empty() {
                            kinds.push(*kind);
                        }
                        kinds
                    }
                    _ => Vec::new(),
                };
                let is_active_mod = self.store.syncable.active_playset().is_some_and(|ps| {
                    selected_kinds
                        .iter()
                        .any(|&k| ps.is_mod_enabled(k, target_id))
                });
                if is_active_mod {
                    self.ensure_game_not_running()?;
                }
                is_active_mod
            } else {
                false
            };
            active_replace_flags.push(replaced_was_active);
        }

        let lib_paths = self.library_data_paths();
        let loc_base_lang_dir = self
            .store
            .local
            .game_dir
            .as_ref()
            .map(|g| GamePaths::new(g.clone()).lang_dir())
            .filter(|p| p.is_dir());

        let mut game_running_cached: Option<bool> = None;
        let mut settings_dirty = false;
        let mut reconcile_surfaces = SurfaceMask::NONE;
        let mut dirty_domains = DomainMask::OVERVIEW;
        let mut pending_reports: Vec<(ImportReport, Option<String>, bool)> =
            Vec::with_capacity(items.len());

        for ((plan, selected_variants, options), replaced_was_active) in
            items.into_iter().zip(active_replace_flags)
        {
            let replace_id = options
                .replace_existing_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);

            let import_opts = ImportOptions {
                selected_variant_ids: selected_variants,
                display_name_override: options.display_name_override,
                sight_scope_override: options.sight_scope_override,
                auto_add_match_exp_class: options.auto_add_match_exp_class,
                loc_base_lang_dir: loc_base_lang_dir.clone(),
                loc_languages: options.loc_languages,
                include_unreferenced_loc_csvs: options.include_unreferenced_loc_csvs,
                current_game_version: self.cached_game_version.clone(),
                replace_existing_id: replace_id.clone(),
            };

            let import_res = if let Some(staged) = self.take_staged_import(&plan.source_path) {
                import_from_extracted(
                    &staged.extracted,
                    &staged.sniff,
                    &lib_paths,
                    &mut self.store.library,
                    &import_opts,
                )
            } else {
                import_from_path(
                    &plan.source_path,
                    &lib_paths,
                    &mut self.store.library,
                    &import_opts,
                )
            };

            let import_report = match import_res {
                Ok(r) => r,
                Err(err) => {
                    // Persist any previously succeeded items in the batch before surfacing the error.
                    if !pending_reports.is_empty() {
                        let _ = self.store.save_library();
                        if settings_dirty {
                            let _ = self.store.save_settings();
                        }
                        self.rebuild_snapshot_domains(dirty_domains);
                    }
                    return Err(err.into());
                }
            };

            let mut item_surfaces = SurfaceMask::NONE;
            for item in &import_report.imported {
                self.cached_skin_dds_summaries.remove(item.id());
                item_surfaces |= mod_kind_to_surface_mask(item.kind());
                dirty_domains |= DomainMask::from_mod_kind(item.kind());
            }
            self.update_preview_cache_for_imported(&import_report.imported);

            let mut item_needs_reconcile = false;
            if let Some(ref target_id) = replace_id
                && replaced_was_active
            {
                for entry in &mut self.store.ledger.entries {
                    if entry.mod_id == *target_id {
                        entry.source_mtime_secs = None;
                    }
                }
                reconcile_surfaces |= item_surfaces;
                item_needs_reconcile = true;
            }

            let mut enabled_in_playset_id = None;
            if options.enable_in_active_playset
                && let Some(target_id) = options
                    .target_playset_id
                    .or_else(|| self.store.syncable.active_playset_id.clone())
            {
                let is_active =
                    self.store.syncable.active_playset_id.as_deref() == Some(target_id.as_str());
                if !is_active {
                    if let Some(ps) = self.store.syncable.get_playset_mut(&target_id) {
                        for item in &import_report.imported {
                            ps.toggle_mod(item.kind(), item.id(), true);
                        }
                        enabled_in_playset_id = Some(target_id);
                        settings_dirty = true;
                    }
                } else {
                    let game_running = *game_running_cached
                        .get_or_insert_with(|| self.process_checker.is_war_thunder_running());
                    if !game_running {
                        if let Some(ps) = self.store.syncable.get_playset_mut(&target_id) {
                            for item in &import_report.imported {
                                ps.toggle_mod(item.kind(), item.id(), true);
                            }
                            enabled_in_playset_id = Some(target_id);
                            settings_dirty = true;
                        }
                        reconcile_surfaces |= item_surfaces;
                        item_needs_reconcile = true;
                    }
                }
            }

            pending_reports.push((import_report, enabled_in_playset_id, item_needs_reconcile));
        }

        self.store.save_library()?;
        if settings_dirty {
            self.store.save_settings()?;
        }

        let shared_reconcile =
            if !reconcile_surfaces.is_empty() && self.store.local.game_dir.is_some() {
                Some(self.reconcile_active_playset_scoped_with_domains(
                    reconcile_surfaces,
                    None,
                    dirty_domains,
                )?)
            } else {
                self.rebuild_snapshot_domains(dirty_domains);
                None
            };

        let reports = pending_reports
            .into_iter()
            .map(
                |(import_report, enabled_in_playset_id, item_needs_reconcile)| CommitImportReport {
                    import_report,
                    enabled_in_playset_id,
                    reconcile_report: if item_needs_reconcile {
                        shared_reconcile.clone()
                    } else {
                        None
                    },
                },
            )
            .collect();
        Ok(reports)
    }

    /// Stage 1 of the unified two-stage local adoption pipeline: performs a strictly read-only
    /// scan across all 6 official War Thunder customization surfaces (or a single category when
    /// `filter_kind` is `Some`), caching the resulting [`LocalScanReport`] for a subsequent
    /// [`Self::commit_adopt_candidates`] call.
    pub fn scan_local_surfaces(
        &mut self,
        filter_kind: Option<ModKind>,
    ) -> Result<LocalScanReport, CoreError> {
        let game_paths = self.store.local.game_dir.clone().map(GamePaths::new);

        if self.discovered_user_sights.is_empty() {
            self.discovered_user_sights =
                discover_user_sights_dirs(self.store.local.game_dir.as_deref());
        }

        let mut sights_dirs: Vec<PathBuf> = Vec::new();
        if let Some(override_dir) = &self.override_user_sights_dir {
            sights_dirs.push(override_dir.clone());
        }
        for loc in &self.discovered_user_sights {
            sights_dirs.push(loc.path.clone());
        }
        if let Some(gp) = &game_paths {
            sights_dirs.push(gp.user_sights_dir());
        }

        let report = scan_local_game_surfaces(
            game_paths.as_ref(),
            &sights_dirs,
            &self.store.library,
            &self.store.ledger,
            filter_kind,
        )?;
        self.cached_local_scan = Some(report.clone());
        Ok(report)
    }

    /// Stage 2 of the unified two-stage local adoption pipeline: commits user-selected candidates
    /// from the latest cached [`LocalScanReport`] into the managed library, persisting
    /// `library.json` (and `settings.toml` when enabling in a playset) ONLY if at least one mod
    /// was actually adopted, and performing scoped reconciliation when enabled in the active
    /// playset.
    pub fn commit_adopt_candidates(
        &mut self,
        selected_ids: Vec<String>,
        enable_in_playset_id: Option<String>,
    ) -> Result<AdoptCommitReport, CoreError> {
        let scan_report = self.cached_local_scan.clone().ok_or_else(|| {
            wingman_mods::ModsError::InvalidImport(
                "no cached local scan report; call scan_local_surfaces first".to_owned(),
            )
        })?;

        if let Some(pid) = enable_in_playset_id.as_deref() {
            if self.store.syncable.get_playset(pid).is_none() {
                return Err(wingman_config::ConfigError::PlaysetNotFound(pid.to_owned()).into());
            }
            if self.store.syncable.active_playset_id.as_deref() == Some(pid)
                && !selected_ids.is_empty()
            {
                let has_non_loc_selected = scan_report.candidates.iter().any(|c| {
                    c.kind != ModKind::Localization && selected_ids.iter().any(|id| id == &c.id)
                });
                if has_non_loc_selected {
                    self.ensure_game_not_running()?;
                }
            }
        }

        let lib_paths = self.library_data_paths();
        let options = AdoptCommitOptions {
            current_game_version: self.cached_game_version.clone(),
            auto_add_match_exp_class: false,
        };
        let mut commit_report = mods_commit_adopt_candidates(
            &scan_report,
            &selected_ids,
            &lib_paths,
            &mut self.store.library,
            &options,
        )?;

        if !commit_report.adopted.is_empty() {
            let mut dirty_domains = DomainMask::OVERVIEW;
            let mut affected_surfaces = SurfaceMask::NONE;

            for item in &commit_report.adopted {
                dirty_domains |= DomainMask::from_mod_kind(item.kind());
                affected_surfaces |= mod_kind_to_surface_mask(item.kind());
                if let ImportedMod::Skin(rec) = item {
                    self.update_preview_cache_entry(rec.preview_image.as_deref());
                }
            }

            self.store.save_library()?;

            if let Some(pid) = enable_in_playset_id {
                if let Some(ps) = self.store.syncable.get_playset_mut(&pid) {
                    for item in &commit_report.adopted {
                        ps.toggle_mod(item.kind(), item.id(), true);
                    }
                }
                self.store.save_settings()?;
                commit_report.enabled_in_playset_id = Some(pid.clone());

                let is_active =
                    self.store.syncable.active_playset_id.as_deref() == Some(pid.as_str());
                if is_active && self.store.local.game_dir.is_some() && !affected_surfaces.is_empty()
                {
                    let reconcile = self.reconcile_active_playset_scoped_with_domains(
                        affected_surfaces,
                        None,
                        dirty_domains,
                    )?;
                    commit_report.reconcile_report = Some(reconcile);
                } else {
                    self.rebuild_snapshot_domains(dirty_domains);
                }
            } else {
                self.rebuild_snapshot_domains(dirty_domains);
            }
        }

        if !commit_report.adopted.is_empty() || !commit_report.loc_candidates.is_empty() {
            self.cached_local_scan = None;
        }

        Ok(commit_report)
    }

    /// Scans `<WT_ROOT>/UserSkins/` for pre-existing player skins not yet managed by WT-Wingman
    /// and adopts clean copies into the managed library without deleting anything in `<WT_ROOT>`.
    pub fn adopt_existing_user_skins(&mut self) -> Result<Vec<SkinRecord>, CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        let game_paths = GamePaths::new(game_dir);
        let lib_paths = self.library_data_paths();
        let adopted = scan_and_adopt_user_skins(
            &game_paths,
            &lib_paths,
            &mut self.store.library,
            &self.store.ledger,
        )?;
        if !adopted.is_empty() {
            for rec in &adopted {
                self.update_preview_cache_entry(rec.preview_image.as_deref());
            }
            self.store.save_library()?;
            self.rebuild_snapshot_domains(DomainMask::SKINS | DomainMask::OVERVIEW);
        }
        Ok(adopted)
    }

    /// Scans the active `UserSights/` directory for pre-existing unmanaged player sights and
    /// safely copies them into the managed library without modifying `UserSights/`.
    pub fn adopt_existing_user_sights(&mut self) -> Result<Vec<SightRecord>, CoreError> {
        let sights_dir = self
            .resolve_effective_user_sights_dir()
            .or_else(|| {
                self.store
                    .local
                    .game_dir
                    .as_ref()
                    .map(|g| GamePaths::new(g.clone()).user_sights_dir())
            })
            .ok_or(CoreError::NoGameDirConfigured)?;
        let lib_paths = self.library_data_paths();
        let adopted = scan_and_adopt_user_sights(
            &sights_dir,
            &lib_paths,
            &mut self.store.library,
            &self.store.ledger,
        )?;
        if !adopted.is_empty() {
            for rec in &adopted {
                self.update_preview_cache_entry(rec.preview_image.as_deref());
            }
            self.store.save_library()?;
            self.rebuild_snapshot_domains(DomainMask::SIGHTS | DomainMask::OVERVIEW);
        }
        Ok(adopted)
    }

    /// Scans `<WT_ROOT>/sound/mod/` for pre-existing unmanaged `.bank` files and adopts them as a
    /// clean managed sound pack without modifying `<WT_ROOT>`.
    pub fn adopt_existing_sound_mods(&mut self) -> Result<Vec<SoundModRecord>, CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        let game_paths = GamePaths::new(game_dir);
        let lib_paths = self.library_data_paths();
        let adopted = scan_and_adopt_sound_mods(
            &game_paths,
            &lib_paths,
            &mut self.store.library,
            &self.store.ledger,
            self.cached_game_version.clone(),
        )?;
        if !adopted.is_empty() {
            for rec in &adopted {
                self.update_preview_cache_entry(rec.preview_image.as_deref());
            }
            self.store.save_library()?;
            self.rebuild_snapshot_domains(DomainMask::SOUNDS | DomainMask::OVERVIEW);
        }
        Ok(adopted)
    }

    /// Scans `<WT_ROOT>/UserMissions/` for pre-existing unmanaged mission `.blk` files/folders and
    /// safely copies them into the managed library without modifying `<WT_ROOT>`.
    pub fn adopt_existing_user_missions(&mut self) -> Result<Vec<MissionRecord>, CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        let game_paths = GamePaths::new(game_dir);
        let lib_paths = self.library_data_paths();
        let adopted = scan_and_adopt_user_missions(
            &game_paths,
            &lib_paths,
            &mut self.store.library,
            &self.store.ledger,
        )?;
        if !adopted.is_empty() {
            for rec in &adopted {
                self.update_preview_cache_entry(rec.preview_image.as_deref());
            }
            self.store.save_library()?;
            self.rebuild_snapshot_domains(DomainMask::MISSIONS | DomainMask::OVERVIEW);
        }
        Ok(adopted)
    }

    /// Scans `<WT_ROOT>/config.blk` for a pre-existing unmanaged custom hangar (`hangarBlk:t=...`)
    /// and adopts a clean copy of the hangar `.blk`, companion mission `.blk`, and custom
    /// `content/pkg_local/` assets into the managed library without mutating `<WT_ROOT>`.
    pub fn adopt_existing_hangars(&mut self) -> Result<Option<HangarRecord>, CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        let lib_paths = self.library_data_paths();
        let adopted =
            scan_and_adopt_hangar(&game_dir, &lib_paths.library_dir(), &self.store.library)?;
        if let Some(ref rec) = adopted {
            self.store.library.upsert_hangar(rec.clone());
            self.update_preview_cache_entry(rec.preview_image.as_deref());
            self.store.save_library()?;
            self.rebuild_snapshot_domains(DomainMask::HANGARS | DomainMask::OVERVIEW);
        }
        Ok(adopted)
    }

    /// Renames any managed mod across all 6 categories.
    ///
    /// Updates only the library `display_name` (remark) and never mutates deployed game files.
    /// For [`ModKind::Skin`], use [`Self::set_skin_deploy_folder`] to edit the in-game
    /// `<WT_ROOT>/UserSkins/<folder>` directory name independently.
    pub fn rename_mod(
        &mut self,
        kind: ModKind,
        mod_id: &str,
        new_name: impl AsRef<str>,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let trimmed = new_name.as_ref().trim();
        if trimmed.is_empty() {
            return Err(wingman_mods::ModsError::InvalidImport(
                "mod name cannot be empty".to_owned(),
            )
            .into());
        }
        self.ensure_mod_exists(kind, mod_id)?;

        match kind {
            ModKind::Skin => {
                if let Some(skin) = self.store.library.get_skin_mut(mod_id) {
                    skin.display_name = trimmed.to_owned();
                }
            }
            ModKind::Sound => {
                if let Some(rec) = self.store.library.get_sound_mut(mod_id) {
                    rec.display_name = trimmed.to_owned();
                }
            }
            ModKind::Sight => {
                if let Some(rec) = self.store.library.get_sight_mut(mod_id) {
                    rec.display_name = trimmed.to_owned();
                }
            }
            ModKind::Localization => {
                if let Some(rec) = self.store.library.get_loc_mut(mod_id) {
                    rec.display_name = trimmed.to_owned();
                }
            }
            ModKind::Hangar => {
                if let Some(rec) = self.store.library.get_hangar_mut(mod_id) {
                    rec.display_name = trimmed.to_owned();
                }
            }
            ModKind::Mission => {
                if let Some(rec) = self.store.library.get_mission_mut(mod_id) {
                    rec.display_name = trimmed.to_owned();
                }
            }
        }

        self.store.save_library()?;
        let kind_domain = DomainMask::from_mod_kind(kind);
        self.rebuild_snapshot_domains(kind_domain | DomainMask::OVERVIEW);
        Ok(None)
    }

    /// Updates the deployed `<WT_ROOT>/UserSkins/<folder>` directory name for a managed skin
    /// independently of its `display_name`.
    ///
    /// Reconciles `<WT_ROOT>/UserSkins/` if the skin is currently enabled in the active playset
    /// (refusing while War Thunder is running). Returns the sanitized, case-insensitively unique
    /// folder name alongside any reconcile report.
    pub fn set_skin_deploy_folder(
        &mut self,
        skin_id: &str,
        new_folder: impl AsRef<str>,
    ) -> Result<(String, Option<ReconcileReport>), CoreError> {
        let trimmed = new_folder.as_ref().trim();
        if trimmed.is_empty() {
            return Err(wingman_mods::ModsError::InvalidImport(
                "skin deploy folder cannot be empty".to_owned(),
            )
            .into());
        }
        self.ensure_mod_exists(ModKind::Skin, skin_id)?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Skin, skin_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let other_folders: BTreeSet<String> = self
            .store
            .library
            .skins
            .iter()
            .filter(|s| s.id != skin_id)
            .map(|s| s.effective_deploy_folder().to_ascii_lowercase())
            .collect();
        let next_folder = unique_skin_deploy_folder_name(trimmed, &other_folders, skin_id);

        let mut folder_changed = false;
        if let Some(skin) = self.store.library.get_skin_mut(skin_id) {
            folder_changed = skin.effective_deploy_folder() != next_folder;
            skin.deploy_folder_name = Some(next_folder.clone());
        }

        self.store.save_library()?;
        if enabled_in_active && folder_changed {
            let report = self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_SKINS,
                None,
                DomainMask::SKINS,
            )?;
            Ok((next_folder, report))
        } else {
            self.rebuild_snapshot_domains(DomainMask::SKINS | DomainMask::OVERVIEW);
            Ok((next_folder, None))
        }
    }

    /// Inspects a managed skin on disk (preview image, DDS headers, missing textures, and fixable
    /// `.tga` ↔ `.dds` mismatches).
    pub fn inspect_skin(&self, skin_id: &str) -> Result<SkinDetails, CoreError> {
        let skin = self
            .store
            .library
            .get_skin(skin_id)
            .ok_or_else(|| CoreError::ModNotFound(skin_id.to_string()))?;
        Ok(inspect_skin_record(skin)?)
    }

    /// Losslessly repairs `.tga` ↔ `.dds` extension mismatches in a skin's `.blk` manifest(s),
    /// refreshes `missing_textures` / `byte_size` / `dds_summary`, and reconciles if active.
    pub fn fix_skin_texture_extensions(
        &mut self,
        skin_id: &str,
    ) -> Result<(SkinFixReport, Option<ReconcileReport>), CoreError> {
        let skin_snapshot = self
            .store
            .library
            .get_skin(skin_id)
            .cloned()
            .ok_or_else(|| CoreError::ModNotFound(skin_id.to_string()))?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Skin, skin_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let report = fix_skin_extension_mismatches(&skin_snapshot)?;
        let refreshed = inspect_skin_record(&skin_snapshot)?;
        if let Some(skin) = self.store.library.get_skin_mut(skin_id) {
            skin.byte_size = report.total_bytes;
            skin.missing_textures = refreshed.missing_textures;
            skin.dds_summary = report.dds_summary.clone();
        }
        self.cached_skin_dds_summaries.remove(skin_id);
        self.store.save_library()?;

        let reconcile = if enabled_in_active && report.fixed_entries > 0 {
            // Invalidate cached mtime on ledger entries for this skin so `AlwaysCopy` deployments
            // re-copy modified `.blk` manifests even when `.tga` -> `.dds` keeps byte size equal.
            for entry in &mut self.store.ledger.entries {
                if entry.mod_id == skin_id {
                    entry.source_mtime_secs = None;
                }
            }
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_SKINS,
                None,
                DomainMask::SKINS,
            )?
        } else {
            self.rebuild_snapshot_domains(DomainMask::SKINS | DomainMask::OVERVIEW);
            None
        };
        Ok((report, reconcile))
    }

    /// Safely deletes verified unreferenced orphan `.dds`/`.tga` texture files inside a managed
    /// skin's library folder, refreshes `byte_size`, and reconciles `<WT_ROOT>` if active.
    pub fn clean_skin_orphan_textures(
        &mut self,
        skin_id: &str,
    ) -> Result<SkinOrphanCleanReport, CoreError> {
        let skin_snapshot = self
            .store
            .library
            .get_skin(skin_id)
            .cloned()
            .ok_or_else(|| CoreError::ModNotFound(skin_id.to_string()))?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Skin, skin_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let report = mods_clean_skin_orphan_textures(&skin_snapshot)?;
        if let Some(skin) = self.store.library.get_skin_mut(skin_id) {
            skin.byte_size = report.total_bytes;
        }
        self.store.save_library()?;

        if enabled_in_active && report.removed_count > 0 {
            let _ = self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_SKINS,
                None,
                DomainMask::SKINS,
            )?;
        } else {
            self.rebuild_snapshot_domains(DomainMask::SKINS | DomainMask::OVERVIEW);
        }
        Ok(report)
    }

    /// Reads the decoded text of a `.blk` file belonging to a managed mod (`Skin`, `Sight`,
    /// `Hangar`, or `Mission`) after validating that `blk_rel` stays strictly inside the mod's
    /// library directory.
    pub fn read_mod_blk_text(
        &self,
        kind: ModKind,
        mod_id: &str,
        blk_rel: &str,
    ) -> Result<String, CoreError> {
        let mod_root = self.resolve_blk_editable_mod_root(kind, mod_id)?;
        let target_path = resolve_mod_blk_path(&mod_root, blk_rel)?;
        let bytes = fs::read(&target_path).map_err(|e| CoreError::io(&target_path, e))?;
        let decoded = decode_blk_bytes(&bytes)?;
        Ok(decoded.text)
    }

    /// Validates `.blk` syntax, atomically writes `content` to `blk_rel` inside the managed mod's
    /// library folder, refreshes library metadata, and reconciles `<WT_ROOT>` if the mod is active.
    pub fn save_mod_blk_text(
        &mut self,
        kind: ModKind,
        mod_id: &str,
        blk_rel: &str,
        content: &str,
    ) -> Result<(), CoreError> {
        let mod_root = self.resolve_blk_editable_mod_root(kind, mod_id)?;
        let target_path = resolve_mod_blk_path(&mod_root, blk_rel)?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(kind, mod_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        // Validate BLK syntax before writing anything to disk.
        let _ = parse_blk(content)?;
        atomic_write_raw(&target_path, content.as_bytes())?;

        let total_bytes = directory_total_bytes(&mod_root)?;
        match kind {
            ModKind::Skin => {
                if let Some(skin_clone) = self.store.library.get_skin(mod_id).cloned() {
                    let refreshed = inspect_skin_record(&skin_clone)?;
                    if let Some(skin) = self.store.library.get_skin_mut(mod_id) {
                        skin.byte_size = total_bytes;
                        skin.missing_textures = refreshed.missing_textures;
                    }
                    self.cached_skin_dds_summaries.remove(mod_id);
                }
            }
            ModKind::Sight => {
                if let Some(sight) = self.store.library.get_sight_mut(mod_id) {
                    sight.byte_size = total_bytes;
                }
            }
            ModKind::Hangar => {
                if let Some(hangar) = self.store.library.get_hangar_mut(mod_id) {
                    hangar.byte_size = total_bytes;
                }
            }
            ModKind::Mission => {
                if let Some(mission) = self.store.library.get_mission_mut(mod_id) {
                    mission.byte_size = total_bytes;
                }
            }
            ModKind::Sound | ModKind::Localization => {}
        }
        self.store.save_library()?;

        let domain = DomainMask::from_mod_kind(kind);
        if enabled_in_active {
            for entry in &mut self.store.ledger.entries {
                if entry.mod_id == mod_id {
                    entry.source_mtime_secs = None;
                }
            }
            let _ = self.reconcile_if_game_configured_scoped(
                mod_kind_to_surface_mask(kind),
                None,
                domain,
            )?;
        } else {
            self.rebuild_snapshot_domains(domain | DomainMask::OVERVIEW);
        }
        Ok(())
    }

    /// Marks a sound mod as verified compatible with the currently detected War Thunder client
    /// version, clearing any FMOD major-version staleness notice.
    pub fn mark_sound_verified(&mut self, sound_id: &str) -> Result<(), CoreError> {
        let current = self.cached_game_version.clone();
        let rec = self
            .store
            .library
            .get_sound_mut(sound_id)
            .ok_or_else(|| CoreError::ModNotFound(sound_id.to_string()))?;
        rec.verified_game_version = current;
        self.store.save_library()?;
        self.rebuild_snapshot_domains(DomainMask::SOUNDS);
        Ok(())
    }

    /// Inspects a managed custom hangar on disk and checks for `content/` file overlaps against
    /// missions enabled in `playset_id` (`None` = no overlap baseline).
    pub fn inspect_hangar(
        &self,
        hangar_id: &str,
        playset_id: Option<&str>,
    ) -> Result<HangarDetails, CoreError> {
        let hangar = self
            .store
            .library
            .get_hangar(hangar_id)
            .ok_or_else(|| CoreError::ModNotFound(hangar_id.to_string()))?;
        let enabled_missions: Vec<&MissionRecord> = playset_id
            .and_then(|pid| self.store.syncable.get_playset(pid))
            .map(|ps| {
                ps.enabled_missions
                    .iter()
                    .filter_map(|mid| self.store.library.get_mission(mid))
                    .collect()
            })
            .unwrap_or_default();
        Ok(inspect_hangar_record(hangar, &enabled_missions)?)
    }

    /// Inspects a managed user mission on disk and checks for `UserMissions/` & `content/` file
    /// overlaps against the hangar and other missions enabled in `playset_id`.
    pub fn inspect_mission(
        &self,
        mission_id: &str,
        playset_id: Option<&str>,
    ) -> Result<MissionDetails, CoreError> {
        let mission = self
            .store
            .library
            .get_mission(mission_id)
            .ok_or_else(|| CoreError::ModNotFound(mission_id.to_string()))?;
        let ps = playset_id.and_then(|pid| self.store.syncable.get_playset(pid));
        let enabled_hangar = ps
            .and_then(|p| p.enabled_hangar.as_deref())
            .and_then(|hid| self.store.library.get_hangar(hid));
        let other_missions: Vec<&MissionRecord> = ps
            .map(|p| {
                p.enabled_missions
                    .iter()
                    .filter(|mid| mid.as_str() != mission_id)
                    .filter_map(|mid| self.store.library.get_mission(mid))
                    .collect()
            })
            .unwrap_or_default();
        Ok(inspect_mission_record(
            mission,
            enabled_hangar,
            &other_missions,
        )?)
    }

    /// Losslessly patches custom hangar parameters (`dof_near_amount`, `dof_far_amount`, `env`,
    /// `weather`) in `hangar_id`'s entry `.blk`, updates library `byte_size`, and reconciles
    /// `<WT_ROOT>` if active.
    pub fn patch_hangar_params(
        &mut self,
        hangar_id: &str,
        patch: &HangarParamPatch,
    ) -> Result<(), CoreError> {
        let hangar = self
            .store
            .library
            .get_hangar(hangar_id)
            .cloned()
            .ok_or_else(|| CoreError::ModNotFound(hangar_id.to_string()))?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Hangar, hangar_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let target_path = resolve_mod_blk_path(&hangar.stored_path, &hangar.entry_blk)?;
        let bytes = fs::read(&target_path).map_err(|e| CoreError::io(&target_path, e))?;
        let decoded = decode_blk_bytes(&bytes)?;
        let patched = blk_patch_hangar_params(&decoded.text, patch)?;
        atomic_write_raw(&target_path, patched.as_bytes())?;

        let total_bytes = directory_total_bytes(&hangar.stored_path)?;
        if let Some(rec) = self.store.library.get_hangar_mut(hangar_id) {
            rec.byte_size = total_bytes;
        }
        self.store.save_library()?;

        if enabled_in_active {
            for entry in &mut self.store.ledger.entries {
                if entry.mod_id == hangar_id {
                    entry.source_mtime_secs = None;
                }
            }
            let _ = self.reconcile_if_game_configured_scoped(
                SurfaceMask::HANGAR,
                None,
                DomainMask::HANGARS,
            )?;
        } else {
            self.rebuild_snapshot_domains(DomainMask::HANGARS | DomainMask::OVERVIEW);
        }
        Ok(())
    }

    /// Losslessly replaces the player unit's `unit_class:t=...` inside a managed mission's `.blk`
    /// file, updates library `byte_size`, and reconciles `<WT_ROOT>` if active.
    pub fn replace_mission_player_vehicle(
        &mut self,
        mission_id: &str,
        blk_rel: &str,
        new_unit_class: &str,
    ) -> Result<(), CoreError> {
        let mission = self
            .store
            .library
            .get_mission(mission_id)
            .cloned()
            .ok_or_else(|| CoreError::ModNotFound(mission_id.to_string()))?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Mission, mission_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let target_path = resolve_mod_blk_path(&mission.stored_path, blk_rel)?;
        let bytes = fs::read(&target_path).map_err(|e| CoreError::io(&target_path, e))?;
        let decoded = decode_blk_bytes(&bytes)?;
        let patched = patch_mission_player_unit(&decoded.text, new_unit_class)?;
        atomic_write_raw(&target_path, patched.as_bytes())?;

        let total_bytes = directory_total_bytes(&mission.stored_path)?;
        if let Some(rec) = self.store.library.get_mission_mut(mission_id) {
            rec.byte_size = total_bytes;
        }
        self.store.save_library()?;

        if enabled_in_active {
            for entry in &mut self.store.ledger.entries {
                if entry.mod_id == mission_id {
                    entry.source_mtime_secs = None;
                }
            }
            let _ = self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_MISSIONS,
                None,
                DomainMask::MISSIONS,
            )?;
        } else {
            self.rebuild_snapshot_domains(DomainMask::MISSIONS | DomainMask::OVERVIEW);
        }
        Ok(())
    }

    /// Creates a new named playset.
    pub fn create_playset(&mut self, name: impl AsRef<str>) -> Result<Playset, CoreError> {
        let created = self.store.syncable.create_playset(name)?.clone();
        self.store.save_settings()?;
        self.rebuild_snapshot_domains(DomainMask::OVERVIEW);
        Ok(created)
    }

    /// Renames an existing playset.
    pub fn rename_playset(
        &mut self,
        id: &str,
        new_name: impl AsRef<str>,
    ) -> Result<Playset, CoreError> {
        let updated = self.store.syncable.rename_playset(id, new_name)?.clone();
        self.store.save_settings()?;
        self.rebuild_snapshot_domains(DomainMask::OVERVIEW);
        Ok(updated)
    }

    /// Clones an existing playset under a new unique name.
    pub fn clone_playset(
        &mut self,
        source_id: &str,
        new_name: impl AsRef<str>,
    ) -> Result<Playset, CoreError> {
        let cloned = self
            .store
            .syncable
            .clone_playset(source_id, new_name)?
            .clone();
        // Clone the source playset's CSV localization workspace alongside its mod lists.
        let lib_paths = self.library_data_paths();
        let src_ws_path = lib_paths.loc_workspace_file(source_id);
        let src_ws = if let Some(cached) = self.loc_workspace_cache.get(source_id) {
            (!cached.is_empty() || !cached.favorites.is_empty()).then(|| (**cached).clone())
        } else if src_ws_path.is_file() {
            LocWorkspace::load_or_default(&src_ws_path, source_id).ok()
        } else {
            None
        };
        if let Some(mut ws) = src_ws {
            ws.playset_id = cloned.id.clone();
            let dst_ws_path = lib_paths.loc_workspace_file(&cloned.id);
            let _ = ws.save_json(&dst_ws_path);
            let bytes = fs::metadata(&dst_ws_path).map(|m| m.len()).unwrap_or(0);
            self.loc_workspace_cache
                .insert(cloned.id.clone(), Arc::new(ws));
            self.loc_workspace_bytes.insert(cloned.id.clone(), bytes);
        }
        self.store.save_settings()?;
        self.rebuild_snapshot_domains(DomainMask::OVERVIEW);
        Ok(cloned)
    }

    /// Duplicates an existing playset (including its localization workspace JSON if present) under
    /// a new unique name, returning the newly created playset ID.
    pub fn duplicate_playset(
        &mut self,
        source_playset_id: &str,
        new_name: String,
    ) -> Result<String, CoreError> {
        let cloned = self.clone_playset(source_playset_id, new_name)?;
        Ok(cloned.id)
    }

    /// Deletes a playset. If it was currently active, refuses while War Thunder is running;
    /// otherwise falls back cleanly to Vanilla (`纯净模式`) and reconciles `<WT_ROOT>` when
    /// configured. Deleting a non-active playset always succeeds without touching `<WT_ROOT>`.
    pub fn delete_playset(&mut self, id: &str) -> Result<Option<ReconcileReport>, CoreError> {
        let was_active = self.store.syncable.active_playset_id.as_deref() == Some(id);
        if was_active {
            self.ensure_game_not_running()?;
        }

        self.store.syncable.delete_playset(id)?;
        // Remove the deleted playset's localization workspace file outside <WT_ROOT>.
        let lib_paths = self.library_data_paths();
        let ws_path = lib_paths.loc_workspace_file(id);
        let _ = fs::remove_file(&ws_path);
        let mut bak = ws_path.as_os_str().to_os_string();
        bak.push(".bak");
        let _ = fs::remove_file(PathBuf::from(bak));
        self.loc_workspace_cache.remove(id);
        self.loc_workspace_bytes.remove(id);
        self.store.save_settings()?;

        let report = if was_active && self.store.local.game_dir.is_some() {
            Some(self.reconcile_active_playset_scoped_with_domains(
                SurfaceMask::ALL,
                None,
                DomainMask::ALL,
            )?)
        } else if was_active {
            self.rebuild_snapshot_domains(DomainMask::ALL);
            None
        } else {
            self.rebuild_snapshot_domains(DomainMask::OVERVIEW);
            None
        };
        Ok(report)
    }

    /// Switches to the given playset ID, or enters **Vanilla (`纯净模式`)** when `playset_id` is
    /// `None`. Refuses while War Thunder is running, and immediately reconciles `<WT_ROOT>` when
    /// a game directory is configured.
    pub fn switch_playset(
        &mut self,
        playset_id: Option<String>,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        if let Some(id) = &playset_id
            && self.store.syncable.get_playset(id).is_none()
        {
            return Err(wingman_config::ConfigError::PlaysetNotFound(id.clone()).into());
        }

        if self.store.local.game_dir.is_some() {
            let prev = self.store.syncable.active_playset_id.clone();
            self.store
                .syncable
                .set_active_playset(playset_id.as_deref())?;

            // `reconcile_active_playset` performs the game-running process check once as its first
            // step, avoiding duplicate OS process enumeration.
            match self.reconcile_active_playset_scoped_with_domains(
                SurfaceMask::ALL,
                None,
                DomainMask::ALL,
            ) {
                Ok(report) => {
                    self.store.save_settings()?;
                    Ok(Some(report))
                }
                Err(err) => {
                    // Roll back active_playset_id if reconciliation failed.
                    let _ = self.store.syncable.set_active_playset(prev.as_deref());
                    self.rebuild_snapshot_domains(DomainMask::ALL);
                    Err(err)
                }
            }
        } else {
            self.ensure_game_not_running()?;
            self.store
                .syncable
                .set_active_playset(playset_id.as_deref())?;
            self.store.save_settings()?;
            self.rebuild_snapshot_domains(DomainMask::ALL);
            Ok(None)
        }
    }

    /// Enables or disables a mod inside the specified `playset_id`.
    ///
    /// - If `playset_id` is the active playset: enforces War Thunder is not running and reconciles
    ///   `<WT_ROOT>` if configured.
    /// - If `playset_id` is an inactive playset: mutates only `settings.toml` without touching
    ///   `<WT_ROOT>` and returns `Ok(None)`, even while War Thunder is running.
    pub fn toggle_mod_in_playset(
        &mut self,
        playset_id: &str,
        kind: ModKind,
        mod_id: &str,
        enabled: bool,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        self.ensure_mod_exists(kind, mod_id)?;
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }

        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ps = self
            .store
            .syncable
            .get_playset_mut(playset_id)
            .ok_or_else(|| wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()))?;
        ps.toggle_mod(kind, mod_id, enabled);

        self.store.save_settings()?;
        if is_active {
            self.reconcile_if_game_configured_scoped(
                mod_kind_to_surface_mask(kind),
                None,
                DomainMask::from_mod_kind(kind),
            )
        } else {
            self.rebuild_snapshot_domains(DomainMask::OVERVIEW);
            Ok(None)
        }
    }

    /// Enables or disables a mod inside the currently active playset and reconciles `<WT_ROOT>`.
    pub fn toggle_mod_in_active_playset(
        &mut self,
        kind: ModKind,
        mod_id: &str,
        enabled: bool,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let active_id = self
            .store
            .syncable
            .active_playset_id
            .clone()
            .ok_or(CoreError::NoActivePlayset)?;
        self.toggle_mod_in_playset(&active_id, kind, mod_id, enabled)
    }

    /// Disables or re-enables a specific `.bank` file for a sound mod inside `playset_id`.
    ///
    /// Mutates only `settings.toml` (without touching `<WT_ROOT>` or blocking on `aces.exe`) when
    /// `playset_id` is not the active playset.
    pub fn set_sound_bank_disabled_in_playset(
        &mut self,
        playset_id: &str,
        sound_mod_id: &str,
        bank_name: &str,
        disabled: bool,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        self.ensure_mod_exists(ModKind::Sound, sound_mod_id)?;
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }

        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let banks_to_toggle = self
            .store
            .library
            .get_sound(sound_mod_id)
            .map(|rec| expand_paired_bank_names(bank_name, &rec.bank_files))
            .unwrap_or_else(|| vec![bank_name.to_owned()]);

        let ps = self
            .store
            .syncable
            .get_playset_mut(playset_id)
            .ok_or_else(|| wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()))?;
        for target_bank in &banks_to_toggle {
            ps.set_sound_bank_disabled(sound_mod_id, target_bank, disabled);
        }

        self.store.save_settings()?;
        if is_active {
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::SOUND_MOD,
                None,
                DomainMask::SOUNDS,
            )
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            Ok(None)
        }
    }

    /// Disables or re-enables a specific `.bank` file for a sound mod in the active playset and
    /// reconciles `<WT_ROOT>`.
    pub fn set_sound_bank_disabled_in_active_playset(
        &mut self,
        sound_mod_id: &str,
        bank_name: &str,
        disabled: bool,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let active_id = self
            .store
            .syncable
            .active_playset_id
            .clone()
            .ok_or(CoreError::NoActivePlayset)?;
        self.set_sound_bank_disabled_in_playset(&active_id, sound_mod_id, bank_name, disabled)
    }

    /// Reorders an enabled sound mod to `target_index` (clamped to valid bounds) inside
    /// `playset_id`.
    ///
    /// - Returns `CoreError::ModNotFound` if `mod_id` is not currently enabled in `playset_id`
    ///   (disabled sounds cannot be reordered).
    /// - Mutates only `settings.toml` (without touching `<WT_ROOT>` or blocking on `aces.exe`)
    ///   when `playset_id` is not the active playset.
    /// - Reconciles `<WT_ROOT>` only when `playset_id` is the active playset, War Thunder is idle,
    ///   and a game directory is configured.
    pub fn reorder_sound_in_playset(
        &mut self,
        playset_id: &str,
        mod_id: &str,
        target_index: usize,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }

        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ps = self
            .store
            .syncable
            .get_playset_mut(playset_id)
            .ok_or_else(|| wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()))?;

        let Some(pos) = ps.enabled_sounds.iter().position(|id| id == mod_id) else {
            return Err(CoreError::ModNotFound(mod_id.to_string()));
        };
        let target = target_index.min(ps.enabled_sounds.len().saturating_sub(1));
        if pos == target {
            return Ok(None);
        }
        ps.move_sound_priority(mod_id, target);
        self.store.save_settings()?;
        if is_active {
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::SOUND_MOD,
                None,
                DomainMask::SOUNDS,
            )
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            Ok(None)
        }
    }

    /// Moves an enabled sound mod up (`delta < 0`) or down (`delta > 0`) in priority inside
    /// `playset_id`.
    ///
    /// Mutates only `settings.toml` (without touching `<WT_ROOT>` or blocking on `aces.exe`) when
    /// `playset_id` is not the active playset.
    pub fn move_sound_priority_in_playset(
        &mut self,
        playset_id: &str,
        mod_id: &str,
        delta: isize,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let Some(ps) = self.store.syncable.get_playset(playset_id) else {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        };
        let Some(pos) = ps.enabled_sounds.iter().position(|id| id == mod_id) else {
            return Err(CoreError::ModNotFound(mod_id.to_string()));
        };
        let target = compute_clamped_index(pos, delta, ps.enabled_sounds.len());
        self.reorder_sound_in_playset(playset_id, mod_id, target)
    }

    /// Moves an enabled sound mod up (`delta < 0`) or down (`delta > 0`) in priority inside the
    /// active playset and reconciles `<WT_ROOT>`.
    pub fn move_sound_priority(
        &mut self,
        mod_id: &str,
        delta: isize,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let active_id = self
            .store
            .syncable
            .active_playset_id
            .clone()
            .ok_or(CoreError::NoActivePlayset)?;
        self.move_sound_priority_in_playset(&active_id, mod_id, delta)
    }

    /// Moves an enabled localization mod up (`delta < 0`) or down (`delta > 0`) in overlay order
    /// inside `playset_id`.
    ///
    /// Mutates only `settings.toml` (without touching `<WT_ROOT>` or blocking on `aces.exe`) when
    /// `playset_id` is not the active playset.
    pub fn move_loc_priority_in_playset(
        &mut self,
        playset_id: &str,
        mod_id: &str,
        delta: isize,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }

        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ps = self
            .store
            .syncable
            .get_playset_mut(playset_id)
            .ok_or_else(|| wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()))?;

        let Some(pos) = ps.enabled_locs.iter().position(|id| id == mod_id) else {
            return Err(CoreError::ModNotFound(mod_id.to_string()));
        };
        let target = compute_clamped_index(pos, delta, ps.enabled_locs.len());
        ps.move_loc_priority(mod_id, target);
        self.store.save_settings()?;
        if is_active {
            self.reconcile_if_game_configured_scoped(SurfaceMask::LANG, None, DomainMask::LOC)
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            Ok(None)
        }
    }

    /// Moves an enabled localization mod up (`delta < 0`) or down (`delta > 0`) in overlay order
    /// inside the active playset and reconciles `<WT_ROOT>`.
    pub fn move_loc_priority(
        &mut self,
        mod_id: &str,
        delta: isize,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let active_id = self
            .store
            .syncable
            .active_playset_id
            .clone()
            .ok_or(CoreError::NoActivePlayset)?;
        self.move_loc_priority_in_playset(&active_id, mod_id, delta)
    }

    /// Permanently removes a mod from the managed library, prunes it from all playsets, reconciles
    /// `<WT_ROOT>` if it was enabled in the active playset (cleaning any deployed copies/junctions
    /// first!), and deletes its managed library folder on disk.
    ///
    /// Refuses with `GameRunning` while War Thunder is running **only** if the mod is currently
    /// enabled in the active playset.
    pub fn remove_mod_from_library(
        &mut self,
        kind: ModKind,
        mod_id: &str,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        self.ensure_mod_exists(kind, mod_id)?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(kind, mod_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let (stored_path, preview_image) = match kind {
            ModKind::Skin => self
                .store
                .library
                .remove_skin(mod_id)
                .map(|r| (r.stored_path, r.preview_image)),
            ModKind::Sound => self
                .store
                .library
                .remove_sound(mod_id)
                .map(|r| (r.stored_path, r.preview_image)),
            ModKind::Sight => self
                .store
                .library
                .remove_sight(mod_id)
                .map(|r| (r.stored_path, r.preview_image)),
            ModKind::Localization => self
                .store
                .library
                .remove_loc(mod_id)
                .map(|r| (r.stored_path, None)),
            ModKind::Hangar => self
                .store
                .library
                .remove_hangar(mod_id)
                .map(|r| (r.stored_path, r.preview_image)),
            ModKind::Mission => self
                .store
                .library
                .remove_mission(mod_id)
                .map(|r| (r.stored_path, r.preview_image)),
        }
        .ok_or_else(|| CoreError::ModNotFound(mod_id.to_string()))?;

        self.cached_skin_dds_summaries.remove(mod_id);
        if let Some(ref rel) = preview_image {
            self.cached_preview_paths.remove(rel);
        }
        self.store.prune_playsets_against_library();
        self.store.save_settings()?;
        self.store.save_library()?;

        // Reconcile BEFORE deleting the library folder when this mod was active so junctions are
        // cleanly removed first; skip <WT_ROOT> writes when the mod wasn't deployed in the active
        // playset (allowing safe deletion while War Thunder is running).
        let kind_domain = DomainMask::from_mod_kind(kind);
        let report = if enabled_in_active {
            self.reconcile_if_game_configured_scoped(
                mod_kind_to_surface_mask(kind),
                None,
                kind_domain,
            )?
        } else {
            self.rebuild_snapshot_domains(kind_domain | DomainMask::OVERVIEW);
            None
        };

        if stored_path.exists() {
            if stored_path.is_dir() {
                let _ = fs::remove_dir_all(&stored_path);
            } else {
                let _ = fs::remove_file(&stored_path);
            }
        }
        if let Some(rel) = preview_image {
            remove_preview(&self.library_data_paths().previews_dir(), &rel);
        }

        Ok(report)
    }

    /// Sets or replaces a managed mod's preview image from raw image bytes (PNG/JPEG/WebP/BMP/GIF/TGA).
    ///
    /// Stored strictly under `<data_root>/previews/` (never inside `<WT_ROOT>`), so this works
    /// safely even while War Thunder is running.
    pub fn set_mod_preview_bytes(
        &mut self,
        kind: ModKind,
        id: &str,
        bytes: &[u8],
    ) -> Result<SavedPreview, CoreError> {
        self.ensure_preview_supported_mod_exists(kind, id)?;
        let previews_dir = self.library_data_paths().previews_dir();
        let saved = save_preview_from_bytes(&previews_dir, kind, id, bytes)?;
        self.apply_saved_preview(kind, id, &saved)?;
        Ok(saved)
    }

    /// Sets or replaces a managed mod's preview image from a local image file path.
    pub fn set_mod_preview_from_path(
        &mut self,
        kind: ModKind,
        id: &str,
        path: &Path,
    ) -> Result<SavedPreview, CoreError> {
        self.ensure_preview_supported_mod_exists(kind, id)?;
        let previews_dir = self.library_data_paths().previews_dir();
        let saved = save_preview_from_path(&previews_dir, kind, id, path)?;
        self.apply_saved_preview(kind, id, &saved)?;
        Ok(saved)
    }

    /// Generates a 2D preview image from a managed skin's primary diffuse `.dds`/`.tga` texture.
    pub fn generate_skin_dds_preview(&mut self, skin_id: &str) -> Result<SavedPreview, CoreError> {
        let skin = self
            .store
            .library
            .get_skin(skin_id)
            .cloned()
            .ok_or_else(|| CoreError::ModNotFound(skin_id.to_string()))?;
        let previews_dir = self.library_data_paths().previews_dir();
        let saved = mods_generate_skin_dds_preview(&previews_dir, &skin)?;
        self.apply_saved_preview(ModKind::Skin, skin_id, &saved)?;
        Ok(saved)
    }

    /// Removes a managed mod's preview image and thumbnail from `<data_root>/previews/` and clears
    /// its preview metadata.
    pub fn clear_mod_preview(&mut self, kind: ModKind, id: &str) -> Result<(), CoreError> {
        self.ensure_preview_supported_mod_exists(kind, id)?;
        let old_rel = self.set_mod_preview_fields(kind, id, None, None)?;
        if let Some(rel) = old_rel {
            self.cached_preview_paths.remove(&rel);
            remove_preview(&self.library_data_paths().previews_dir(), &rel);
        }
        self.store.save_library()?;
        self.rebuild_snapshot_domains(DomainMask::from_mod_kind(kind));
        Ok(())
    }

    /// Sets or clears the favorite star on a managed mod (never touches `<WT_ROOT>`).
    pub fn set_mod_favorite(
        &mut self,
        kind: ModKind,
        id: &str,
        favorite: bool,
    ) -> Result<(), CoreError> {
        self.ensure_preview_supported_mod_exists(kind, id)?;
        match kind {
            ModKind::Skin => {
                self.store
                    .library
                    .get_skin_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .favorite = favorite;
            }
            ModKind::Sound => {
                self.store
                    .library
                    .get_sound_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .favorite = favorite;
            }
            ModKind::Sight => {
                self.store
                    .library
                    .get_sight_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .favorite = favorite;
            }
            ModKind::Hangar => {
                self.store
                    .library
                    .get_hangar_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .favorite = favorite;
            }
            ModKind::Mission => {
                self.store
                    .library
                    .get_mission_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .favorite = favorite;
            }
            ModKind::Localization => unreachable!("checked by ensure_preview_supported_mod_exists"),
        }
        self.store.save_library()?;
        self.rebuild_snapshot_domains(DomainMask::from_mod_kind(kind));
        Ok(())
    }

    /// Replaces a managed mod's custom tag list with trimmed, case-insensitively deduplicated tags.
    pub fn set_mod_tags(
        &mut self,
        kind: ModKind,
        id: &str,
        tags: Vec<String>,
    ) -> Result<(), CoreError> {
        self.ensure_preview_supported_mod_exists(kind, id)?;
        let normalized = normalize_mod_tags(tags);
        match kind {
            ModKind::Skin => {
                self.store
                    .library
                    .get_skin_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .tags = normalized;
            }
            ModKind::Sound => {
                self.store
                    .library
                    .get_sound_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .tags = normalized;
            }
            ModKind::Sight => {
                self.store
                    .library
                    .get_sight_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .tags = normalized;
            }
            ModKind::Hangar => {
                self.store
                    .library
                    .get_hangar_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .tags = normalized;
            }
            ModKind::Mission => {
                self.store
                    .library
                    .get_mission_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .tags = normalized;
            }
            ModKind::Localization => unreachable!("checked by ensure_preview_supported_mod_exists"),
        }
        self.store.save_library()?;
        self.rebuild_snapshot_domains(DomainMask::from_mod_kind(kind));
        Ok(())
    }

    /// Sets or clears a managed mod's optional external source URL (`http://` or `https://` only).
    pub fn set_mod_source_url(
        &mut self,
        kind: ModKind,
        id: &str,
        url: Option<String>,
    ) -> Result<(), CoreError> {
        self.ensure_preview_supported_mod_exists(kind, id)?;
        let normalized = normalize_source_url(url)?;
        match kind {
            ModKind::Skin => {
                self.store
                    .library
                    .get_skin_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .source_url = normalized;
            }
            ModKind::Sound => {
                self.store
                    .library
                    .get_sound_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .source_url = normalized;
            }
            ModKind::Sight => {
                self.store
                    .library
                    .get_sight_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .source_url = normalized;
            }
            ModKind::Hangar => {
                self.store
                    .library
                    .get_hangar_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .source_url = normalized;
            }
            ModKind::Mission => {
                self.store
                    .library
                    .get_mission_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?
                    .source_url = normalized;
            }
            ModKind::Localization => unreachable!("checked by ensure_preview_supported_mod_exists"),
        }
        self.store.save_library()?;
        self.rebuild_snapshot_domains(DomainMask::from_mod_kind(kind));
        Ok(())
    }

    /// Batch disables or re-enables all `.bank` files belonging to `domain` within `sound_id`
    /// inside `playset_id` (or the active playset when `None`), reconciling `<WT_ROOT>` once if
    /// targeting the active playset.
    pub fn set_sound_domain_disabled(
        &mut self,
        playset_id: Option<&str>,
        sound_id: &str,
        domain: SoundDomainTag,
        disabled: bool,
    ) -> Result<(), CoreError> {
        let target_playset_id = match playset_id {
            Some(id) => id.to_owned(),
            None => self
                .store
                .syncable
                .active_playset_id
                .clone()
                .ok_or(CoreError::NoActivePlayset)?,
        };
        if self
            .store
            .syncable
            .get_playset(&target_playset_id)
            .is_none()
        {
            return Err(wingman_config::ConfigError::PlaysetNotFound(target_playset_id).into());
        }

        let matching_banks: Vec<String> = {
            let sound = self
                .store
                .library
                .get_sound(sound_id)
                .ok_or_else(|| CoreError::ModNotFound(sound_id.to_string()))?;
            sound
                .bank_files
                .iter()
                .filter(|b| classify_bank_domain(b) == domain)
                .cloned()
                .collect()
        };
        if matching_banks.is_empty() {
            return Ok(());
        }

        let is_active =
            self.store.syncable.active_playset_id.as_deref() == Some(target_playset_id.as_str());
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ps = self
            .store
            .syncable
            .get_playset_mut(&target_playset_id)
            .ok_or(wingman_config::ConfigError::PlaysetNotFound(
                target_playset_id,
            ))?;
        for bank in &matching_banks {
            ps.set_sound_bank_disabled(sound_id, bank, disabled);
        }

        self.store.save_settings()?;
        if is_active {
            let _ = self.reconcile_if_game_configured_scoped(
                SurfaceMask::SOUND_MOD,
                None,
                DomainMask::SOUNDS,
            )?;
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
        }
        Ok(())
    }

    /// Batch enables or disables multiple mods of `kind` inside `playset_id` (or the active
    /// playset when `None`) in a single atomic reconciliation. Returns the number of mods whose
    /// enabled state changed.
    pub fn batch_set_mods_enabled(
        &mut self,
        playset_id: Option<&str>,
        kind: ModKind,
        ids: &[String],
        enabled: bool,
    ) -> Result<usize, CoreError> {
        let target_playset_id = match playset_id {
            Some(id) => id.to_owned(),
            None => self
                .store
                .syncable
                .active_playset_id
                .clone()
                .ok_or(CoreError::NoActivePlayset)?,
        };
        if self
            .store
            .syncable
            .get_playset(&target_playset_id)
            .is_none()
        {
            return Err(wingman_config::ConfigError::PlaysetNotFound(target_playset_id).into());
        }

        let mut unique_valid: Vec<String> = Vec::new();
        let mut seen = BTreeSet::new();
        for id in ids {
            if seen.insert(id.as_str()) && self.ensure_mod_exists(kind, id).is_ok() {
                unique_valid.push(id.clone());
            }
        }
        if unique_valid.is_empty() {
            return Ok(0);
        }

        let is_active =
            self.store.syncable.active_playset_id.as_deref() == Some(target_playset_id.as_str());
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ps = self
            .store
            .syncable
            .get_playset_mut(&target_playset_id)
            .ok_or(wingman_config::ConfigError::PlaysetNotFound(
                target_playset_id,
            ))?;
        let mut changed = 0usize;
        for id in &unique_valid {
            let was = ps.is_mod_enabled(kind, id);
            if was != enabled {
                ps.toggle_mod(kind, id, enabled);
                changed += 1;
            }
        }

        if changed == 0 {
            return Ok(0);
        }

        self.store.save_settings()?;
        if is_active {
            let _ = self.reconcile_if_game_configured_scoped(
                mod_kind_to_surface_mask(kind),
                None,
                DomainMask::from_mod_kind(kind),
            )?;
        } else {
            self.rebuild_snapshot_domains(DomainMask::OVERVIEW);
        }
        Ok(changed)
    }

    /// Permanently deletes multiple mods of `kind` from the managed library, prunes playsets,
    /// performs at most one `<WT_ROOT>` reconciliation if any deleted mod was active, and removes
    /// both managed library folders and preview files. Returns the number of deleted mods.
    pub fn batch_delete_mods(&mut self, kind: ModKind, ids: &[String]) -> Result<usize, CoreError> {
        let mut unique_valid: Vec<String> = Vec::new();
        let mut seen = BTreeSet::new();
        for id in ids {
            if seen.insert(id.as_str()) && self.ensure_mod_exists(kind, id).is_ok() {
                unique_valid.push(id.clone());
            }
        }
        if unique_valid.is_empty() {
            return Ok(0);
        }

        let any_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| unique_valid.iter().any(|id| ps.is_mod_enabled(kind, id)));
        if any_active {
            self.ensure_game_not_running()?;
        }

        let mut removed_assets: Vec<(PathBuf, Option<String>)> =
            Vec::with_capacity(unique_valid.len());
        for mod_id in &unique_valid {
            let entry = match kind {
                ModKind::Skin => self
                    .store
                    .library
                    .remove_skin(mod_id)
                    .map(|r| (r.stored_path, r.preview_image)),
                ModKind::Sound => self
                    .store
                    .library
                    .remove_sound(mod_id)
                    .map(|r| (r.stored_path, r.preview_image)),
                ModKind::Sight => self
                    .store
                    .library
                    .remove_sight(mod_id)
                    .map(|r| (r.stored_path, r.preview_image)),
                ModKind::Localization => self
                    .store
                    .library
                    .remove_loc(mod_id)
                    .map(|r| (r.stored_path, None)),
                ModKind::Hangar => self
                    .store
                    .library
                    .remove_hangar(mod_id)
                    .map(|r| (r.stored_path, r.preview_image)),
                ModKind::Mission => self
                    .store
                    .library
                    .remove_mission(mod_id)
                    .map(|r| (r.stored_path, r.preview_image)),
            };
            if let Some(pair) = entry {
                self.cached_skin_dds_summaries.remove(mod_id);
                if let Some(ref rel) = pair.1 {
                    self.cached_preview_paths.remove(rel);
                }
                removed_assets.push(pair);
            }
        }

        let deleted_count = removed_assets.len();
        if deleted_count == 0 {
            return Ok(0);
        }

        self.store.prune_playsets_against_library();
        self.store.save_settings()?;
        self.store.save_library()?;

        let kind_domain = DomainMask::from_mod_kind(kind);
        if any_active {
            let _ = self.reconcile_if_game_configured_scoped(
                mod_kind_to_surface_mask(kind),
                None,
                kind_domain,
            )?;
        } else {
            self.rebuild_snapshot_domains(kind_domain | DomainMask::OVERVIEW);
        }

        let previews_dir = self.library_data_paths().previews_dir();
        for (stored_path, preview_image) in removed_assets {
            if stored_path.exists() {
                if stored_path.is_dir() {
                    let _ = fs::remove_dir_all(&stored_path);
                } else {
                    let _ = fs::remove_file(&stored_path);
                }
            }
            if let Some(rel) = preview_image {
                remove_preview(&previews_dir, &rel);
            }
        }

        Ok(deleted_count)
    }

    /// Adds a trimmed custom tag to each existing mod in `ids` (skipping mods that already carry
    /// the tag case-insensitively). Returns the number of mods updated.
    pub fn batch_add_tag(
        &mut self,
        kind: ModKind,
        ids: &[String],
        tag: &str,
    ) -> Result<usize, CoreError> {
        if kind == ModKind::Localization {
            return Err(wingman_mods::ModsError::InvalidImport(
                "custom tags are not supported on localization records".to_owned(),
            )
            .into());
        }
        let clean = tag.trim();
        if clean.is_empty() {
            return Ok(0);
        }

        let mut seen = BTreeSet::new();
        let mut updated = 0usize;
        for id in ids {
            if !seen.insert(id.as_str()) {
                continue;
            }
            let tags_opt: Option<&mut Vec<String>> = match kind {
                ModKind::Skin => self.store.library.get_skin_mut(id).map(|r| &mut r.tags),
                ModKind::Sound => self.store.library.get_sound_mut(id).map(|r| &mut r.tags),
                ModKind::Sight => self.store.library.get_sight_mut(id).map(|r| &mut r.tags),
                ModKind::Hangar => self.store.library.get_hangar_mut(id).map(|r| &mut r.tags),
                ModKind::Mission => self.store.library.get_mission_mut(id).map(|r| &mut r.tags),
                ModKind::Localization => None,
            };
            if let Some(tags) = tags_opt
                && !tags.iter().any(|t| t.eq_ignore_ascii_case(clean))
            {
                tags.push(clean.to_owned());
                updated += 1;
            }
        }

        if updated > 0 {
            self.store.save_library()?;
            self.rebuild_snapshot_domains(DomainMask::from_mod_kind(kind));
        }
        Ok(updated)
    }

    /// Loads and parses [`SightGeometry`] from a `.blk` file inside a managed custom sight.
    ///
    /// When `blk_rel_path` is `None`, selects the first `.blk` file in the sight package.
    pub fn load_sight_geometry(
        &self,
        sight_id: &str,
        blk_rel_path: Option<&str>,
    ) -> Result<(String, SightGeometry), CoreError> {
        let sight = self
            .store
            .library
            .get_sight(sight_id)
            .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
        Ok(mods_load_sight_geometry(sight, blk_rel_path)?)
    }

    /// Reconciles `<WT_ROOT>` (and `UserSights`) to match the current active playset or Vanilla.
    pub fn reconcile_active_playset(&mut self) -> Result<ReconcileReport, CoreError> {
        self.reconcile_active_playset_scoped(SurfaceMask::ALL, None)
    }

    /// Incrementally reconciles only the surfaces specified in `surfaces`, reusing any cached
    /// [`LocWorkspace`] and optional `dirty_loc_csvs` for `SurfaceMask::LANG`, and rebuilding only
    /// affected snapshot slices.
    fn reconcile_active_playset_scoped(
        &mut self,
        surfaces: SurfaceMask,
        dirty_loc_csvs: Option<BTreeSet<String>>,
    ) -> Result<ReconcileReport, CoreError> {
        self.reconcile_active_playset_scoped_with_domains(
            surfaces,
            dirty_loc_csvs,
            DomainMask::NONE,
        )
    }

    fn reconcile_active_playset_scoped_with_domains(
        &mut self,
        surfaces: SurfaceMask,
        dirty_loc_csvs: Option<BTreeSet<String>>,
        extra_domains: DomainMask,
    ) -> Result<ReconcileReport, CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        let game_paths = GamePaths::new(game_dir);
        let surfaces = if self
            .store
            .ledger
            .game_dir
            .as_deref()
            .is_some_and(|prev| prev != game_paths.root())
        {
            SurfaceMask::ALL
        } else {
            surfaces
        };

        let effective_sights = self.resolve_effective_user_sights_dir();
        let cached_loc_workspace = if surfaces.contains(SurfaceMask::LANG) {
            self.store
                .syncable
                .active_playset_id
                .as_deref()
                .and_then(|id| {
                    let ws = self.loc_workspace_cache.get(id)?;
                    let has_file = self.loc_workspace_bytes.get(id).copied().unwrap_or(0) > 0;
                    if !ws.is_empty() || has_file {
                        Some(Arc::clone(ws))
                    } else {
                        None
                    }
                })
        } else {
            None
        };
        let options = ReconcileOptions {
            strategy: self.store.syncable.deploy_strategy,
            user_sights_dir: effective_sights,
            extra_user_sights_dirs: self.store.local.extra_user_sights_dirs.clone(),
            sync_config_blk: true,
            loc_workspaces_dir: Some(self.library_data_paths().loc_workspaces_dir()),
            surfaces,
            cached_loc_workspace,
            dirty_loc_csvs,
            cross_volume_cache_dir: None,
        };

        let active_playset = self.store.syncable.active_playset().cloned();
        let report = match reconcile_playset(
            active_playset.as_ref(),
            &game_paths,
            &self.store.library,
            &mut self.store.ledger,
            &self.process_checker,
            &options,
        ) {
            Ok(report) => report,
            Err(err) => {
                // Persist any partial on-disk state recorded in the ledger so deployed files
                // are never orphaned after a mid-reconcile failure.
                let _ = self.store.save_ledger();
                return Err(err.into());
            }
        };

        self.store.save_ledger()?;

        // Update cached environment state incrementally without triggering redundant OS process
        // snapshots or crawling `Documents/My Games/WarThunder/Saves` on every switch.
        self.cached_running_processes.clear();
        if surfaces.contains(SurfaceMask::LANG) {
            self.cached_has_lang_dir = game_paths.lang_dir().is_dir();
            self.cached_has_localization_blk = game_paths.localization_blk().is_file();
        }
        if report.config_blk_updated || self.cached_config_blk.is_none() {
            let mgr = ConfigBlkManager::with_process_checker(
                game_paths.root(),
                BorrowedProcessChecker(&self.process_checker),
            );
            self.cached_config_blk = mgr.inspect().ok();
        } else if let (Some(cached), Some(switches)) =
            (self.cached_config_blk.as_mut(), &report.config_switches)
        {
            cached.switches = switches.clone();
            cached.hangar_blk = switches.hangar_blk.clone();
        }

        let mut dirty_domains =
            DomainMask::from_surface_mask(surfaces) | extra_domains | DomainMask::OVERVIEW;
        if report.config_blk_updated {
            dirty_domains |= DomainMask::HANGARS;
        }
        self.rebuild_snapshot_domains(dirty_domains);
        Ok(report)
    }

    /// Inspects a managed custom sight on disk to return its authoritative layout, target
    /// directories, `.blk` files, and missing `matchExpClass` count.
    pub fn inspect_sight(&self, sight_id: &str) -> Result<SightDetails, CoreError> {
        let sight = self
            .store
            .library
            .get_sight(sight_id)
            .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
        Ok(inspect_sight_record(sight)?)
    }

    /// Updates the deployment [`SightScope`] for a bare `.blk` custom sight (and optionally
    /// auto-patches missing `matchExpClass` entries when switching to [`SightScope::AllTanks`]).
    ///
    /// Structured `UserSights/<target>/` packs deploy their original subdirectories verbatim and
    /// cannot have their target directories overwritten. Reconciles `<WT_ROOT>` / `UserSights`
    /// only if the sight is currently enabled in the active playset (refusing while War Thunder is
    /// running).
    pub fn update_sight_scope(
        &mut self,
        sight_id: &str,
        scope: SightScope,
        auto_add_match_exp_class: bool,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let (stored_path, is_structured) = {
            let sight = self
                .store
                .library
                .get_sight(sight_id)
                .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
            let details = inspect_sight_record(sight)?;
            (sight.stored_path.clone(), details.has_subdir_layout)
        };
        if is_structured {
            return Err(wingman_mods::ModsError::InvalidImport(
                "cannot override target scope on a structured UserSights pack".to_owned(),
            )
            .into());
        }

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Sight, sight_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let normalized = normalize_sight_scope(scope);
        let updated_bytes = if normalized == SightScope::AllTanks && auto_add_match_exp_class {
            Some(patch_sight_dir_match_exp_class(&stored_path)?.total_bytes)
        } else {
            None
        };

        let sight = self
            .store
            .library
            .get_sight_mut(sight_id)
            .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
        sight.scope = normalized;
        if let Some(bytes) = updated_bytes {
            sight.byte_size = bytes;
        }
        self.store.save_library()?;

        if enabled_in_active {
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_SIGHTS,
                None,
                DomainMask::SIGHTS,
            )
        } else {
            self.rebuild_snapshot_domains(DomainMask::SIGHTS | DomainMask::OVERVIEW);
            Ok(None)
        }
    }

    /// Updates the applied target vehicles/directories for a managed custom sight — supporting
    /// BOTH structured `UserSights/<target>/` packs (restricting deployment to a subset of the
    /// pack's own supported subdirectories, or `None` for all supported subdirectories) AND bare
    /// `.blk` sights (applying `all_tanks` and/or specific vehicle IDs, including an empty list).
    ///
    /// When a bare `.blk` sight includes `"all_tanks"` and `auto_add_match_exp_class` is `true`,
    /// missing `matchExpClass` entries are losslessly patched automatically.
    pub fn update_sight_targets(
        &mut self,
        sight_id: &str,
        targets: Option<Vec<String>>,
        auto_add_match_exp_class: bool,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        let (stored_path, details) = {
            let sight = self
                .store
                .library
                .get_sight(sight_id)
                .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
            let details = inspect_sight_record(sight)?;
            (sight.stored_path.clone(), details)
        };

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Sight, sight_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let mut updated_bytes = None;
        if details.has_subdir_layout {
            let supported: BTreeMap<String, String> = details
                .target_dirs
                .iter()
                .map(|dir| (dir.to_ascii_lowercase(), dir.clone()))
                .collect();
            let filtered = targets.map(|list| {
                let mut seen = BTreeSet::new();
                let mut out = Vec::new();
                for item in list {
                    let key = item.trim().to_ascii_lowercase();
                    if let Some(canonical) = supported.get(&key)
                        && seen.insert(key)
                    {
                        out.push(canonical.clone());
                    }
                }
                out
            });
            let sight = self
                .store
                .library
                .get_sight_mut(sight_id)
                .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
            sight.selected_targets = filtered;
        } else {
            let mut seen = BTreeSet::new();
            let mut cleaned = Vec::new();
            if let Some(list) = targets {
                for item in list {
                    let trimmed = item.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let key = trimmed.to_ascii_lowercase();
                    if seen.insert(key.clone()) {
                        if key == "all_tanks" {
                            cleaned.push("all_tanks".to_owned());
                        } else {
                            cleaned.push(trimmed.to_owned());
                        }
                    }
                }
            } else {
                cleaned.push("all_tanks".to_owned());
            }

            let includes_all_tanks = cleaned.iter().any(|t| t.eq_ignore_ascii_case("all_tanks"));
            if includes_all_tanks && auto_add_match_exp_class {
                updated_bytes = Some(patch_sight_dir_match_exp_class(&stored_path)?.total_bytes);
            }

            let next_scope = if cleaned.len() == 1 && includes_all_tanks {
                SightScope::AllTanks
            } else {
                SightScope::Vehicles(cleaned)
            };
            let sight = self
                .store
                .library
                .get_sight_mut(sight_id)
                .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
            sight.scope = next_scope;
            sight.selected_targets = None;
            if let Some(bytes) = updated_bytes {
                sight.byte_size = bytes;
            }
        }

        self.store.save_library()?;
        if enabled_in_active {
            if updated_bytes.is_some() {
                for entry in &mut self.store.ledger.entries {
                    if entry.mod_id == sight_id {
                        entry.source_mtime_secs = None;
                    }
                }
            }
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_SIGHTS,
                None,
                DomainMask::SIGHTS,
            )
        } else {
            self.rebuild_snapshot_domains(DomainMask::SIGHTS | DomainMask::OVERVIEW);
            Ok(None)
        }
    }

    /// Losslessly patches missing `matchExpClass` declarations on flat `.blk` files belonging to a
    /// bare custom sight, updates its library metadata, and reconciles `UserSights` if active.
    pub fn patch_sight_match_exp_class(
        &mut self,
        sight_id: &str,
    ) -> Result<(SightPatchReport, Option<ReconcileReport>), CoreError> {
        let (stored_path, is_structured) = {
            let sight = self
                .store
                .library
                .get_sight(sight_id)
                .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;
            let details = inspect_sight_record(sight)?;
            (sight.stored_path.clone(), details.has_subdir_layout)
        };
        if is_structured {
            return Err(wingman_mods::ModsError::InvalidImport(
                "cannot patch matchExpClass on a structured UserSights pack".to_owned(),
            )
            .into());
        }

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Sight, sight_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let patch_report = patch_sight_dir_match_exp_class(&stored_path)?;
        if let Some(sight) = self.store.library.get_sight_mut(sight_id) {
            sight.byte_size = patch_report.total_bytes;
        }
        self.store.save_library()?;

        let reconcile_report = if enabled_in_active {
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_SIGHTS,
                None,
                DomainMask::SIGHTS,
            )?
        } else {
            self.rebuild_snapshot_domains(DomainMask::SIGHTS | DomainMask::OVERVIEW);
            None
        };
        Ok((patch_report, reconcile_report))
    }

    /// Losslessly patches visual/scaling parameters in a managed sight's `.blk` file, updates
    /// library `byte_size`, and reconciles `UserSights` if active.
    pub fn patch_sight_params(
        &mut self,
        sight_id: &str,
        blk_rel: &str,
        patch: &SightParamPatch,
    ) -> Result<(), CoreError> {
        let sight = self
            .store
            .library
            .get_sight(sight_id)
            .cloned()
            .ok_or_else(|| CoreError::ModNotFound(sight_id.to_string()))?;

        let enabled_in_active = self
            .store
            .syncable
            .active_playset()
            .is_some_and(|ps| ps.is_mod_enabled(ModKind::Sight, sight_id));
        if enabled_in_active {
            self.ensure_game_not_running()?;
        }

        let target_path = resolve_mod_blk_path(&sight.stored_path, blk_rel)?;
        let bytes = fs::read(&target_path).map_err(|e| CoreError::io(&target_path, e))?;
        let decoded = decode_blk_bytes(&bytes)?;
        let patched = blk_patch_sight_params(&decoded.text, patch)?;
        atomic_write_raw(&target_path, patched.as_bytes())?;

        let total_bytes = directory_total_bytes(&sight.stored_path)?;
        if let Some(rec) = self.store.library.get_sight_mut(sight_id) {
            rec.byte_size = total_bytes;
        }
        self.store.save_library()?;

        if enabled_in_active {
            for entry in &mut self.store.ledger.entries {
                if entry.mod_id == sight_id {
                    entry.source_mtime_secs = None;
                }
            }
            let _ = self.reconcile_if_game_configured_scoped(
                SurfaceMask::USER_SIGHTS,
                None,
                DomainMask::SIGHTS,
            )?;
        } else {
            self.rebuild_snapshot_domains(DomainMask::SIGHTS | DomainMask::OVERVIEW);
        }
        Ok(())
    }

    /// Enables `debug { testLocalization:b=yes }` in `<WT_ROOT>/config.blk` so War Thunder
    /// generates the official `<WT_ROOT>/lang/` CSV base files on next launch.
    pub fn enable_test_localization(&mut self) -> Result<(), CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        self.ensure_game_not_running()?;
        let mgr = ConfigBlkManager::with_process_checker(
            &game_dir,
            BorrowedProcessChecker(&self.process_checker),
        );
        mgr.apply_patch(&ConfigPatchRequest {
            enable_sound_mod: None,
            test_localization: Some(true),
            hangar_blk: None,
        })?;
        self.refresh_environment();
        Ok(())
    }

    /// Reloads the read-only official `<WT_ROOT>/lang/*.csv` base catalog from disk.
    pub fn refresh_loc_base(&mut self) -> AppSnapshot {
        if let Some(game_dir) = &self.store.local.game_dir {
            let gp = GamePaths::new(game_dir.clone());
            let lang_dir = gp.lang_dir();
            self.cached_has_lang_dir = lang_dir.is_dir();
            self.cached_has_localization_blk = gp.localization_blk().is_file();
            self.loc_base_catalog =
                Arc::new(LocBaseCatalog::load_from_lang_dir(&lang_dir).unwrap_or_default());
            self.cached_loc_base_fingerprint = if self.cached_has_lang_dir {
                LocBaseFingerprint::compute(&lang_dir, self.cached_game_version.as_deref()).ok()
            } else {
                None
            };
            self.cached_vehicle_names = self.loc_base_catalog.extract_vehicle_names();
        } else {
            self.cached_has_lang_dir = false;
            self.cached_has_localization_blk = false;
            self.cached_loc_base_fingerprint = None;
            self.cached_vehicle_names.clear();
            self.loc_base_catalog = Arc::new(LocBaseCatalog::default());
        }
        self.rebuild_active_vehicle_names_cache();
        self.rebuild_snapshot_domains(DomainMask::LOC | DomainMask::OVERVIEW | DomainMask::SKINS);
        self.snapshot.clone()
    }

    /// Validates an edited localization string against its official base text from
    /// `<WT_ROOT>/lang/<target_csv>` (checks balanced `<color=...>` tags and placeholder parity).
    #[must_use]
    pub fn validate_loc_entry_text(
        &self,
        target_csv: &str,
        key: &str,
        language: &str,
        edited: &str,
    ) -> Vec<LocValidationIssue> {
        let base_val = self
            .loc_base_catalog
            .get_base_value(target_csv, key, language)
            .unwrap_or("");
        validate_loc_entry(base_val, edited)
    }

    /// Exports a playset's localization workspace (or Vanilla) as a clean standalone Paradigm A
    /// pack directory under `out_dir` (`lang/localization.blk` + `lang/<pack>/<pack>_*.csv`).
    pub fn export_loc_workspace_as_pack(
        &self,
        playset_id: Option<&str>,
        pack_name: &str,
        out_dir: &Path,
    ) -> Result<LocExportReport, CoreError> {
        let ws = self.load_loc_workspace(playset_id);
        Ok(export_workspace_as_paradigm_a_dir(&ws, pack_name, out_dir)?)
    }

    /// Copies overridden localization values from `from_lang` to `to_lang` across the target
    /// playset's workspace (defaulting to the active playset when `playset_id` is `None`).
    ///
    /// Returns the number of cells copied and reconciles `<WT_ROOT>/lang/` if the target playset
    /// is active.
    pub fn copy_loc_language_column(
        &mut self,
        playset_id: Option<&str>,
        from_lang: &str,
        to_lang: &str,
        only_empty: bool,
    ) -> Result<usize, CoreError> {
        let target_id = match playset_id {
            Some(id) => {
                if self.store.syncable.get_playset(id).is_none() {
                    return Err(wingman_config::ConfigError::PlaysetNotFound(id.to_string()).into());
                }
                id.to_owned()
            }
            None => self
                .store
                .syncable
                .active_playset_id
                .clone()
                .ok_or(CoreError::NoActivePlayset)?,
        };

        let is_active =
            self.store.syncable.active_playset_id.as_deref() == Some(target_id.as_str());
        if is_active {
            self.ensure_game_not_running()?;
        }

        let lib_paths = self.library_data_paths();
        let ws_path = lib_paths.loc_workspace_file(&target_id);
        let mut ws = self.load_loc_workspace(Some(&target_id));
        let copied = ws.copy_language_column(from_lang, to_lang, only_empty, MANUAL_SOURCE_ID);
        if copied == 0 {
            return Ok(0);
        }

        ws.save_json(&ws_path)?;
        let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
        self.loc_workspace_cache
            .insert(target_id.clone(), Arc::new(ws));
        self.loc_workspace_bytes.insert(target_id, bytes);

        if is_active {
            let _ =
                self.reconcile_if_game_configured_scoped(SurfaceMask::LANG, None, DomainMask::LOC)?;
        } else {
            self.rebuild_snapshot_domains(DomainMask::LOC | DomainMask::OVERVIEW);
        }
        Ok(copied)
    }

    /// Loads the localization workspace for `playset_id` (or an empty workspace for Vanilla),
    /// reusing the in-memory cache when available.
    pub fn load_loc_workspace(&self, playset_id: Option<&str>) -> LocWorkspace {
        let Some(id) = playset_id else {
            return LocWorkspace::new("vanilla");
        };
        if let Some(cached) = self.loc_workspace_cache.get(id) {
            return (**cached).clone();
        }
        let path = self.library_data_paths().loc_workspace_file(id);
        LocWorkspace::load_or_default(&path, id).unwrap_or_else(|_| LocWorkspace::new(id))
    }

    /// Returns immutable `Arc` snapshots of the official CSV base catalog and the requested
    /// playset's [`LocWorkspace`] so UI background threads can execute fuzzy search and lazy row
    /// materialization with zero mutex contention.
    pub fn loc_query_context(
        &mut self,
        playset_id: Option<&str>,
    ) -> (Arc<LocBaseCatalog>, Arc<LocWorkspace>) {
        let ws = match playset_id {
            None => Arc::new(LocWorkspace::new("vanilla")),
            Some(id) => {
                if let Some(cached) = self.loc_workspace_cache.get(id) {
                    Arc::clone(cached)
                } else {
                    let path = self.library_data_paths().loc_workspace_file(id);
                    let bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    let loaded = Arc::new(
                        LocWorkspace::load_or_default(&path, id)
                            .unwrap_or_else(|_| LocWorkspace::new(id)),
                    );
                    self.loc_workspace_cache
                        .insert(id.to_string(), Arc::clone(&loaded));
                    self.loc_workspace_bytes.insert(id.to_string(), bytes);
                    loaded
                }
            }
        };
        (Arc::clone(&self.loc_base_catalog), ws)
    }

    /// Queries and fuzzy-searches localization CSV rows for `playset_id` (`None` = Vanilla).
    pub fn query_loc_rows(
        &self,
        playset_id: Option<&str>,
        params: &LocQueryParams,
    ) -> (Vec<LocRowView>, usize) {
        let ws = self.load_loc_workspace(playset_id);
        query_workspace_rows(&self.loc_base_catalog, &ws, params)
    }

    /// Toggles the favorite bookmark for `(target_csv, key)` inside `playset_id`'s workspace.
    ///
    /// Favorites are stored exclusively in `<data_root>/loc_workspaces/<playset_id>.json` and
    /// never written into `<WT_ROOT>/lang/`, so this operation never triggers game deployment and
    /// remains available even while War Thunder is running.
    pub fn toggle_loc_favorite(
        &mut self,
        playset_id: &str,
        target_csv: &str,
        key: &str,
    ) -> Result<bool, CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }
        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        let lib_paths = self.library_data_paths();
        let ws_path = lib_paths.loc_workspace_file(playset_id);
        let mut ws = self.load_loc_workspace(Some(playset_id));
        let is_fav = ws.toggle_favorite(target_csv, key);
        ws.save_json(&ws_path)?;
        let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        self.loc_workspace_bytes
            .insert(playset_id.to_string(), bytes);
        self.rebuild_snapshot_domains(if is_active {
            DomainMask::LOC
        } else {
            DomainMask::NONE
        });
        Ok(is_fav)
    }

    /// Returns all language column values (base + current override + source) for `(target_csv, key)`.
    pub fn get_loc_entry_languages(
        &self,
        playset_id: Option<&str>,
        target_csv: &str,
        key: &str,
    ) -> Vec<LocCellDetail> {
        let ws = self.load_loc_workspace(playset_id);
        let mut langs: BTreeSet<String> = BTreeSet::new();
        let base_map = self
            .loc_base_catalog
            .files
            .get(target_csv)
            .map(|f| f.all_language_values(key))
            .unwrap_or_default();
        for lang in base_map.keys() {
            langs.insert(lang.clone());
        }
        if let Some(ws_langs) = ws.overrides.get(target_csv).and_then(|k| k.get(key)) {
            for lang in ws_langs.keys() {
                langs.insert(lang.clone());
            }
        }
        for lang in &self.loc_base_catalog.languages {
            langs.insert(lang.clone());
        }

        let mut ordered: Vec<String> = langs.into_iter().collect();
        ordered.sort_by(|a, b| {
            let rank = |s: &str| match s.to_ascii_lowercase().as_str() {
                "chinese" => 0,
                "english" => 1,
                "tchinese" => 2,
                "russian" => 3,
                _ => 10,
            };
            rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
        });

        ordered
            .into_iter()
            .map(|language| {
                let base_value = base_map.get(&language).cloned().unwrap_or_default();
                let ov = ws.get_override(target_csv, key, &language);
                let current_value = ov
                    .map(|o| o.value.clone())
                    .unwrap_or_else(|| base_value.clone());
                LocCellDetail {
                    language,
                    base_value,
                    current_value,
                    is_modified: ov.is_some(),
                    source_id: ov.map(|o| o.source_id.clone()),
                    source_label: ov.map(|o| ws.source_label(&o.source_id)),
                }
            })
            .collect()
    }

    /// Compiles `target_csv` overlaid with `playset_id`'s workspace overrides into a standard
    /// War Thunder semicolon CSV string for read-only/source preview in `wingman-editor`.
    pub fn render_effective_csv_preview(
        &self,
        playset_id: Option<&str>,
        target_csv: &str,
    ) -> Option<String> {
        let base_file = self.loc_base_catalog.files.get(target_csv)?;
        let ws = self.load_loc_workspace(playset_id);
        if ws.is_empty() {
            return Some(base_file.table.to_csv_string());
        }
        let pure = ws.to_pure_overlay();
        let (compiled, _) =
            compile_overlays_onto_table(&base_file.table, target_csv, &[pure], true);
        Some(compiled.to_csv_string())
    }

    /// Directly edits a single CSV cell inside `playset_id`'s localization workspace with instant
    /// atomic auto-save.
    ///
    /// - When `value` equals the official base text, removes the override cleanly.
    /// - When `playset_id` is the active playset, enforces War Thunder is not running and deploys
    ///   clean Paradigm A CSVs (zero source metadata in `<WT_ROOT>/lang/`).
    /// - When `playset_id` is an inactive playset, mutates ONLY `library/loc_workspaces/` even
    ///   while War Thunder is running.
    pub fn set_loc_entry(
        &mut self,
        playset_id: &str,
        target_csv: &str,
        key: &str,
        language: &str,
        value: String,
        manual_source_label: &str,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }
        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let lib_paths = self.library_data_paths();
        let ws_path = lib_paths.loc_workspace_file(playset_id);
        let mut ws = self.load_loc_workspace(Some(playset_id));

        let base_val = self
            .loc_base_catalog
            .get_base_value(target_csv, key, language)
            .map(str::to_string);
        let source = LocSourceRecord {
            id: MANUAL_SOURCE_ID.to_string(),
            label: manual_source_label.to_string(),
            kind: LocSourceKind::Manual,
            created_at: unix_timestamp_secs(),
            paradigm: None,
        };
        let changed = ws.set_override(
            target_csv,
            key,
            language,
            value,
            base_val.as_deref(),
            source,
        );
        if !changed {
            return Ok(None);
        }

        ws.save_json(&ws_path)?;
        let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        self.loc_workspace_bytes
            .insert(playset_id.to_string(), bytes);
        if is_active {
            let dirty = BTreeSet::from([target_csv.to_owned()]);
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::LANG,
                Some(dirty),
                DomainMask::LOC,
            )
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            Ok(None)
        }
    }

    /// Reverts a single overridden CSV cell back to the official default inside `playset_id`.
    pub fn revert_loc_entry(
        &mut self,
        playset_id: &str,
        target_csv: &str,
        key: &str,
        language: &str,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }
        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ws_path = self.library_data_paths().loc_workspace_file(playset_id);
        let mut ws = self.load_loc_workspace(Some(playset_id));
        if !ws.revert_entry(target_csv, key, language) {
            return Ok(None);
        }
        ws.save_json(&ws_path)?;
        let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        self.loc_workspace_bytes
            .insert(playset_id.to_string(), bytes);
        if is_active {
            let dirty = BTreeSet::from([target_csv.to_owned()]);
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::LANG,
                Some(dirty),
                DomainMask::LOC,
            )
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            Ok(None)
        }
    }

    /// Reverts all overrides originating from `source_id` (e.g. an imported pack batch or all
    /// manual edits) inside `playset_id`.
    pub fn revert_loc_source(
        &mut self,
        playset_id: &str,
        source_id: &str,
    ) -> Result<(usize, Option<ReconcileReport>), CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }
        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ws_path = self.library_data_paths().loc_workspace_file(playset_id);
        let mut ws = self.load_loc_workspace(Some(playset_id));
        let removed = ws.revert_source(source_id);
        if removed == 0 {
            return Ok((0, None));
        }
        ws.save_json(&ws_path)?;
        let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        self.loc_workspace_bytes
            .insert(playset_id.to_string(), bytes);
        let report = if is_active {
            self.reconcile_if_game_configured_scoped(SurfaceMask::LANG, None, DomainMask::LOC)?
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            None
        };
        Ok((removed, report))
    }

    /// Global reset to default: clears ALL custom localization overrides in `playset_id`
    /// (preserving favorites) and cleanly unmounts `localization.blk` entries when active.
    pub fn revert_all_loc_entries(
        &mut self,
        playset_id: &str,
    ) -> Result<(usize, Option<ReconcileReport>), CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }
        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let ws_path = self.library_data_paths().loc_workspace_file(playset_id);
        let mut ws = self.load_loc_workspace(Some(playset_id));
        let removed = ws.revert_all();
        if removed == 0 {
            return Ok((0, None));
        }
        ws.save_json(&ws_path)?;
        let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        self.loc_workspace_bytes
            .insert(playset_id.to_string(), bytes);
        let report = if is_active {
            self.reconcile_if_game_configured_scoped(SurfaceMask::LANG, None, DomainMask::LOC)?
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            None
        };
        Ok((removed, report))
    }

    /// Extracts an imported localization archive, folder, or `.csv` and computes a 3-way diff
    /// preview against the official base catalog and `playset_id`'s workspace.
    ///
    /// Prefer [`Self::preview_loc_pack_diff_mut`] when holding `&mut self` to reuse staged
    /// extractions and cache parsed [`ExtractedLocPackForDiff`] across language-filter switches.
    pub fn preview_loc_pack_diff(
        &self,
        playset_id: Option<&str>,
        source_path: &Path,
        selected_variant_id: Option<&str>,
        language_filter: Option<&str>,
        include_unreferenced: bool,
    ) -> Result<LocPackDiffPreview, CoreError> {
        let extracted = if let Some(entry) = self.find_staged_import(source_path) {
            if let Some(cached) =
                staged_loc_pack_cache_hit(entry, selected_variant_id, include_unreferenced)
            {
                cached.clone()
            } else {
                extract_loc_pack_for_diff_from_extracted(
                    &entry.extracted,
                    &entry.sniff,
                    selected_variant_id,
                    include_unreferenced,
                )?
            }
        } else {
            extract_loc_pack_for_diff(source_path, selected_variant_id, include_unreferenced)?
        };
        let ws = self.load_loc_workspace(playset_id);
        let base_opt = (!self.loc_base_catalog.files.is_empty()).then_some(&*self.loc_base_catalog);
        let plan = compute_pack_diff(
            extracted.pack_name,
            extracted.paradigm,
            &extracted.patches,
            base_opt,
            &ws,
            language_filter,
        );

        Ok(LocPackDiffPreview {
            source_path: source_path.to_path_buf(),
            variants: extracted.variants,
            selected_variant_id: extracted.selected_variant_id,
            mutually_exclusive: extracted.mutually_exclusive,
            warnings: extracted.warnings,
            language_filter: language_filter.map(str::to_owned),
            include_unreferenced,
            plan,
        })
    }

    /// Computes a 3-way localization pack diff preview, staging `source_path` on demand (or
    /// reusing an existing staged extraction from [`Self::sniff_path_staged`]) and caching the
    /// parsed [`ExtractedLocPackForDiff`] per `(variant_id, include_unreferenced)` so switching
    /// `language_filter` in Localization Diff Review recomputes purely in memory with zero
    /// re-extraction and zero CSV re-parsing.
    pub fn preview_loc_pack_diff_mut(
        &mut self,
        playset_id: Option<&str>,
        source_path: &Path,
        selected_variant_id: Option<&str>,
        language_filter: Option<&str>,
        include_unreferenced: bool,
    ) -> Result<LocPackDiffPreview, CoreError> {
        if !self.touch_staged_import(source_path) {
            let staging_parent = self.staging_dir();
            let (extracted, mut sniff) = mods_sniff_path_staged(
                source_path,
                Some(&staging_parent),
                ExtractBudget::default(),
            )?;
            populate_existing_matches(&mut sniff, &self.store.library);
            let key = canonical_staging_key(source_path);
            self.insert_staged_import(StagedImportEntry {
                canonical_key: key,
                extracted,
                sniff,
                loc_pack_cache: None,
            });
        }

        let entry = self
            .staged_imports
            .back_mut()
            .expect("staged entry was just touched or inserted");
        let cache_hit =
            staged_loc_pack_cache_hit(entry, selected_variant_id, include_unreferenced).is_some();
        if !cache_hit {
            let parsed = extract_loc_pack_for_diff_from_extracted(
                &entry.extracted,
                &entry.sniff,
                selected_variant_id,
                include_unreferenced,
            )?;
            entry.loc_pack_cache = Some((
                selected_variant_id.map(str::to_owned),
                include_unreferenced,
                parsed,
            ));
        }

        // Ensure workspace is cached before borrowing both `loc_base_catalog` and `staged_imports`.
        let (catalog, ws) = self.loc_query_context(playset_id);
        let cached_pack = &self
            .staged_imports
            .back()
            .and_then(|e| e.loc_pack_cache.as_ref())
            .expect("loc_pack_cache populated above")
            .2;

        let base_opt = (!catalog.files.is_empty()).then_some(&*catalog);
        let plan = compute_pack_diff(
            cached_pack.pack_name.clone(),
            cached_pack.paradigm,
            &cached_pack.patches,
            base_opt,
            &ws,
            language_filter,
        );

        Ok(LocPackDiffPreview {
            source_path: source_path.to_path_buf(),
            variants: cached_pack.variants.clone(),
            selected_variant_id: cached_pack.selected_variant_id.clone(),
            mutually_exclusive: cached_pack.mutually_exclusive,
            warnings: cached_pack.warnings.clone(),
            language_filter: language_filter.map(str::to_owned),
            include_unreferenced,
            plan,
        })
    }

    /// Merges selected diff items from an imported localization pack into `playset_id`'s
    /// workspace under a new origin batch and deploys clean Paradigm A CSVs when active & idle.
    pub fn apply_loc_pack_diff(
        &mut self,
        playset_id: &str,
        pack_name: &str,
        paradigm: LocParadigm,
        items: &[LocDiffApplyItem],
    ) -> Result<(String, usize, Option<ReconcileReport>), CoreError> {
        if self.store.syncable.get_playset(playset_id).is_none() {
            return Err(
                wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()).into(),
            );
        }
        let is_active = self.store.syncable.active_playset_id.as_deref() == Some(playset_id);
        if is_active {
            self.ensure_game_not_running()?;
        }

        let lib_paths = self.library_data_paths();
        let ws_path = lib_paths.loc_workspace_file(playset_id);
        let mut ws = self.load_loc_workspace(Some(playset_id));

        let (source_id, applied) = apply_diff_items_to_workspace(
            &mut ws,
            pack_name,
            paradigm,
            items,
            unix_timestamp_secs(),
        );
        if applied == 0 {
            return Ok((source_id, 0, None));
        }

        ws.save_json(&ws_path)?;
        let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        self.loc_workspace_bytes
            .insert(playset_id.to_string(), bytes);
        let report = if is_active {
            let dirty_csvs: BTreeSet<String> = items.iter().map(|i| i.target_csv.clone()).collect();
            self.reconcile_if_game_configured_scoped(
                SurfaceMask::LANG,
                Some(dirty_csvs),
                DomainMask::LOC,
            )?
        } else {
            self.rebuild_snapshot_domains(DomainMask::NONE);
            None
        };
        Ok((source_id, applied, report))
    }

    /// One-time lossless migration:
    /// 1. Moves any legacy `library/loc_workspaces/*.json` files to `<data_root>/loc_workspaces/`.
    /// 2. Folds legacy `Playset.enabled_locs` overlays into per-playset `LocWorkspace` JSONs.
    /// 3. Removes empty legacy `library/loc_workspaces`, `library/loc_overlays`, and
    ///    `library/loc_base` directories so `library/` stays strictly for asset mods.
    fn migrate_legacy_loc_playsets(&mut self) {
        let lib_paths = self.library_data_paths();

        // 1. Move any legacy workspace JSONs from `library/loc_workspaces/` to `<root>/loc_workspaces/`
        let legacy_ws_dir = lib_paths.legacy_loc_workspaces_dir();
        if legacy_ws_dir.is_dir()
            && let Ok(entries) = fs::read_dir(&legacy_ws_dir)
        {
            let target_dir = lib_paths.loc_workspaces_dir();
            for entry in entries.filter_map(Result::ok) {
                let src = entry.path();
                if src.is_file()
                    && let Some(name) = src.file_name()
                {
                    let dst = target_dir.join(name);
                    if !dst.exists() {
                        let _ = fs::create_dir_all(&target_dir);
                        if fs::rename(&src, &dst).is_err() && fs::copy(&src, &dst).is_ok() {
                            let _ = fs::remove_file(&src);
                        }
                    } else {
                        let _ = fs::remove_file(&src);
                    }
                }
            }
        }

        // 2. Fold legacy `Playset.enabled_locs` overlays into workspaces
        for ps in &self.store.syncable.playsets {
            if ps.enabled_locs.is_empty() {
                continue;
            }
            let ws_path = lib_paths.loc_workspace_file(&ps.id);
            if ws_path.is_file() {
                continue;
            }
            let mut ws = LocWorkspace::new(&ps.id);
            let mut migrated_any = false;
            for loc_id in &ps.enabled_locs {
                let Some(rec) = self.store.library.get_loc(loc_id) else {
                    continue;
                };
                let overlay_json = if rec.stored_path.is_dir() {
                    rec.stored_path.join("overlay.json")
                } else {
                    rec.stored_path.clone()
                };
                if let Ok(ov) = LocOverlay::load_json(&overlay_json) {
                    let source = LocSourceRecord {
                        id: format!("legacy-{}", rec.id),
                        label: rec.display_name.clone(),
                        kind: LocSourceKind::ImportedPack,
                        created_at: rec.imported_at,
                        paradigm: Some(rec.paradigm),
                    };
                    if ws.merge_legacy_overlay(&ov, source) > 0 {
                        migrated_any = true;
                    }
                }
            }
            if migrated_any && ws.save_json(&ws_path).is_ok() {
                let bytes = fs::metadata(&ws_path).map(|m| m.len()).unwrap_or(0);
                self.loc_workspace_cache.insert(ps.id.clone(), Arc::new(ws));
                self.loc_workspace_bytes.insert(ps.id.clone(), bytes);
            }
        }

        // 3. Remove empty legacy localization directories from `library/`
        for legacy_dir in [
            lib_paths.legacy_loc_workspaces_dir(),
            lib_paths.loc_overlays_dir(),
            lib_paths.loc_base_dir(),
        ] {
            if legacy_dir.is_dir() {
                let _ = fs::remove_dir(&legacy_dir);
            }
        }
    }

    /// Opens the configured War Thunder game directory in the OS file manager.
    pub fn open_game_dir(&self) -> Result<(), CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .as_ref()
            .ok_or(CoreError::NoGameDirConfigured)?;
        open_path(game_dir)?;
        Ok(())
    }

    /// Opens the configured managed library / backup directory in the OS file manager.
    pub fn open_backup_dir(&self) -> Result<(), CoreError> {
        let dir = &self.store.local.backup_dir;
        fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
        open_path(dir)?;
        Ok(())
    }

    /// Reveals a managed mod's stored location in the OS file manager.
    pub fn reveal_mod(&self, kind: ModKind, mod_id: &str) -> Result<(), CoreError> {
        let path = match kind {
            ModKind::Skin => self.store.library.get_skin(mod_id).map(|r| &r.stored_path),
            ModKind::Sound => self.store.library.get_sound(mod_id).map(|r| &r.stored_path),
            ModKind::Sight => self.store.library.get_sight(mod_id).map(|r| &r.stored_path),
            ModKind::Localization => self.store.library.get_loc(mod_id).map(|r| &r.stored_path),
            ModKind::Hangar => self
                .store
                .library
                .get_hangar(mod_id)
                .map(|r| &r.stored_path),
            ModKind::Mission => self
                .store
                .library
                .get_mission(mod_id)
                .map(|r| &r.stored_path),
        }
        .ok_or_else(|| CoreError::ModNotFound(mod_id.to_string()))?;

        reveal_in_file_explorer(path)?;
        Ok(())
    }

    /// Restores `<WT_ROOT>/config.blk` from `<WT_ROOT>/config.blk.wt-wingman.bak` (refusing while
    /// War Thunder is running) and refreshes live environment state.
    pub fn restore_config_blk_backup(&mut self) -> Result<(), CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        self.ensure_game_not_running()?;
        let mgr = ConfigBlkManager::with_process_checker(
            &game_dir,
            BorrowedProcessChecker(&self.process_checker),
        );
        mgr.restore_from_backup()?;
        self.refresh_environment();
        Ok(())
    }

    /// Launches the configured War Thunder installation using the appropriate Steam URI, Epic
    /// launcher/URI, Gaijin `launcher.exe`, or `aces.exe` fallback.
    pub fn launch_war_thunder(&self) -> Result<(), CoreError> {
        let game_dir = self
            .store
            .local
            .game_dir
            .as_ref()
            .ok_or(CoreError::NoGameDirConfigured)?;

        let install = if let Some(found) = self
            .discovered_installations
            .iter()
            .find(|inst| inst.root == *game_dir)
        {
            found.clone()
        } else {
            let source = self
                .store
                .local
                .known_game_dirs
                .iter()
                .find(|rec| rec.path == *game_dir)
                .map(|rec| map_game_dir_source(rec.source))
                .unwrap_or(InstallSource::Manual);
            validate_game_root_with_source(game_dir, source)?
        };

        launch_game(&install)?;
        Ok(())
    }

    /// Exports `settings.toml`, optional `local.toml`, and `loc_workspaces/*.json` into `out_zip`.
    pub fn export_config_backup_zip(
        &self,
        out_zip: &Path,
        include_local: bool,
    ) -> Result<BackupExportReport, CoreError> {
        let options = BackupExportOptions {
            include_local_config: include_local,
        };
        Ok(export_config_backup_zip_with_options(
            self.store.paths(),
            out_zip,
            &options,
        )?)
    }

    /// Restores configuration and localization workspaces from `zip_path` (refusing while War
    /// Thunder is running), reloads [`ConfigStore`] from disk, and refreshes the snapshot.
    pub fn import_config_backup_zip(
        &mut self,
        zip_path: &Path,
    ) -> Result<BackupImportReport, CoreError> {
        self.ensure_game_not_running()?;
        let data_paths = self.store.paths().clone();
        let report = config_import_config_backup_zip(zip_path, &data_paths)?;
        self.store = ConfigStore::open(data_paths)?;
        self.loc_workspace_cache.clear();
        self.loc_workspace_bytes.clear();
        self.staged_imports.clear();
        self.refresh_environment();
        Ok(report)
    }

    /// Exports a redacted diagnostics `.zip` bundle (settings, ledger summary, redacted logs, and
    /// runtime metadata) to `out_zip`.
    pub fn export_diagnostics_zip(&self, out_zip: &Path) -> Result<PathBuf, CoreError> {
        let install_source = self
            .store
            .local
            .game_dir
            .as_ref()
            .and_then(|g| {
                self.store
                    .local
                    .known_game_dirs
                    .iter()
                    .find(|rec| &rec.path == g)
            })
            .map(|rec| match rec.source {
                GameDirSource::Steam => "steam".to_owned(),
                GameDirSource::GaijinLauncher => "gaijin".to_owned(),
                GameDirSource::Manual => "manual".to_owned(),
            });

        let mut extra = BTreeMap::new();
        if let Some(ref ps_id) = self.store.syncable.active_playset_id {
            extra.insert("active_playset_id".to_owned(), ps_id.clone());
        }
        if let Some(fmod_ver) = self.cached_game_fmod_version {
            extra.insert("game_fmod_version".to_owned(), fmod_ver.to_string());
        }
        extra.insert(
            "library_skins".to_owned(),
            self.store.library.skins.len().to_string(),
        );
        extra.insert(
            "library_sounds".to_owned(),
            self.store.library.sounds.len().to_string(),
        );
        extra.insert(
            "library_sights".to_owned(),
            self.store.library.sights.len().to_string(),
        );
        extra.insert(
            "library_hangars".to_owned(),
            self.store.library.hangars.len().to_string(),
        );
        extra.insert(
            "library_missions".to_owned(),
            self.store.library.missions.len().to_string(),
        );

        let info = DiagnosticsInfo {
            app_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            os_info: Some(format!(
                "{} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            )),
            game_version: self.cached_game_version.clone(),
            install_source,
            extra,
        };
        Ok(config_export_diagnostics_zip(
            self.store.paths(),
            &info,
            out_zip,
        )?)
    }

    fn resolve_blk_editable_mod_root(
        &self,
        kind: ModKind,
        mod_id: &str,
    ) -> Result<PathBuf, CoreError> {
        match kind {
            ModKind::Skin => self
                .store
                .library
                .get_skin(mod_id)
                .map(|r| r.stored_path.clone())
                .ok_or_else(|| CoreError::ModNotFound(mod_id.to_string())),
            ModKind::Sight => self
                .store
                .library
                .get_sight(mod_id)
                .map(|r| r.stored_path.clone())
                .ok_or_else(|| CoreError::ModNotFound(mod_id.to_string())),
            ModKind::Hangar => self
                .store
                .library
                .get_hangar(mod_id)
                .map(|r| r.stored_path.clone())
                .ok_or_else(|| CoreError::ModNotFound(mod_id.to_string())),
            ModKind::Mission => self
                .store
                .library
                .get_mission(mod_id)
                .map(|r| r.stored_path.clone())
                .ok_or_else(|| CoreError::ModNotFound(mod_id.to_string())),
            ModKind::Sound | ModKind::Localization => Err(wingman_mods::ModsError::InvalidImport(
                format!("mod kind {kind:?} does not support direct .blk editing"),
            )
            .into()),
        }
    }

    fn resolve_effective_user_sights_dir(&self) -> Option<PathBuf> {
        if let Some(explicit) = &self.override_user_sights_dir {
            return Some(explicit.clone());
        }
        // Prefer modern per-UID `Saves/<UID>/production/UserSights` when detected, else fall back
        // to `<WT_ROOT>/UserSights` (represented by `None` in `ReconcileOptions`).
        self.discovered_user_sights
            .iter()
            .find(|loc| !loc.is_legacy_game_dir)
            .map(|loc| loc.path.clone())
    }

    fn ensure_game_not_running(&self) -> Result<(), CoreError> {
        let running = self.process_checker.running_war_thunder_processes();
        if !running.is_empty() {
            return Err(wingman_mods::ModsError::GameRunning {
                processes: running.into_iter().map(|p| p.name).collect(),
            }
            .into());
        }
        Ok(())
    }

    fn ensure_mod_exists(&self, kind: ModKind, mod_id: &str) -> Result<(), CoreError> {
        let exists = match kind {
            ModKind::Skin => self.store.library.get_skin(mod_id).is_some(),
            ModKind::Sound => self.store.library.get_sound(mod_id).is_some(),
            ModKind::Sight => self.store.library.get_sight(mod_id).is_some(),
            ModKind::Localization => self.store.library.get_loc(mod_id).is_some(),
            ModKind::Hangar => self.store.library.get_hangar(mod_id).is_some(),
            ModKind::Mission => self.store.library.get_mission(mod_id).is_some(),
        };
        if exists {
            Ok(())
        } else {
            Err(CoreError::ModNotFound(mod_id.to_string()))
        }
    }

    fn ensure_preview_supported_mod_exists(
        &self,
        kind: ModKind,
        mod_id: &str,
    ) -> Result<(), CoreError> {
        if kind == ModKind::Localization {
            return Err(wingman_mods::ModsError::InvalidImport(
                "preview/metadata actions are not supported for localization records".to_owned(),
            )
            .into());
        }
        self.ensure_mod_exists(kind, mod_id)
    }

    fn set_mod_preview_fields(
        &mut self,
        kind: ModKind,
        id: &str,
        rel_path: Option<String>,
        dimensions: Option<[u32; 2]>,
    ) -> Result<Option<String>, CoreError> {
        let old = match kind {
            ModKind::Skin => {
                let rec = self
                    .store
                    .library
                    .get_skin_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?;
                let old = rec.preview_image.clone();
                rec.preview_image = rel_path;
                rec.preview_dimensions = dimensions;
                old
            }
            ModKind::Sound => {
                let rec = self
                    .store
                    .library
                    .get_sound_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?;
                let old = rec.preview_image.clone();
                rec.preview_image = rel_path;
                rec.preview_dimensions = dimensions;
                old
            }
            ModKind::Sight => {
                let rec = self
                    .store
                    .library
                    .get_sight_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?;
                let old = rec.preview_image.clone();
                rec.preview_image = rel_path;
                rec.preview_dimensions = dimensions;
                old
            }
            ModKind::Hangar => {
                let rec = self
                    .store
                    .library
                    .get_hangar_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?;
                let old = rec.preview_image.clone();
                rec.preview_image = rel_path;
                rec.preview_dimensions = dimensions;
                old
            }
            ModKind::Mission => {
                let rec = self
                    .store
                    .library
                    .get_mission_mut(id)
                    .ok_or_else(|| CoreError::ModNotFound(id.to_string()))?;
                let old = rec.preview_image.clone();
                rec.preview_image = rel_path;
                rec.preview_dimensions = dimensions;
                old
            }
            ModKind::Localization => {
                return Err(wingman_mods::ModsError::InvalidImport(
                    "preview images are not supported for localization records".to_owned(),
                )
                .into());
            }
        };
        Ok(old)
    }

    fn apply_saved_preview(
        &mut self,
        kind: ModKind,
        id: &str,
        saved: &SavedPreview,
    ) -> Result<(), CoreError> {
        let old = self.set_mod_preview_fields(
            kind,
            id,
            Some(saved.rel_path.clone()),
            Some(saved.dimensions),
        )?;
        if let Some(old_rel) = old
            && old_rel != saved.rel_path
        {
            self.cached_preview_paths.remove(&old_rel);
            remove_preview(&self.library_data_paths().previews_dir(), &old_rel);
        }
        self.update_preview_cache_entry(Some(&saved.rel_path));
        self.store.save_library()?;
        self.rebuild_snapshot_domains(DomainMask::from_mod_kind(kind));
        Ok(())
    }

    fn staging_dir(&self) -> PathBuf {
        self.store.local.backup_dir.join(".staging")
    }

    fn insert_staged_import(&mut self, entry: StagedImportEntry) {
        if let Some(pos) = self.staged_imports.iter().position(|existing| {
            existing.canonical_key == entry.canonical_key
                || existing.sniff.source_path == entry.sniff.source_path
        }) {
            self.staged_imports.remove(pos);
        }
        while self.staged_imports.len() >= MAX_STAGED_IMPORTS {
            let _ = self.staged_imports.pop_front();
        }
        self.staged_imports.push_back(entry);
    }

    fn find_staged_import(&self, path: &Path) -> Option<&StagedImportEntry> {
        let key = canonical_staging_key(path);
        self.staged_imports
            .iter()
            .rev()
            .find(|e| e.canonical_key == key || e.sniff.source_path == path)
    }

    fn touch_staged_import(&mut self, path: &Path) -> bool {
        let key = canonical_staging_key(path);
        if let Some(pos) = self
            .staged_imports
            .iter()
            .position(|e| e.canonical_key == key || e.sniff.source_path == path)
        {
            if pos + 1 != self.staged_imports.len()
                && let Some(entry) = self.staged_imports.remove(pos)
            {
                self.staged_imports.push_back(entry);
            }
            true
        } else {
            false
        }
    }

    fn take_staged_import(&mut self, path: &Path) -> Option<StagedImportEntry> {
        let key = canonical_staging_key(path);
        let pos = self
            .staged_imports
            .iter()
            .position(|e| e.canonical_key == key || e.sniff.source_path == path)?;
        self.staged_imports.remove(pos)
    }

    fn rebuild_active_vehicle_names_cache(&mut self) {
        let lang = self.store.syncable.language;
        let map: BTreeMap<String, String> = self
            .cached_vehicle_names
            .iter()
            .filter_map(|(id, (zh, en))| {
                let label = match lang {
                    Language::ZhCn => zh.as_ref().or(en.as_ref()),
                    Language::EnUs => en.as_ref().or(zh.as_ref()),
                }?;
                Some((id.clone(), label.clone()))
            })
            .collect();
        self.cached_active_vehicle_names_lang = lang;
        self.cached_active_vehicle_names = Arc::new(map);
    }

    fn refresh_library_same_volume_cache(&mut self) {
        self.cached_library_same_volume =
            self.store.local.game_dir.as_deref().and_then(|game| {
                wingman_sys::is_same_volume(&self.store.local.backup_dir, game).ok()
            });
    }

    fn rebuild_preview_paths_cache(&mut self) {
        self.cached_preview_paths.clear();
        let lib_paths = self.library_data_paths();
        let rels: Vec<String> = self
            .store
            .library
            .skins
            .iter()
            .filter_map(|r| r.preview_image.clone())
            .chain(
                self.store
                    .library
                    .sounds
                    .iter()
                    .filter_map(|r| r.preview_image.clone()),
            )
            .chain(
                self.store
                    .library
                    .sights
                    .iter()
                    .filter_map(|r| r.preview_image.clone()),
            )
            .chain(
                self.store
                    .library
                    .hangars
                    .iter()
                    .filter_map(|r| r.preview_image.clone()),
            )
            .chain(
                self.store
                    .library
                    .missions
                    .iter()
                    .filter_map(|r| r.preview_image.clone()),
            )
            .collect();
        for rel in rels {
            let resolved = resolve_preview_paths_on_disk(&lib_paths, Some(&rel));
            self.cached_preview_paths.insert(rel, resolved);
        }
    }

    fn update_preview_cache_entry(&mut self, rel: Option<&str>) {
        let Some(rel) = rel else {
            return;
        };
        let lib_paths = self.library_data_paths();
        let resolved = resolve_preview_paths_on_disk(&lib_paths, Some(rel));
        self.cached_preview_paths.insert(rel.to_owned(), resolved);
    }

    fn update_preview_cache_for_imported(&mut self, imported: &[ImportedMod]) {
        for item in imported {
            let rel = match item {
                ImportedMod::Skin(r) => r.preview_image.as_deref(),
                ImportedMod::Sound(r) => r.preview_image.as_deref(),
                ImportedMod::Sight(r) => r.preview_image.as_deref(),
                ImportedMod::Localization(_) => None,
                ImportedMod::Hangar(r) => r.preview_image.as_deref(),
                ImportedMod::Mission(r) => r.preview_image.as_deref(),
            };
            self.update_preview_cache_entry(rel);
        }
    }

    fn refresh_skin_dds_summary_cache(&mut self) {
        let valid_legacy_ids: BTreeSet<&str> = self
            .store
            .library
            .skins
            .iter()
            .filter(|s| s.dds_summary.is_none())
            .map(|s| s.id.as_str())
            .collect();
        self.cached_skin_dds_summaries
            .retain(|id, _| valid_legacy_ids.contains(id.as_str()));

        for skin in &self.store.library.skins {
            // Persisted `dds_summary` avoids touching disk on startup or snapshot rebuilds.
            if skin.dds_summary.is_some() {
                continue;
            }
            let needs_compute = match self.cached_skin_dds_summaries.get(&skin.id) {
                Some((cached_bytes, _)) => *cached_bytes != skin.byte_size,
                None => true,
            };
            if needs_compute {
                let summary = compute_skin_dds_summary(&skin.stored_path);
                self.cached_skin_dds_summaries
                    .insert(skin.id.clone(), (skin.byte_size, summary));
            }
        }
    }

    fn ensure_active_loc_workspace_cached(&mut self) {
        let Some(active_id) = self.store.syncable.active_playset_id.clone() else {
            return;
        };
        if self.loc_workspace_cache.contains_key(&active_id) {
            return;
        }
        let path = self.library_data_paths().loc_workspace_file(&active_id);
        let bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let ws = Arc::new(
            LocWorkspace::load_or_default(&path, &active_id)
                .unwrap_or_else(|_| LocWorkspace::new(&active_id)),
        );
        self.loc_workspace_cache.insert(active_id.clone(), ws);
        self.loc_workspace_bytes.insert(active_id, bytes);
    }

    fn reconcile_if_game_configured_scoped(
        &mut self,
        surfaces: SurfaceMask,
        dirty_loc_csvs: Option<BTreeSet<String>>,
        extra_domains: DomainMask,
    ) -> Result<Option<ReconcileReport>, CoreError> {
        if self.store.local.game_dir.is_some() {
            Ok(Some(self.reconcile_active_playset_scoped_with_domains(
                surfaces,
                dirty_loc_csvs,
                extra_domains,
            )?))
        } else {
            self.rebuild_snapshot_domains(
                DomainMask::from_surface_mask(surfaces) | extra_domains | DomainMask::OVERVIEW,
            );
            Ok(None)
        }
    }

    fn rebuild_snapshot_domains(&mut self, domains: DomainMask) {
        if domains.contains(DomainMask::SKINS) {
            self.refresh_skin_dds_summary_cache();
        }
        if domains.contains(DomainMask::LOC) || domains.contains(DomainMask::OVERVIEW) {
            self.ensure_active_loc_workspace_cached();
        }
        if self.cached_active_vehicle_names_lang != self.store.syncable.language {
            self.rebuild_active_vehicle_names_cache();
        }

        self.revision = self.revision.saturating_add(1);
        let lib_paths = self.library_data_paths();
        let active_id = self.store.syncable.active_playset_id.as_deref();
        let active_ps = self.store.syncable.active_playset();

        let skins = if domains.contains(DomainMask::SKINS) {
            build_skins_slice(
                &self.store,
                active_ps,
                &self.cached_vehicle_names,
                &self.cached_preview_paths,
                &self.cached_skin_dds_summaries,
            )
        } else {
            Arc::clone(&self.snapshot.skins)
        };

        let sounds = if domains.contains(DomainMask::SOUNDS) {
            build_sounds_slice(
                &self.store,
                active_ps,
                self.cached_game_version.as_deref(),
                self.cached_game_fmod_version,
                &self.cached_preview_paths,
            )
        } else {
            Arc::clone(&self.snapshot.sounds)
        };

        let sights = if domains.contains(DomainMask::SIGHTS) {
            build_sights_slice(&self.store, active_ps, &self.cached_preview_paths)
        } else {
            Arc::clone(&self.snapshot.sights)
        };

        let localization = if domains.contains(DomainMask::LOC) {
            build_loc_slice(
                &self.store,
                &lib_paths,
                active_id,
                active_ps,
                self.cached_game_version.as_deref(),
                self.cached_has_lang_dir,
                self.cached_has_localization_blk,
                self.cached_loc_base_fingerprint.as_ref(),
                &self.loc_base_catalog,
                &self.loc_workspace_cache,
                &self.loc_workspace_bytes,
            )
        } else {
            Arc::clone(&self.snapshot.localization)
        };

        let hangars = if domains.contains(DomainMask::HANGARS) {
            build_hangars_slice(
                &self.store,
                active_ps,
                self.cached_config_blk.as_ref(),
                &self.cached_preview_paths,
            )
        } else {
            Arc::clone(&self.snapshot.hangars)
        };

        let missions = if domains.contains(DomainMask::MISSIONS) {
            build_missions_slice(&self.store, active_ps, &self.cached_preview_paths)
        } else {
            Arc::clone(&self.snapshot.missions)
        };

        let settings = if domains.contains(DomainMask::SETTINGS) {
            build_settings_slice(
                &self.store,
                &self.discovered_installations,
                self.cached_library_same_volume,
            )
        } else {
            Arc::clone(&self.snapshot.settings)
        };

        let overview = if domains.contains(DomainMask::OVERVIEW) {
            let active_sights = self.resolve_effective_user_sights_dir().or_else(|| {
                self.store
                    .local
                    .game_dir
                    .as_ref()
                    .map(|g| GamePaths::new(g.clone()).user_sights_dir())
            });
            build_overview_slice(
                &self.store,
                &self.discovered_user_sights,
                active_sights,
                self.cached_config_blk.clone(),
                self.cached_game_version.clone(),
                &self.cached_running_processes,
                Arc::clone(&self.cached_active_vehicle_names),
                &skins,
                &sounds,
                &sights,
                &localization,
                &hangars,
                &missions,
            )
        } else {
            Arc::clone(&self.snapshot.overview)
        };

        self.snapshot = AppSnapshot {
            revision: self.revision,
            overview,
            skins,
            sounds,
            sights,
            localization,
            hangars,
            missions,
            settings,
        };
    }
}

fn canonical_staging_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn cleanup_orphaned_staging_dir(backup_dir: &Path) {
    let staging_dir = backup_dir.join(".staging");
    if !staging_dir.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(&staging_dir) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

fn staged_loc_pack_cache_hit<'a>(
    entry: &'a StagedImportEntry,
    selected_variant_id: Option<&str>,
    include_unreferenced: bool,
) -> Option<&'a ExtractedLocPackForDiff> {
    let (cached_var, cached_unref, cached_pack) = entry.loc_pack_cache.as_ref()?;
    if *cached_unref != include_unreferenced {
        return None;
    }
    if cached_var.as_deref() == selected_variant_id
        || selected_variant_id.is_some_and(|id| id == cached_pack.selected_variant_id)
    {
        Some(cached_pack)
    } else {
        None
    }
}

fn lookup_cached_preview(
    preview_paths: &PreviewPathCache,
    preview_rel: Option<&str>,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let Some(rel) = preview_rel else {
        return (None, None);
    };
    preview_paths.get(rel).cloned().unwrap_or((None, None))
}

fn build_skins_slice(
    store: &ConfigStore,
    viewed_ps: Option<&Playset>,
    vehicle_names: &VehicleNameCache,
    preview_paths: &PreviewPathCache,
    skin_dds_summaries: &HashMap<String, (u64, Option<String>)>,
) -> Arc<SkinsSlice> {
    let enabled_skins_set: BTreeSet<&str> = viewed_ps
        .map(|p| p.enabled_skins.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let lang = store.syncable.language;

    let skin_items: Vec<SkinViewItem> = store
        .library
        .skins
        .iter()
        .map(|rec| {
            let mut seen = BTreeSet::new();
            let vehicle_display_names: Vec<String> = rec
                .vehicle_ids
                .iter()
                .filter_map(|vid| {
                    let display = resolve_vehicle_display_name(vehicle_names, vid, lang)
                        .unwrap_or_else(|| vid.clone());
                    if seen.insert(display.to_ascii_lowercase()) {
                        Some(display)
                    } else {
                        None
                    }
                })
                .collect();
            let (preview_path, thumb_path) =
                lookup_cached_preview(preview_paths, rec.preview_image.as_deref());
            let dds_summary = rec.dds_summary.clone().or_else(|| {
                skin_dds_summaries
                    .get(&rec.id)
                    .and_then(|(_, summary)| summary.clone())
            });
            SkinViewItem {
                enabled: enabled_skins_set.contains(rec.id.as_str()),
                has_missing_textures: !rec.missing_textures.is_empty(),
                vehicle_display_names,
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
                dds_summary,
                record: rec.clone(),
            }
        })
        .collect();
    let enabled_count = skin_items.iter().filter(|i| i.enabled).count();
    Arc::new(SkinsSlice {
        total_count: skin_items.len(),
        enabled_count,
        items: skin_items,
    })
}

fn build_sounds_slice(
    store: &ConfigStore,
    viewed_ps: Option<&Playset>,
    game_version: Option<&str>,
    game_fmod_version: Option<u32>,
    preview_paths: &PreviewPathCache,
) -> Arc<SoundsSlice> {
    let sound_graph = if let Some(ps) = viewed_ps {
        compute_sound_conflicts(&ps.enabled_sounds, &store.library, &ps.disabled_sound_banks)
    } else {
        Default::default()
    };

    let mut sound_items: Vec<SoundViewItem> = store
        .library
        .sounds
        .iter()
        .map(|rec| {
            let priority_index =
                viewed_ps.and_then(|ps| ps.enabled_sounds.iter().position(|id| id == &rec.id));
            let disabled_banks = viewed_ps
                .and_then(|ps| ps.disabled_sound_banks.get(&rec.id))
                .cloned()
                .unwrap_or_default();
            let conflicting_banks: Vec<String> = sound_graph
                .conflicts
                .iter()
                .filter(|c| {
                    c.winner_mod_id == rec.id || c.overridden_mod_ids.iter().any(|id| id == &rec.id)
                })
                .map(|c| c.bank_name.clone())
                .collect();
            let is_version_stale =
                is_sound_version_stale(rec.verified_game_version.as_deref(), game_version);
            let fmod_format_version = rec.fmod_format_version;
            let fmod_incompatible = matches!(
                (fmod_format_version, game_fmod_version),
                (Some(bv), Some(gv)) if !is_fmod_version_compatible(bv, gv)
            );
            let locales = if rec.locales.is_empty() {
                classify_bank_locales(&rec.bank_files)
            } else {
                rec.locales.clone()
            };
            let has_mb = rec.has_masterbank || has_masterbank(&rec.bank_files);
            let (preview_path, thumb_path) =
                lookup_cached_preview(preview_paths, rec.preview_image.as_deref());
            SoundViewItem {
                record: rec.clone(),
                enabled: priority_index.is_some(),
                priority_index,
                disabled_banks,
                conflicting_banks,
                is_version_stale,
                fmod_format_version,
                fmod_incompatible,
                locales,
                has_masterbank: has_mb,
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
            }
        })
        .collect();
    // Present enabled sounds first in priority order, then disabled sounds sorted by name.
    sound_items.sort_by(|a, b| match (a.priority_index, b.priority_index) {
        (Some(pa), Some(pb)) => pa.cmp(&pb),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.record.display_name.cmp(&b.record.display_name),
    });
    let enabled_count = sound_items.iter().filter(|i| i.enabled).count();
    let stale_count = sound_items
        .iter()
        .filter(|i| i.enabled && i.is_version_stale)
        .count();

    Arc::new(SoundsSlice {
        total_count: sound_items.len(),
        enabled_count,
        stale_count,
        game_fmod_version,
        pair_mismatches: sound_graph.pair_mismatches,
        items: sound_items,
        conflicts: sound_graph.conflicts,
        effective_banks: sound_graph.effective_banks,
    })
}

fn build_sights_slice(
    store: &ConfigStore,
    viewed_ps: Option<&Playset>,
    preview_paths: &PreviewPathCache,
) -> Arc<SightsSlice> {
    let enabled_sights_set: BTreeSet<&str> = viewed_ps
        .map(|p| p.enabled_sights.iter().map(String::as_str).collect())
        .unwrap_or_default();

    let sight_conflicts = viewed_ps
        .map(|ps| compute_sight_conflicts(&ps.enabled_sights, &store.library))
        .unwrap_or_default();

    let sight_items: Vec<SightViewItem> = store
        .library
        .sights
        .iter()
        .map(|rec| {
            let (preview_path, thumb_path) =
                lookup_cached_preview(preview_paths, rec.preview_image.as_deref());
            SightViewItem {
                enabled: enabled_sights_set.contains(rec.id.as_str()),
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
                record: rec.clone(),
            }
        })
        .collect();
    let enabled_count = sight_items.iter().filter(|i| i.enabled).count();

    Arc::new(SightsSlice {
        total_count: sight_items.len(),
        enabled_count,
        items: sight_items,
        sight_conflicts,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_loc_slice(
    store: &ConfigStore,
    lib_paths: &DataPaths,
    viewed_playset_id: Option<&str>,
    viewed_ps: Option<&Playset>,
    game_version: Option<&str>,
    has_lang_dir: bool,
    has_localization_blk: bool,
    cached_base_fingerprint: Option<&LocBaseFingerprint>,
    loc_base_catalog: &LocBaseCatalog,
    loc_workspace_cache: &HashMap<String, Arc<LocWorkspace>>,
    loc_workspace_bytes: &HashMap<String, u64>,
) -> Arc<LocSlice> {
    let loc_items: Vec<LocViewItem> = store
        .library
        .locs
        .iter()
        .map(|rec| {
            let priority_index =
                viewed_ps.and_then(|ps| ps.enabled_locs.iter().position(|id| id == &rec.id));
            LocViewItem {
                record: rec.clone(),
                enabled: priority_index.is_some(),
                priority_index,
            }
        })
        .collect();
    let enabled_count = loc_items.iter().filter(|i| i.enabled).count();

    let (viewed_ws, viewed_ws_bytes) = if let Some(id) = viewed_playset_id {
        if let Some(cached) = loc_workspace_cache.get(id) {
            let bytes = loc_workspace_bytes.get(id).copied().unwrap_or(0);
            (Arc::clone(cached), bytes)
        } else {
            let path = lib_paths.loc_workspace_file(id);
            let bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let ws = Arc::new(
                LocWorkspace::load_or_default(&path, id).unwrap_or_else(|_| LocWorkspace::new(id)),
            );
            (ws, bytes)
        }
    } else {
        (Arc::new(LocWorkspace::new("vanilla")), 0)
    };

    let viewed_file_counts = viewed_ws.file_override_counts();
    let mut csv_file_map: BTreeMap<String, LocFileSummary> = loc_base_catalog
        .file_summaries()
        .into_iter()
        .map(|(file_name, base_entry_count)| {
            let modified_count = viewed_file_counts.get(&file_name).copied().unwrap_or(0);
            (
                file_name.clone(),
                LocFileSummary {
                    file_name,
                    base_entry_count,
                    modified_count,
                },
            )
        })
        .collect();
    for (file_name, modified_count) in &viewed_file_counts {
        csv_file_map
            .entry(file_name.clone())
            .or_insert_with(|| LocFileSummary {
                file_name: file_name.clone(),
                base_entry_count: 0,
                modified_count: *modified_count,
            });
    }
    let mut csv_files: Vec<LocFileSummary> = csv_file_map.into_values().collect();
    // Modified files pinned to the top, then alphabetical.
    csv_files.sort_by(|a, b| {
        (b.modified_count > 0)
            .cmp(&(a.modified_count > 0))
            .then_with(|| b.modified_count.cmp(&a.modified_count))
            .then_with(|| a.file_name.cmp(&b.file_name))
    });

    let base_stale = if has_lang_dir {
        store
            .local
            .game_dir
            .as_ref()
            .map(|g| {
                let lang_dir = GamePaths::new(g.clone()).lang_dir();
                is_base_stale(game_version, cached_base_fingerprint, &lang_dir)
            })
            .unwrap_or(false)
    } else {
        false
    };

    Arc::new(LocSlice {
        total_count: loc_items.len(),
        enabled_count,
        items: loc_items,
        has_lang_dir,
        has_localization_blk,
        mounted_blk_entries: store.ledger.managed_blk_entries.clone(),
        csv_files,
        languages: loc_base_catalog.languages.clone(),
        sources: viewed_ws.source_summaries(),
        modified_entry_count: viewed_ws.cell_count(),
        modified_file_count: viewed_ws.modified_file_count(),
        favorite_entry_count: viewed_ws.favorite_count(),
        workspace_byte_size: viewed_ws_bytes,
        base_stale,
    })
}

fn build_hangars_slice(
    store: &ConfigStore,
    viewed_ps: Option<&Playset>,
    config_blk: Option<&ConfigBlkStatus>,
    preview_paths: &PreviewPathCache,
) -> Arc<HangarsSlice> {
    let enabled_hangar_id: Option<&str> = viewed_ps.and_then(|p| p.enabled_hangar.as_deref());
    let hangar_items: Vec<HangarItem> = store
        .library
        .hangars
        .iter()
        .map(|rec| {
            let (preview_path, thumb_path) =
                lookup_cached_preview(preview_paths, rec.preview_image.as_deref());
            HangarItem {
                enabled: enabled_hangar_id == Some(rec.id.as_str()),
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
                record: rec.clone(),
            }
        })
        .collect();
    let enabled_count = hangar_items.iter().filter(|i| i.enabled).count();
    let active_hangar_blk = config_blk.and_then(|c| c.hangar_blk.clone());

    Arc::new(HangarsSlice {
        total_count: hangar_items.len(),
        enabled_count,
        active_hangar_id: enabled_hangar_id.map(str::to_owned),
        active_hangar_blk,
        items: hangar_items,
    })
}

fn build_missions_slice(
    store: &ConfigStore,
    viewed_ps: Option<&Playset>,
    preview_paths: &PreviewPathCache,
) -> Arc<MissionsSlice> {
    let enabled_missions_set: BTreeSet<&str> = viewed_ps
        .map(|p| p.enabled_missions.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let mission_items: Vec<MissionItem> = store
        .library
        .missions
        .iter()
        .map(|rec| {
            let (preview_path, thumb_path) =
                lookup_cached_preview(preview_paths, rec.preview_image.as_deref());
            MissionItem {
                enabled: enabled_missions_set.contains(rec.id.as_str()),
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
                record: rec.clone(),
            }
        })
        .collect();
    let enabled_count = mission_items.iter().filter(|i| i.enabled).count();

    Arc::new(MissionsSlice {
        total_count: mission_items.len(),
        enabled_count,
        items: mission_items,
    })
}

fn build_settings_slice(
    store: &ConfigStore,
    discovered_installations: &[DetectedInstallation],
    library_same_volume: Option<bool>,
) -> Arc<SettingsSlice> {
    Arc::new(SettingsSlice {
        settings: store.app_settings(),
        data_root: store.paths().root().to_path_buf(),
        library_dir: library_dir_for(&store.local.backup_dir),
        backups_dir: backups_dir_for(&store.local.backup_dir),
        discovered_installations: discovered_installations.to_vec(),
        notices: store.notices().to_vec(),
        library_same_volume,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_overview_slice(
    store: &ConfigStore,
    discovered_user_sights: &[UserSightsLocation],
    active_user_sights_dir: Option<PathBuf>,
    config_blk: Option<ConfigBlkStatus>,
    game_version: Option<String>,
    running_processes: &[String],
    active_vehicle_names: Arc<BTreeMap<String, String>>,
    active_skins: &SkinsSlice,
    active_sounds: &SoundsSlice,
    active_sights: &SightsSlice,
    active_loc: &LocSlice,
    active_hangars: &HangarsSlice,
    active_missions: &MissionsSlice,
) -> Arc<OverviewSlice> {
    let active_ps = store.syncable.active_playset();
    let is_vanilla = active_ps.is_none();
    let hangar_blk = config_blk.as_ref().and_then(|c| c.hangar_blk.clone());

    let playsets: Vec<PlaysetSummary> = store
        .syncable
        .playsets
        .iter()
        .map(|ps| PlaysetSummary {
            id: ps.id.clone(),
            name: ps.name.clone(),
            is_active: store.syncable.active_playset_id.as_deref() == Some(ps.id.as_str()),
            total_enabled_mods: ps.total_enabled_mods(),
            enabled_skins_count: ps.enabled_skins.len(),
            enabled_sounds_count: ps.enabled_sounds.len(),
            enabled_sights_count: ps.enabled_sights.len(),
            enabled_locs_count: ps.enabled_locs.len(),
            enabled_hangars_count: usize::from(ps.enabled_hangar.is_some()),
            enabled_missions_count: ps.enabled_missions.len(),
        })
        .collect();

    Arc::new(OverviewSlice {
        game_dir: store.local.game_dir.clone(),
        game_version,
        game_running: !running_processes.is_empty(),
        running_processes: running_processes.to_vec(),
        config_blk,
        hangar_blk,
        active_playset_id: store.syncable.active_playset_id.clone(),
        active_playset_name: active_ps.map(|p| p.name.clone()),
        is_vanilla,
        playsets,
        total_skins: active_skins.total_count,
        enabled_skins: active_skins.enabled_count,
        total_sounds: active_sounds.total_count,
        enabled_sounds: active_sounds.enabled_count,
        total_sights: active_sights.total_count,
        enabled_sights: active_sights.enabled_count,
        total_locs: active_loc.total_count,
        enabled_locs: active_loc.enabled_count,
        loc_modified_entries: active_loc.modified_entry_count,
        loc_modified_files: active_loc.modified_file_count,
        hangars_total: active_hangars.total_count,
        hangars_enabled: active_hangars.enabled_count,
        missions_total: active_missions.total_count,
        missions_enabled: active_missions.enabled_count,
        sound_conflict_count: active_sounds.conflicts.len(),
        library_total_bytes: store.library.total_byte_size(),
        deployed_entry_count: store.ledger.entries.len(),
        discovered_user_sights: discovered_user_sights.to_vec(),
        active_user_sights_dir,
        vehicle_names: active_vehicle_names,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_snapshot_full(
    revision: u64,
    store: &ConfigStore,
    discovered_installations: &[DetectedInstallation],
    discovered_user_sights: &[UserSightsLocation],
    active_user_sights_dir: Option<PathBuf>,
    config_blk: Option<ConfigBlkStatus>,
    game_version: Option<String>,
    game_fmod_version: Option<u32>,
    running_processes: &[String],
    vehicle_names: &VehicleNameCache,
    active_vehicle_names: &Arc<BTreeMap<String, String>>,
    library_same_volume: Option<bool>,
    has_lang_dir: bool,
    has_localization_blk: bool,
    cached_loc_base_fingerprint: Option<&LocBaseFingerprint>,
    preview_paths: &PreviewPathCache,
    skin_dds_summaries: &HashMap<String, (u64, Option<String>)>,
    loc_base_catalog: &LocBaseCatalog,
    loc_workspace_cache: &HashMap<String, Arc<LocWorkspace>>,
    loc_workspace_bytes: &HashMap<String, u64>,
    viewed_playset_id: Option<&str>,
) -> AppSnapshot {
    let lib_paths = DataPaths::from_root(store.local.backup_dir.clone());
    let viewed_ps = viewed_playset_id.and_then(|id| store.syncable.get_playset(id));

    let skins = build_skins_slice(
        store,
        viewed_ps,
        vehicle_names,
        preview_paths,
        skin_dds_summaries,
    );
    let sounds = build_sounds_slice(
        store,
        viewed_ps,
        game_version.as_deref(),
        game_fmod_version,
        preview_paths,
    );
    let sights = build_sights_slice(store, viewed_ps, preview_paths);
    let localization = build_loc_slice(
        store,
        &lib_paths,
        viewed_playset_id,
        viewed_ps,
        game_version.as_deref(),
        has_lang_dir,
        has_localization_blk,
        cached_loc_base_fingerprint,
        loc_base_catalog,
        loc_workspace_cache,
        loc_workspace_bytes,
    );
    let hangars = build_hangars_slice(store, viewed_ps, config_blk.as_ref(), preview_paths);
    let missions = build_missions_slice(store, viewed_ps, preview_paths);
    let settings = build_settings_slice(store, discovered_installations, library_same_volume);
    let overview = build_overview_slice(
        store,
        discovered_user_sights,
        active_user_sights_dir,
        config_blk,
        game_version,
        running_processes,
        Arc::clone(active_vehicle_names),
        &skins,
        &sounds,
        &sights,
        &localization,
        &hangars,
        &missions,
    );

    AppSnapshot {
        revision,
        overview,
        skins,
        sounds,
        sights,
        localization,
        hangars,
        missions,
        settings,
    }
}

fn resolve_preview_paths_on_disk(
    lib_paths: &DataPaths,
    preview_rel: Option<&str>,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let Some(rel) = preview_rel else {
        return (None, None);
    };
    let Ok(main_path) = lib_paths.preview_file(rel) else {
        return (None, None);
    };
    if !main_path.is_file() {
        return (None, None);
    }
    let thumb_rel = thumb_rel_path(rel);
    let thumb_path = lib_paths
        .preview_file(&thumb_rel)
        .ok()
        .filter(|p| p.is_file())
        .or_else(|| Some(main_path.clone()));
    (Some(main_path), thumb_path)
}

fn resolve_vehicle_display_name(
    cache: &VehicleNameCache,
    vehicle_id: &str,
    lang: Language,
) -> Option<String> {
    let lower = vehicle_id.to_ascii_lowercase();
    let entry = cache
        .get(&lower)
        .or_else(|| cache.get(&lower.replace('-', "_")))
        .or_else(|| cache.get(&lower.replace('_', "-")))?;
    match lang {
        Language::ZhCn => entry.0.clone().or_else(|| entry.1.clone()),
        Language::EnUs => entry.1.clone().or_else(|| entry.0.clone()),
    }
}

fn compute_clamped_index(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let next = (current as isize).saturating_add(delta);
    next.clamp(0, (len - 1) as isize) as usize
}

const fn map_install_source(src: InstallSource) -> GameDirSource {
    match src {
        InstallSource::Steam => GameDirSource::Steam,
        InstallSource::Gaijin | InstallSource::Epic => GameDirSource::GaijinLauncher,
        InstallSource::Manual => GameDirSource::Manual,
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), CoreError> {
    fs::create_dir_all(dst).map_err(|e| CoreError::io(dst, e))?;
    for entry in fs::read_dir(src).map_err(|e| CoreError::io(src, e))? {
        let entry = entry.map_err(|e| CoreError::io(src, e))?;
        let child_src = entry.path();
        let child_dst = dst.join(entry.file_name());
        let ft = entry
            .file_type()
            .map_err(|e| CoreError::io(&child_src, e))?;
        if ft.is_dir() {
            copy_dir_recursive(&child_src, &child_dst)?;
        } else if ft.is_file() {
            fs::copy(&child_src, &child_dst).map_err(|e| CoreError::io(&child_dst, e))?;
        }
    }
    Ok(())
}

fn remap_library_paths(
    library: &mut wingman_config::ModLibrary,
    old_lib_root: &Path,
    new_lib_root: &Path,
) {
    let remap = |p: &mut PathBuf| {
        if let Ok(rel) = p.strip_prefix(old_lib_root) {
            *p = new_lib_root.join(rel);
        }
    };
    for s in &mut library.skins {
        remap(&mut s.stored_path);
    }
    for s in &mut library.sounds {
        remap(&mut s.stored_path);
    }
    for s in &mut library.sights {
        remap(&mut s.stored_path);
    }
    for l in &mut library.locs {
        remap(&mut l.stored_path);
    }
    for h in &mut library.hangars {
        remap(&mut h.stored_path);
    }
    for m in &mut library.missions {
        remap(&mut m.stored_path);
    }
}

fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn map_game_dir_source(source: GameDirSource) -> InstallSource {
    match source {
        GameDirSource::Steam => InstallSource::Steam,
        GameDirSource::GaijinLauncher => InstallSource::Gaijin,
        GameDirSource::Manual => InstallSource::Manual,
    }
}

fn resolve_mod_blk_path(mod_root: &Path, blk_rel: &str) -> Result<PathBuf, CoreError> {
    let normalized = blk_rel.trim().replace('\\', "/");
    let clean_rel = validate_relative_path(Path::new(&normalized))?;
    let is_blk = clean_rel
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("blk"));
    if !is_blk {
        return Err(wingman_mods::ModsError::InvalidImport(format!(
            "target file must have .blk extension: {blk_rel}"
        ))
        .into());
    }
    let candidate = mod_root.join(&clean_rel);
    if !candidate.is_file() {
        return Err(wingman_mods::ModsError::NotFound(candidate.display().to_string()).into());
    }
    let canonical_root = fs::canonicalize(mod_root).map_err(|e| CoreError::io(mod_root, e))?;
    let canonical_target =
        fs::canonicalize(&candidate).map_err(|e| CoreError::io(&candidate, e))?;
    if !canonical_target.starts_with(&canonical_root) {
        let err: wingman_mods::ModsError =
            wingman_mods::SecurityViolation::SymlinkEscape(blk_rel.to_owned()).into();
        return Err(err.into());
    }
    Ok(candidate)
}

fn directory_total_bytes(dir: &Path) -> Result<u64, CoreError> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut total = 0u64;
    for entry in fs::read_dir(dir).map_err(|e| CoreError::io(dir, e))? {
        let entry = entry.map_err(|e| CoreError::io(dir, e))?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| CoreError::io(&path, e))?;
        if meta.is_dir() {
            total = total.saturating_add(directory_total_bytes(&path)?);
        } else if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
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
