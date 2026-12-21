use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use wingman_blk::SightGeometry;
use wingman_config::{
    ConfigStore, DataPaths, DeployStrategy, DetectedGameDirRecord, GameDirSource, Language,
    LocParadigm, MissionRecord, Playset, SightRecord, SightScope, SkinRecord, SoundDomainTag,
    SoundModRecord, StoreNotice, ThemeMode, UiDensity, WindowGeometry, backups_dir_for,
    library_dir_for, normalize_mod_tags, normalize_source_url,
};
use wingman_game::{
    ConfigBlkManager, ConfigBlkStatus, ConfigPatchRequest, DetectedInstallation, GamePaths,
    InstallSource, UserSightsLocation, discover_installations, discover_user_sights_dirs,
    read_game_version, validate_game_root,
};
use wingman_loc::CsvTable;
use wingman_loc::{
    LocBaseCatalog, LocDiffApplyItem, LocDiffPlan, LocOverlay, LocQueryParams, LocRowView,
    LocSourceKind, LocSourceRecord, LocWorkspace, MANUAL_SOURCE_ID, apply_diff_items_to_workspace,
    compile_overlays_onto_table, compute_pack_diff, query_workspace_rows,
};
use wingman_mods::{
    HangarDetails, ImportOptions, ImportReport, ImportVariant, MissionDetails, ModKind,
    ReconcileOptions, ReconcileReport, SavedPreview, SightDetails, SightPatchReport, SkinDetails,
    SkinFixReport, SniffOutcome, SniffResult, SniffWarning, classify_bank_domain,
    compute_sound_conflicts, detect_existing_matches, extract_loc_pack_for_diff,
    fix_skin_extension_mismatches, generate_skin_dds_preview as mods_generate_skin_dds_preview,
    import_from_path, inspect_hangar_record, inspect_mission_record, inspect_sight_record,
    inspect_skin_record, is_sound_version_stale, load_sight_geometry as mods_load_sight_geometry,
    normalize_sight_scope, patch_sight_dir_match_exp_class, reconcile_playset, remove_preview,
    save_preview_from_bytes, save_preview_from_path, scan_and_adopt_sound_mods,
    scan_and_adopt_user_missions, scan_and_adopt_user_sights, scan_and_adopt_user_skins,
    sniff_path, thumb_rel_path, unique_skin_deploy_folder_name,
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

/// Cached `(zh_cn_name, en_us_name)` map loaded read-only from `<WT_ROOT>/lang/units.csv`.
type VehicleNameCache = BTreeMap<String, (Option<String>, Option<String>)>;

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
    cached_running_processes: Vec<String>,
    cached_vehicle_names: VehicleNameCache,
    cached_skin_dds_summaries: HashMap<String, (u64, Option<String>)>,
    loc_base_catalog: Arc<LocBaseCatalog>,
    loc_workspace_cache: HashMap<String, Arc<LocWorkspace>>,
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

        let empty_names = VehicleNameCache::new();
        let empty_dds_cache: HashMap<String, (u64, Option<String>)> = HashMap::new();
        let empty_catalog = Arc::new(LocBaseCatalog::default());
        let empty_ws_cache = HashMap::new();
        let placeholder_snapshot = build_snapshot(
            1,
            &store,
            &[],
            &[],
            None,
            None,
            None,
            &[],
            &empty_names,
            &empty_dds_cache,
            &empty_catalog,
            &empty_ws_cache,
            None,
        );

        let mut core = Self {
            store,
            process_checker,
            discovered_installations: Vec::new(),
            discovered_user_sights: Vec::new(),
            override_user_sights_dir: None,
            cached_config_blk: None,
            cached_game_version: None,
            cached_running_processes: Vec::new(),
            cached_vehicle_names: empty_names,
            cached_skin_dds_summaries: empty_dds_cache,
            loc_base_catalog: empty_catalog,
            loc_workspace_cache: HashMap::new(),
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
        let active_sights = self.resolve_effective_user_sights_dir().or_else(|| {
            self.store
                .local
                .game_dir
                .as_ref()
                .map(|g| GamePaths::new(g.clone()).user_sights_dir())
        });
        build_snapshot(
            self.revision,
            &self.store,
            &self.discovered_installations,
            &self.discovered_user_sights,
            active_sights,
            self.cached_config_blk.clone(),
            self.cached_game_version.clone(),
            &self.cached_running_processes,
            &self.cached_vehicle_names,
            &self.cached_skin_dds_summaries,
            &self.loc_base_catalog,
            &self.loc_workspace_cache,
            viewed_playset_id,
        )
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
        self.rebuild_snapshot();
        notices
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
            self.cached_game_version = read_game_version(game_dir);
            let mgr = ConfigBlkManager::with_process_checker(
                game_dir,
                BorrowedProcessChecker(&self.process_checker),
            );
            self.cached_config_blk = mgr.inspect().ok();
            self.discovered_user_sights = discover_user_sights_dirs(Some(game_dir));
            self.cached_vehicle_names = load_vehicle_names_from_lang(game_dir);
            let lang_dir = GamePaths::new(game_dir.clone()).lang_dir();
            self.loc_base_catalog =
                Arc::new(LocBaseCatalog::load_from_lang_dir(&lang_dir).unwrap_or_default());
        } else {
            self.cached_game_version = None;
            self.cached_config_blk = None;
            self.discovered_user_sights = discover_user_sights_dirs(None);
            self.cached_vehicle_names.clear();
            self.loc_base_catalog = Arc::new(LocBaseCatalog::default());
        }

        self.rebuild_snapshot();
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

        // If a non-vanilla playset is active and game dir is set, re-reconcile so junctions point
        // to the updated library location.
        if migrate_existing
            && self.store.local.game_dir.is_some()
            && !self.store.syncable.is_vanilla()
        {
            let _ = self.reconcile_active_playset();
        } else {
            self.rebuild_snapshot();
        }
        Ok(())
    }

    /// Updates the file deployment strategy (`AutoHardlink` vs `AlwaysCopy`).
    pub fn set_deploy_strategy(&mut self, strategy: DeployStrategy) -> Result<(), CoreError> {
        self.store.syncable.deploy_strategy = strategy;
        self.store.save_settings()?;
        self.rebuild_snapshot();
        Ok(())
    }

    /// Updates the UI language preference (`ZhCn` / `EnUs`).
    pub fn set_language(&mut self, language: Language) -> Result<(), CoreError> {
        self.store.syncable.language = language;
        self.store.save_settings()?;
        self.rebuild_snapshot();
        Ok(())
    }

    /// Updates the color scheme / theme mode preference (`System` / `Light` / `Dark`), persisting
    /// atomically to `settings.toml` and bumping the snapshot revision.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) -> Result<(), CoreError> {
        self.store.syncable.theme_mode = mode;
        self.store.save_settings()?;
        self.rebuild_snapshot();
        Ok(())
    }

    /// Updates the theme accent seed color (ARGB `0xAARRGGBB`, default Steel Blue `0xFF2B_5E82`),
    /// persisting atomically to `settings.toml` and bumping the snapshot revision.
    pub fn set_theme_seed(&mut self, seed: u32) -> Result<(), CoreError> {
        self.store.syncable.theme_seed = seed;
        self.store.save_settings()?;
        self.rebuild_snapshot();
        Ok(())
    }

    /// Updates the UI density preference (`Compact` / `Standard` / `Comfortable`).
    pub fn set_ui_density(&mut self, density: UiDensity) -> Result<(), CoreError> {
        self.store.local.ui_density = density;
        self.store.save_local()?;
        self.rebuild_snapshot();
        Ok(())
    }

    /// Persists main window geometry.
    pub fn set_window_geometry(
        &mut self,
        geometry: Option<WindowGeometry>,
    ) -> Result<(), CoreError> {
        self.store.local.window_geometry = geometry;
        self.store.save_local()?;
        self.rebuild_snapshot();
        Ok(())
    }

    /// Sets an explicit `UserSights` deployment directory override (e.g. selecting a specific
    /// account UID under `Saves/<UID>/production/UserSights`, or `None` for automatic resolution).
    pub fn set_user_sights_dir(&mut self, dir: Option<PathBuf>) {
        self.override_user_sights_dir = dir;
        self.rebuild_snapshot();
    }

    /// Inspects any dropped or selected archive (`.zip`, `.rar`, `.7z`), raw folder, or single
    /// file (`.blk`, `.csv`, `.bank`) without mutating the library or game directory, populating
    /// duplicate/update matches against the current managed library.
    pub fn sniff_path(&self, path: &Path) -> Result<SniffResult, CoreError> {
        let mut res = sniff_path(path)?;
        res.existing_matches = detect_existing_matches(&res, &self.store.library);
        Ok(res)
    }

    /// Commits a sniffed [`SniffResult`] into the managed library, optionally replacing an
    /// existing mod in-place or enabling imported mod(s) in the active playset and reconciling
    /// `<WT_ROOT>`.
    pub fn commit_import(
        &mut self,
        plan: &SniffResult,
        selected_variants: Vec<String>,
        options: CommitImportOptions,
    ) -> Result<CommitImportReport, CoreError> {
        let replace_id = options
            .replace_existing_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let replaced_was_active = if let Some(ref target_id) = replace_id {
            let kind_opt = match &plan.outcome {
                SniffOutcome::Ready { kind, .. } => Some(*kind),
                _ => None,
            };
            let is_active_mod = kind_opt.is_some_and(|k| {
                self.store
                    .syncable
                    .active_playset()
                    .is_some_and(|ps| ps.is_mod_enabled(k, target_id))
            });
            if is_active_mod {
                self.ensure_game_not_running()?;
            }
            is_active_mod
        } else {
            false
        };

        let lib_paths = self.library_data_paths();
        let loc_base_lang_dir = self
            .store
            .local
            .game_dir
            .as_ref()
            .map(|g| GamePaths::new(g.clone()).lang_dir())
            .filter(|p| p.is_dir());

        let import_opts = ImportOptions {
            selected_variant_ids: selected_variants,
            display_name_override: options.display_name_override,
            sight_scope_override: options.sight_scope_override,
            auto_add_match_exp_class: options.auto_add_match_exp_class,
            loc_base_lang_dir,
            loc_languages: options.loc_languages,
            include_unreferenced_loc_csvs: options.include_unreferenced_loc_csvs,
            current_game_version: self.cached_game_version.clone(),
            replace_existing_id: replace_id.clone(),
        };

        let import_report = import_from_path(
            &plan.source_path,
            &lib_paths,
            &mut self.store.library,
            &import_opts,
        )?;
        for item in &import_report.imported {
            self.cached_skin_dds_summaries.remove(item.id());
        }
        self.store.save_library()?;

        let mut enabled_in_playset_id = None;
        let mut reconcile_report = None;

        if let Some(ref target_id) = replace_id
            && replaced_was_active
        {
            for entry in &mut self.store.ledger.entries {
                if entry.mod_id == *target_id {
                    entry.source_mtime_secs = None;
                }
            }
        }

        if options.enable_in_active_playset
            && let Some(target_id) = options
                .target_playset_id
                .or_else(|| self.store.syncable.active_playset_id.clone())
        {
            let is_active =
                self.store.syncable.active_playset_id.as_deref() == Some(target_id.as_str());
            let game_running = self.process_checker.is_war_thunder_running();

            if !is_active {
                // Inactive playset: mutate only settings.toml without touching <WT_ROOT>.
                if let Some(ps) = self.store.syncable.get_playset_mut(&target_id) {
                    for item in &import_report.imported {
                        ps.toggle_mod(item.kind(), item.id(), true);
                    }
                    enabled_in_playset_id = Some(target_id);
                    self.store.save_settings()?;
                }
            } else if !game_running {
                if let Some(ps) = self.store.syncable.get_playset_mut(&target_id) {
                    for item in &import_report.imported {
                        ps.toggle_mod(item.kind(), item.id(), true);
                    }
                    enabled_in_playset_id = Some(target_id);
                }
                self.store.save_settings()?;
                if self.store.local.game_dir.is_some() {
                    reconcile_report = Some(self.reconcile_active_playset()?);
                }
            }
            // When targeting the active playset while War Thunder is running, keep the imported
            // mod safely in the library without mutating the locked active playset or <WT_ROOT>.
        } else if replaced_was_active && self.store.local.game_dir.is_some() {
            reconcile_report = Some(self.reconcile_active_playset()?);
        }

        self.rebuild_snapshot();
        Ok(CommitImportReport {
            import_report,
            enabled_in_playset_id,
            reconcile_report,
        })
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
        self.store.save_library()?;
        self.rebuild_snapshot();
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
        self.store.save_library()?;
        self.rebuild_snapshot();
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
        self.store.save_library()?;
        self.rebuild_snapshot();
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
        self.store.save_library()?;
        self.rebuild_snapshot();
        Ok(adopted)
    }

    /// Renames any managed mod across all 6 categories.
    ///
    /// For [`ModKind::Skin`], also updates the human-readable `deploy_folder_name` used under
    /// `<WT_ROOT>/UserSkins/` (so War Thunder's in-game camouflage dropdown reflects the new name)
    /// and reconciles `<WT_ROOT>` if the skin is currently enabled in the active playset (refusing
    /// while War Thunder is running).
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

        let mut needs_reconcile = false;
        match kind {
            ModKind::Skin => {
                let enabled_in_active = self
                    .store
                    .syncable
                    .active_playset()
                    .is_some_and(|ps| ps.is_mod_enabled(ModKind::Skin, mod_id));
                if enabled_in_active {
                    self.ensure_game_not_running()?;
                }
                let other_folders: BTreeSet<String> = self
                    .store
                    .library
                    .skins
                    .iter()
                    .filter(|s| s.id != mod_id)
                    .map(|s| s.effective_deploy_folder().to_ascii_lowercase())
                    .collect();
                let next_folder = unique_skin_deploy_folder_name(trimmed, &other_folders, mod_id);
                if let Some(skin) = self.store.library.get_skin_mut(mod_id) {
                    let folder_changed = skin.effective_deploy_folder() != next_folder;
                    skin.display_name = trimmed.to_owned();
                    skin.deploy_folder_name = Some(next_folder);
                    needs_reconcile = enabled_in_active && folder_changed;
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
        if needs_reconcile {
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
            Ok(None)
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
    /// refreshes `missing_textures` / `byte_size`, and reconciles if active.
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
        }
        self.store.save_library()?;

        let reconcile = if enabled_in_active && report.fixed_entries > 0 {
            // Invalidate cached mtime on ledger entries for this skin so `AlwaysCopy` deployments
            // re-copy modified `.blk` manifests even when `.tga` -> `.dds` keeps byte size equal.
            for entry in &mut self.store.ledger.entries {
                if entry.mod_id == skin_id {
                    entry.source_mtime_secs = None;
                }
            }
            self.reconcile_if_game_configured()?
        } else {
            self.rebuild_snapshot();
            None
        };
        Ok((report, reconcile))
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
        self.rebuild_snapshot();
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

    /// Creates a new named playset.
    pub fn create_playset(&mut self, name: impl AsRef<str>) -> Result<Playset, CoreError> {
        let created = self.store.syncable.create_playset(name)?.clone();
        self.store.save_settings()?;
        self.rebuild_snapshot();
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
        self.rebuild_snapshot();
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
        if src_ws_path.is_file()
            && let Ok(mut ws) = LocWorkspace::load_or_default(&src_ws_path, source_id)
        {
            ws.playset_id = cloned.id.clone();
            let _ = ws.save_json(&lib_paths.loc_workspace_file(&cloned.id));
            self.loc_workspace_cache
                .insert(cloned.id.clone(), Arc::new(ws));
        }
        self.store.save_settings()?;
        self.rebuild_snapshot();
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
        self.store.save_settings()?;

        let report = if was_active && self.store.local.game_dir.is_some() {
            Some(self.reconcile_active_playset()?)
        } else {
            self.rebuild_snapshot();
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
            match self.reconcile_active_playset() {
                Ok(report) => {
                    self.store.save_settings()?;
                    Ok(Some(report))
                }
                Err(err) => {
                    // Roll back active_playset_id if reconciliation failed.
                    let _ = self.store.syncable.set_active_playset(prev.as_deref());
                    self.rebuild_snapshot();
                    Err(err)
                }
            }
        } else {
            self.ensure_game_not_running()?;
            self.store
                .syncable
                .set_active_playset(playset_id.as_deref())?;
            self.store.save_settings()?;
            self.rebuild_snapshot();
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
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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

        let ps = self
            .store
            .syncable
            .get_playset_mut(playset_id)
            .ok_or_else(|| wingman_config::ConfigError::PlaysetNotFound(playset_id.to_string()))?;
        ps.set_sound_bank_disabled(sound_mod_id, bank_name, disabled);

        self.store.save_settings()?;
        if is_active {
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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
        self.store.prune_playsets_against_library();
        self.store.save_settings()?;
        self.store.save_library()?;

        // Reconcile BEFORE deleting the library folder when this mod was active so junctions are
        // cleanly removed first; skip <WT_ROOT> writes when the mod wasn't deployed in the active
        // playset (allowing safe deletion while War Thunder is running).
        let report = if enabled_in_active {
            self.reconcile_if_game_configured()?
        } else {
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

        self.rebuild_snapshot();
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
            remove_preview(&self.library_data_paths().previews_dir(), &rel);
        }
        self.store.save_library()?;
        self.rebuild_snapshot();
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
        self.rebuild_snapshot();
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
        self.rebuild_snapshot();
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
        self.rebuild_snapshot();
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
            let _ = self.reconcile_if_game_configured()?;
        } else {
            self.rebuild_snapshot();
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
            let _ = self.reconcile_if_game_configured()?;
        } else {
            self.rebuild_snapshot();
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

        if any_active {
            let _ = self.reconcile_if_game_configured()?;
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

        self.rebuild_snapshot();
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
            self.rebuild_snapshot();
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
        let game_dir = self
            .store
            .local
            .game_dir
            .clone()
            .ok_or(CoreError::NoGameDirConfigured)?;
        let game_paths = GamePaths::new(game_dir);

        let effective_sights = self.resolve_effective_user_sights_dir();
        let options = ReconcileOptions {
            strategy: self.store.syncable.deploy_strategy,
            user_sights_dir: effective_sights,
            sync_config_blk: true,
            loc_workspaces_dir: Some(self.library_data_paths().loc_workspaces_dir()),
        };

        let active_playset = self.store.syncable.active_playset().cloned();
        let report = reconcile_playset(
            active_playset.as_ref(),
            &game_paths,
            &self.store.library,
            &mut self.store.ledger,
            &self.process_checker,
            &options,
        )?;

        self.store.save_ledger()?;

        // Update cached environment state incrementally without triggering redundant OS process
        // snapshots or crawling `Documents/My Games/WarThunder/Saves` on every switch.
        self.cached_running_processes.clear();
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
        self.rebuild_snapshot();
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
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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
            self.reconcile_if_game_configured()?
        } else {
            self.rebuild_snapshot();
            None
        };
        Ok((patch_report, reconcile_report))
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
            let lang_dir = GamePaths::new(game_dir.clone()).lang_dir();
            self.loc_base_catalog =
                Arc::new(LocBaseCatalog::load_from_lang_dir(&lang_dir).unwrap_or_default());
        } else {
            self.loc_base_catalog = Arc::new(LocBaseCatalog::default());
        }
        self.rebuild_snapshot();
        self.snapshot.clone()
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
                    let loaded = Arc::new(
                        LocWorkspace::load_or_default(&path, id)
                            .unwrap_or_else(|_| LocWorkspace::new(id)),
                    );
                    self.loc_workspace_cache
                        .insert(id.to_string(), Arc::clone(&loaded));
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
        let lib_paths = self.library_data_paths();
        let ws_path = lib_paths.loc_workspace_file(playset_id);
        let mut ws = self.load_loc_workspace(Some(playset_id));
        let is_fav = ws.toggle_favorite(target_csv, key);
        ws.save_json(&ws_path)?;
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        self.rebuild_snapshot();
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
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        if is_active {
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        if is_active {
            self.reconcile_if_game_configured()
        } else {
            self.rebuild_snapshot();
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
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        let report = if is_active {
            self.reconcile_if_game_configured()?
        } else {
            self.rebuild_snapshot();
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
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        let report = if is_active {
            self.reconcile_if_game_configured()?
        } else {
            self.rebuild_snapshot();
            None
        };
        Ok((removed, report))
    }

    /// Extracts an imported localization archive, folder, or `.csv` and computes a 3-way diff
    /// preview against the official base catalog and `playset_id`'s workspace.
    pub fn preview_loc_pack_diff(
        &self,
        playset_id: Option<&str>,
        source_path: &Path,
        selected_variant_id: Option<&str>,
        language_filter: Option<&str>,
        include_unreferenced: bool,
    ) -> Result<LocPackDiffPreview, CoreError> {
        let extracted =
            extract_loc_pack_for_diff(source_path, selected_variant_id, include_unreferenced)?;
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
        self.loc_workspace_cache
            .insert(playset_id.to_string(), Arc::new(ws));
        let report = if is_active {
            self.reconcile_if_game_configured()?
        } else {
            self.rebuild_snapshot();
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
                self.loc_workspace_cache.insert(ps.id.clone(), Arc::new(ws));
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
            remove_preview(&self.library_data_paths().previews_dir(), &old_rel);
        }
        self.store.save_library()?;
        self.rebuild_snapshot();
        Ok(())
    }

    fn refresh_skin_dds_summary_cache(&mut self) {
        let valid_ids: BTreeSet<&str> = self
            .store
            .library
            .skins
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        self.cached_skin_dds_summaries
            .retain(|id, _| valid_ids.contains(id.as_str()));

        for skin in &self.store.library.skins {
            let needs_compute = match self.cached_skin_dds_summaries.get(&skin.id) {
                Some((cached_bytes, _)) => *cached_bytes != skin.byte_size,
                None => true,
            };
            if needs_compute {
                let summary = inspect_skin_record(skin)
                    .ok()
                    .and_then(|d| d.resolution_format_summary());
                self.cached_skin_dds_summaries
                    .insert(skin.id.clone(), (skin.byte_size, summary));
            }
        }
    }

    fn reconcile_if_game_configured(&mut self) -> Result<Option<ReconcileReport>, CoreError> {
        if self.store.local.game_dir.is_some() {
            Ok(Some(self.reconcile_active_playset()?))
        } else {
            self.rebuild_snapshot();
            Ok(None)
        }
    }

    fn rebuild_snapshot(&mut self) {
        self.refresh_skin_dds_summary_cache();
        self.revision = self.revision.saturating_add(1);
        let active_sights = self.resolve_effective_user_sights_dir().or_else(|| {
            self.store
                .local
                .game_dir
                .as_ref()
                .map(|g| GamePaths::new(g.clone()).user_sights_dir())
        });

        self.snapshot = build_snapshot(
            self.revision,
            &self.store,
            &self.discovered_installations,
            &self.discovered_user_sights,
            active_sights,
            self.cached_config_blk.clone(),
            self.cached_game_version.clone(),
            &self.cached_running_processes,
            &self.cached_vehicle_names,
            &self.cached_skin_dds_summaries,
            &self.loc_base_catalog,
            &self.loc_workspace_cache,
            self.store.syncable.active_playset_id.as_deref(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn build_snapshot(
    revision: u64,
    store: &ConfigStore,
    discovered_installations: &[DetectedInstallation],
    discovered_user_sights: &[UserSightsLocation],
    active_user_sights_dir: Option<PathBuf>,
    config_blk: Option<ConfigBlkStatus>,
    game_version: Option<String>,
    running_processes: &[String],
    vehicle_names: &VehicleNameCache,
    skin_dds_summaries: &HashMap<String, (u64, Option<String>)>,
    loc_base_catalog: &LocBaseCatalog,
    loc_workspace_cache: &HashMap<String, Arc<LocWorkspace>>,
    viewed_playset_id: Option<&str>,
) -> AppSnapshot {
    let active_ps = store.syncable.active_playset();
    let viewed_ps = viewed_playset_id.and_then(|id| store.syncable.get_playset(id));
    let is_vanilla = active_ps.is_none();
    let lib_paths = DataPaths::from_root(store.local.backup_dir.clone());

    let enabled_skins_set: BTreeSet<&str> = viewed_ps
        .map(|p| p.enabled_skins.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let enabled_sights_set: BTreeSet<&str> = viewed_ps
        .map(|p| p.enabled_sights.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let enabled_hangar_id: Option<&str> = viewed_ps.and_then(|p| p.enabled_hangar.as_deref());
    let enabled_missions_set: BTreeSet<&str> = viewed_ps
        .map(|p| p.enabled_missions.iter().map(String::as_str).collect())
        .unwrap_or_default();

    // Skins slice (projected for viewed_ps)
    let lang = store.syncable.language;
    let active_vehicle_names: Arc<BTreeMap<String, String>> = Arc::new(
        vehicle_names
            .iter()
            .filter_map(|(id, (zh, en))| {
                let label = match lang {
                    Language::ZhCn => zh.as_ref().or(en.as_ref()),
                    Language::EnUs => en.as_ref().or(zh.as_ref()),
                }?;
                Some((id.clone(), label.clone()))
            })
            .collect(),
    );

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
                resolve_preview_paths(&lib_paths, rec.preview_image.as_deref());
            let dds_summary = skin_dds_summaries
                .get(&rec.id)
                .and_then(|(_, summary)| summary.clone());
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
    let enabled_skins_count = skin_items.iter().filter(|i| i.enabled).count();

    // Sounds slice + deterministic conflict graph (projected for viewed_ps)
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
            let is_version_stale = is_sound_version_stale(
                rec.verified_game_version.as_deref(),
                game_version.as_deref(),
            );
            let (preview_path, thumb_path) =
                resolve_preview_paths(&lib_paths, rec.preview_image.as_deref());
            SoundViewItem {
                record: rec.clone(),
                enabled: priority_index.is_some(),
                priority_index,
                disabled_banks,
                conflicting_banks,
                is_version_stale,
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
    let enabled_sounds_count = sound_items.iter().filter(|i| i.enabled).count();
    let stale_sounds_count = sound_items
        .iter()
        .filter(|i| i.enabled && i.is_version_stale)
        .count();

    // Sights slice (projected for viewed_ps)
    let sight_items: Vec<SightViewItem> = store
        .library
        .sights
        .iter()
        .map(|rec| {
            let (preview_path, thumb_path) =
                resolve_preview_paths(&lib_paths, rec.preview_image.as_deref());
            SightViewItem {
                enabled: enabled_sights_set.contains(rec.id.as_str()),
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
                record: rec.clone(),
            }
        })
        .collect();
    let enabled_sights_count = sight_items.iter().filter(|i| i.enabled).count();

    // Localization slice (projected for viewed_ps): keep deterministic library order so toggling
    // a localization mod on/off leaves it in place while `Playset.enabled_locs` retains overlay order.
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
    let enabled_locs_count = loc_items.iter().filter(|i| i.enabled).count();

    let (has_lang_dir, has_localization_blk) = store
        .local
        .game_dir
        .as_ref()
        .map(|g| {
            let gp = GamePaths::new(g.clone());
            (gp.lang_dir().is_dir(), gp.localization_blk().is_file())
        })
        .unwrap_or((false, false));

    let load_ws_stats = |ps_id: Option<&str>| -> (Arc<LocWorkspace>, u64) {
        let Some(id) = ps_id else {
            return (Arc::new(LocWorkspace::new("vanilla")), 0);
        };
        let path = lib_paths.loc_workspace_file(id);
        let bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if let Some(cached) = loc_workspace_cache.get(id) {
            return (Arc::clone(cached), bytes);
        }
        let ws = Arc::new(
            LocWorkspace::load_or_default(&path, id).unwrap_or_else(|_| LocWorkspace::new(id)),
        );
        (ws, bytes)
    };
    let (viewed_ws, viewed_ws_bytes) = load_ws_stats(viewed_playset_id);
    let (ov_loc_modified_entries, ov_loc_modified_files) =
        if viewed_playset_id == store.syncable.active_playset_id.as_deref() {
            (viewed_ws.cell_count(), viewed_ws.modified_file_count())
        } else {
            let (active_ws, _) = load_ws_stats(store.syncable.active_playset_id.as_deref());
            (active_ws.cell_count(), active_ws.modified_file_count())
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
    let viewed_sources = viewed_ws.source_summaries();
    let viewed_modified_entries = viewed_ws.cell_count();
    let viewed_modified_files = viewed_ws.modified_file_count();
    let viewed_favorites = viewed_ws.favorite_count();

    // Hangars slice (mutually exclusive — at most one enabled in viewed_ps)
    let hangar_items: Vec<HangarItem> = store
        .library
        .hangars
        .iter()
        .map(|rec| {
            let (preview_path, thumb_path) =
                resolve_preview_paths(&lib_paths, rec.preview_image.as_deref());
            HangarItem {
                enabled: enabled_hangar_id == Some(rec.id.as_str()),
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
                record: rec.clone(),
            }
        })
        .collect();
    let enabled_hangars_count = hangar_items.iter().filter(|i| i.enabled).count();
    let active_hangar_blk = config_blk.as_ref().and_then(|c| c.hangar_blk.clone());

    // Missions slice (multi-select in viewed_ps)
    let mission_items: Vec<MissionItem> = store
        .library
        .missions
        .iter()
        .map(|rec| {
            let (preview_path, thumb_path) =
                resolve_preview_paths(&lib_paths, rec.preview_image.as_deref());
            MissionItem {
                enabled: enabled_missions_set.contains(rec.id.as_str()),
                preview_path,
                thumb_path,
                preview_dimensions: rec.preview_dimensions,
                record: rec.clone(),
            }
        })
        .collect();
    let enabled_missions_count = mission_items.iter().filter(|i| i.enabled).count();

    // Overview counts ALWAYS reflect the real deployed `active_playset_id` (even when Manage is
    // viewing/editing an inactive playset).
    let (
        ov_enabled_skins,
        ov_enabled_sounds,
        ov_enabled_sights,
        ov_enabled_locs,
        ov_hangars_enabled,
        ov_missions_enabled,
        ov_sound_conflict_count,
    ) = if viewed_playset_id == store.syncable.active_playset_id.as_deref() {
        (
            enabled_skins_count,
            enabled_sounds_count,
            enabled_sights_count,
            enabled_locs_count,
            enabled_hangars_count,
            enabled_missions_count,
            sound_graph.conflicts.len(),
        )
    } else if let Some(ps) = active_ps {
        let active_sound_graph =
            compute_sound_conflicts(&ps.enabled_sounds, &store.library, &ps.disabled_sound_banks);
        (
            ps.enabled_skins.len(),
            ps.enabled_sounds.len(),
            ps.enabled_sights.len(),
            ps.enabled_locs.len(),
            usize::from(ps.enabled_hangar.is_some()),
            ps.enabled_missions.len(),
            active_sound_graph.conflicts.len(),
        )
    } else {
        (0, 0, 0, 0, 0, 0, 0)
    };

    // Playset summaries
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

    let overview = Arc::new(OverviewSlice {
        game_dir: store.local.game_dir.clone(),
        game_version,
        game_running: !running_processes.is_empty(),
        running_processes: running_processes.to_vec(),
        config_blk,
        hangar_blk: active_hangar_blk.clone(),
        active_playset_id: store.syncable.active_playset_id.clone(),
        active_playset_name: active_ps.map(|p| p.name.clone()),
        is_vanilla,
        playsets,
        total_skins: skin_items.len(),
        enabled_skins: ov_enabled_skins,
        total_sounds: sound_items.len(),
        enabled_sounds: ov_enabled_sounds,
        total_sights: sight_items.len(),
        enabled_sights: ov_enabled_sights,
        total_locs: loc_items.len(),
        enabled_locs: ov_enabled_locs,
        loc_modified_entries: ov_loc_modified_entries,
        loc_modified_files: ov_loc_modified_files,
        hangars_total: hangar_items.len(),
        hangars_enabled: ov_hangars_enabled,
        missions_total: mission_items.len(),
        missions_enabled: ov_missions_enabled,
        sound_conflict_count: ov_sound_conflict_count,
        library_total_bytes: store.library.total_byte_size(),
        deployed_entry_count: store.ledger.entries.len(),
        discovered_user_sights: discovered_user_sights.to_vec(),
        active_user_sights_dir,
        vehicle_names: active_vehicle_names,
    });

    let skins = Arc::new(SkinsSlice {
        total_count: skin_items.len(),
        enabled_count: enabled_skins_count,
        items: skin_items,
    });

    let sounds = Arc::new(SoundsSlice {
        total_count: sound_items.len(),
        enabled_count: enabled_sounds_count,
        stale_count: stale_sounds_count,
        items: sound_items,
        conflicts: sound_graph.conflicts,
        effective_banks: sound_graph.effective_banks,
    });

    let sights = Arc::new(SightsSlice {
        total_count: sight_items.len(),
        enabled_count: enabled_sights_count,
        items: sight_items,
    });

    let localization = Arc::new(LocSlice {
        total_count: loc_items.len(),
        enabled_count: enabled_locs_count,
        items: loc_items,
        has_lang_dir,
        has_localization_blk,
        mounted_blk_entries: store.ledger.managed_blk_entries.clone(),
        csv_files,
        languages: loc_base_catalog.languages.clone(),
        sources: viewed_sources,
        modified_entry_count: viewed_modified_entries,
        modified_file_count: viewed_modified_files,
        favorite_entry_count: viewed_favorites,
        workspace_byte_size: viewed_ws_bytes,
    });

    let hangars = Arc::new(HangarsSlice {
        total_count: hangar_items.len(),
        enabled_count: enabled_hangars_count,
        active_hangar_id: enabled_hangar_id.map(str::to_owned),
        active_hangar_blk,
        items: hangar_items,
    });

    let missions = Arc::new(MissionsSlice {
        total_count: mission_items.len(),
        enabled_count: enabled_missions_count,
        items: mission_items,
    });

    let library_same_volume = store
        .local
        .game_dir
        .as_deref()
        .and_then(|game| wingman_sys::is_same_volume(&store.local.backup_dir, game).ok());

    let settings = Arc::new(SettingsSlice {
        settings: store.app_settings(),
        data_root: store.paths().root().to_path_buf(),
        library_dir: library_dir_for(&store.local.backup_dir),
        backups_dir: backups_dir_for(&store.local.backup_dir),
        discovered_installations: discovered_installations.to_vec(),
        notices: store.notices().to_vec(),
        library_same_volume,
    });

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

fn resolve_preview_paths(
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

fn load_vehicle_names_from_lang(game_dir: &Path) -> VehicleNameCache {
    let units_csv = GamePaths::new(game_dir.to_path_buf())
        .lang_dir()
        .join("units.csv");
    if !units_csv.is_file() {
        return VehicleNameCache::new();
    }
    let Ok(table) = CsvTable::parse_file(&units_csv) else {
        return VehicleNameCache::new();
    };
    let zh_col = table.find_column("Chinese");
    let en_col = table.find_column("English");
    if zh_col.is_none() && en_col.is_none() {
        return VehicleNameCache::new();
    }

    // Track per-stem priority (`_shop` = 4 > `_0` = 3 > `_1` = 2 > `_2` = 1) so the cleanest
    // hangar/shop localized name always wins while still covering units that omit `_shop`.
    #[derive(Default)]
    struct BestVehicleName {
        zh_prio: u8,
        zh: Option<String>,
        en_prio: u8,
        en: Option<String>,
    }
    let mut best: BTreeMap<String, BestVehicleName> = BTreeMap::new();
    for row in &table.rows {
        let key = row.key();
        let (vehicle_id, prio) = if let Some(stem) = key.strip_suffix("_shop") {
            (stem, 4u8)
        } else if let Some(stem) = key.strip_suffix("_0") {
            (stem, 3u8)
        } else if let Some(stem) = key.strip_suffix("_1") {
            (stem, 2u8)
        } else if let Some(stem) = key.strip_suffix("_2") {
            (stem, 1u8)
        } else {
            continue;
        };
        if vehicle_id.is_empty() {
            continue;
        }
        let zh = zh_col
            .and_then(|c| row.get(c))
            .map(clean_csv_display_name)
            .filter(|s| !s.is_empty());
        let en = en_col
            .and_then(|c| row.get(c))
            .map(clean_csv_display_name)
            .filter(|s| !s.is_empty());
        if zh.is_none() && en.is_none() {
            continue;
        }
        let lower_id = vehicle_id.to_ascii_lowercase();
        let entry = best.entry(lower_id).or_default();
        if let Some(zh_val) = zh
            && prio > entry.zh_prio
        {
            entry.zh_prio = prio;
            entry.zh = Some(zh_val);
        }
        if let Some(en_val) = en
            && prio > entry.en_prio
        {
            entry.en_prio = prio;
            entry.en = Some(en_val);
        }
    }
    best.into_iter().map(|(k, v)| (k, (v.zh, v.en))).collect()
}

fn clean_csv_display_name(raw: &str) -> String {
    raw.replace('\u{200B}', "").trim().to_owned()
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

struct BorrowedProcessChecker<'a, P: ProcessChecker>(&'a P);

impl<P: ProcessChecker> ProcessChecker for BorrowedProcessChecker<'_, P> {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<wingman_sys::RunningProcess> {
        self.0.running_processes_matching(names)
    }

    fn running_war_thunder_processes(&self) -> Vec<wingman_sys::RunningProcess> {
        self.0.running_war_thunder_processes()
    }
}
