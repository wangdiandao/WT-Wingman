//! Headless configuration, playset management, mod library registry, and deployment ledger
//! for WT-Wingman.
//!
//! This crate has zero UI dependencies and persists state across two configuration domains
//! (`settings.toml` + `local.toml`) alongside atomic JSON stores (`library.json`, `ledger.json`)
//! with `.bak` recovery and `.broken-<unix>` corruption quarantine.

pub mod atomic;
pub mod error;
pub mod ledger;
pub mod library;
pub mod maintenance;
pub mod paths;
pub mod playset;
pub mod settings;

pub use atomic::{StoreNotice, atomic_write_raw, atomic_write_with_backup, load_with_recovery};
pub use error::ConfigError;
pub use ledger::{
    DeployMethod, DeployedEntry, DeploymentLedger, LEDGER_SCHEMA_VERSION, ManagedSurface,
    normalize_ledger_key, validate_relative_path,
};
pub use library::{
    HangarRecord, LIBRARY_SCHEMA_VERSION, LibraryLookup, LocModRecord, LocParadigm, MissionRecord,
    ModKind, ModLibrary, SightRecord, SightScope, SkinRecord, SoundDomainTag, SoundModRecord,
    normalize_mod_tags, normalize_source_url,
};
pub use maintenance::{
    BackupExportOptions, BackupExportReport, BackupImportOptions, BackupImportReport,
    DiagnosticsInfo, REDACTED_TOKEN, compute_file_sha256, export_config_backup_zip,
    export_config_backup_zip_with_options, export_diagnostics_zip, import_config_backup_zip,
    import_config_backup_zip_with_options, parse_sha256sums, redact_sensitive_text,
    verify_file_sha256,
};
pub use paths::{
    DATA_DIR_ENV, DEBUG_DATA_DIR_NAME, DEFAULT_DATA_DIR_NAME, DataPaths, backups_dir_for,
    is_portable_install, library_dir_for,
};
pub use playset::{
    DeleteActiveFallback, Playset, VANILLA_DISPLAY_NAME_EN, VANILLA_DISPLAY_NAME_ZH,
};
pub use settings::{
    AppSettings, CONFIG_SCHEMA_VERSION, DEFAULT_THEME_SEED, DeployStrategy, DetectedGameDirRecord,
    GameDirSource, Language, LocalMachineConfig, SyncableConfig, ThemeMode, UiDensity,
    WindowGeometry,
};

/// High-level persistent store aggregating dual-domain settings, playsets, mod library registry,
/// and the deployment ledger.
#[derive(Debug, Clone)]
pub struct ConfigStore {
    paths: DataPaths,
    pub syncable: SyncableConfig,
    pub local: LocalMachineConfig,
    pub library: ModLibrary,
    pub ledger: DeploymentLedger,
    notices: Vec<StoreNotice>,
}

impl ConfigStore {
    /// Opens or initializes the store under `paths`.
    ///
    /// Corrupted files are automatically quarantined as `<file>.broken-<unix>` and recovered
    /// from `<file>.bak` when available; any recovery events are recorded in [`Self::notices`].
    pub fn open(paths: DataPaths) -> Result<Self, ConfigError> {
        let mut notices = Vec::new();

        let settings_path = paths.settings_file();
        let (mut syncable, notice) = load_with_recovery(
            &settings_path,
            |bytes| {
                let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
                let parsed: SyncableConfig = toml::from_str(text).map_err(|e| e.to_string())?;
                if parsed.schema_version > CONFIG_SCHEMA_VERSION {
                    return Err(format!(
                        "unsupported schema_version {} (max {})",
                        parsed.schema_version, CONFIG_SCHEMA_VERSION
                    ));
                }
                Ok(parsed)
            },
            SyncableConfig::default,
        )?;
        syncable.sanitize();
        if let Some(n) = notice {
            notices.push(n);
        }

        let local_path = paths.local_config_file();
        let default_backup = paths.root().to_path_buf();
        let (local, notice) = load_with_recovery(
            &local_path,
            |bytes| {
                let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
                let parsed: LocalMachineConfig = toml::from_str(text).map_err(|e| e.to_string())?;
                if parsed.schema_version > CONFIG_SCHEMA_VERSION {
                    return Err(format!(
                        "unsupported schema_version {} (max {})",
                        parsed.schema_version, CONFIG_SCHEMA_VERSION
                    ));
                }
                Ok(parsed)
            },
            || LocalMachineConfig::with_backup_dir(default_backup),
        )?;
        if let Some(n) = notice {
            notices.push(n);
        }

        let library_path = paths.library_file();
        let (library, notice) = load_with_recovery(
            &library_path,
            |bytes| {
                let parsed: ModLibrary =
                    serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
                if parsed.schema_version > LIBRARY_SCHEMA_VERSION {
                    return Err(format!(
                        "unsupported schema_version {} (max {})",
                        parsed.schema_version, LIBRARY_SCHEMA_VERSION
                    ));
                }
                Ok(parsed)
            },
            ModLibrary::default,
        )?;
        if let Some(n) = notice {
            notices.push(n);
        }

        let ledger_path = paths.ledger_file();
        let (ledger, notice) = load_with_recovery(
            &ledger_path,
            |bytes| {
                let parsed: DeploymentLedger =
                    serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
                if parsed.schema_version > LEDGER_SCHEMA_VERSION {
                    return Err(format!(
                        "unsupported schema_version {} (max {})",
                        parsed.schema_version, LEDGER_SCHEMA_VERSION
                    ));
                }
                Ok(parsed)
            },
            DeploymentLedger::default,
        )?;
        if let Some(n) = notice {
            notices.push(n);
        }

        Ok(Self {
            paths,
            syncable,
            local,
            library,
            ledger,
            notices,
        })
    }

    /// Returns the resolved [`DataPaths`] for this store.
    pub fn paths(&self) -> &DataPaths {
        &self.paths
    }

    /// Returns recovery notices collected during [`Self::open`].
    pub fn notices(&self) -> &[StoreNotice] {
        &self.notices
    }

    /// Takes and clears recovery notices (e.g. after presenting them once to the user).
    pub fn take_notices(&mut self) -> Vec<StoreNotice> {
        std::mem::take(&mut self.notices)
    }

    /// Returns the unified [`AppSettings`] projection.
    pub fn app_settings(&self) -> AppSettings {
        AppSettings::from_domains(&self.syncable, &self.local)
    }

    /// Updates both configuration domains from an [`AppSettings`] value.
    pub fn apply_app_settings(&mut self, settings: AppSettings) -> Result<(), ConfigError> {
        settings.apply_to_domains(&mut self.syncable, &mut self.local)
    }

    /// Atomically saves `settings.toml` with `.bak` backup.
    pub fn save_settings(&self) -> Result<(), ConfigError> {
        let path = self.paths.settings_file();
        let text = toml::to_string_pretty(&self.syncable).map_err(|e| ConfigError::Toml {
            path: path.clone(),
            message: e.to_string(),
        })?;
        atomic_write_with_backup(&path, text.as_bytes())
    }

    /// Atomically saves `local.toml` with `.bak` backup.
    pub fn save_local(&self) -> Result<(), ConfigError> {
        let path = self.paths.local_config_file();
        let text = toml::to_string_pretty(&self.local).map_err(|e| ConfigError::Toml {
            path: path.clone(),
            message: e.to_string(),
        })?;
        atomic_write_with_backup(&path, text.as_bytes())
    }

    /// Atomically saves `library.json` with `.bak` backup.
    pub fn save_library(&self) -> Result<(), ConfigError> {
        let path = self.paths.library_file();
        let bytes = serde_json::to_vec_pretty(&self.library).map_err(|e| ConfigError::Json {
            path: path.clone(),
            source: e,
        })?;
        atomic_write_with_backup(&path, &bytes)
    }

    /// Atomically saves `ledger.json` as compact JSON with `.bak` backup.
    pub fn save_ledger(&self) -> Result<(), ConfigError> {
        let path = self.paths.ledger_file();
        let bytes = serde_json::to_vec(&self.ledger).map_err(|e| ConfigError::Json {
            path: path.clone(),
            source: e,
        })?;
        atomic_write_with_backup(&path, &bytes)
    }

    /// Atomically saves all configuration and state files.
    pub fn save_all(&self) -> Result<(), ConfigError> {
        self.save_settings()?;
        self.save_local()?;
        self.save_library()?;
        self.save_ledger()?;
        Ok(())
    }

    /// Prunes stale mod IDs across all playsets based on the current [`ModLibrary`].
    pub fn prune_playsets_against_library(&mut self) {
        let (skins, sounds, sights, locs, hangars, missions) = self.library.valid_id_sets();
        for ps in &mut self.syncable.playsets {
            ps.prune_missing_mods(&skins, &sounds, &sights, &locs, &hangars, &missions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;

    #[test]
    fn data_paths_resolution_priority() {
        let dir = TempDir::new().unwrap();
        let exe_dir = dir.path();

        // Default release: <exe_dir>/WT-Wingman-Data
        let rel = DataPaths::resolve_with_exe_dir(exe_dir, None, None, false);
        assert_eq!(rel.root(), exe_dir.join(DEFAULT_DATA_DIR_NAME));
        assert_eq!(
            rel.library_dir(),
            exe_dir.join(DEFAULT_DATA_DIR_NAME).join("library")
        );
        assert_eq!(
            rel.backups_dir(),
            exe_dir.join(DEFAULT_DATA_DIR_NAME).join("backups")
        );

        // Default debug isolation: <exe_dir>/WT-Wingman-dev
        let dbg = DataPaths::resolve_with_exe_dir(exe_dir, None, None, true);
        assert_eq!(dbg.root(), exe_dir.join(DEBUG_DATA_DIR_NAME));

        // .portable marker overrides default
        fs::write(exe_dir.join(".portable"), b"").unwrap();
        let portable = DataPaths::resolve_with_exe_dir(exe_dir, None, None, false);
        assert_eq!(portable.root(), exe_dir.join("data"));

        // Env overrides .portable
        let custom_env = exe_dir.join("env-data");
        let env_p = DataPaths::resolve_with_exe_dir(
            exe_dir,
            None,
            Some(custom_env.to_str().unwrap()),
            false,
        );
        assert_eq!(env_p.root(), custom_env);

        // CLI overrides env
        let custom_cli = exe_dir.join("cli-data");
        let cli_p = DataPaths::resolve_with_exe_dir(
            exe_dir,
            Some(&custom_cli),
            Some(custom_env.to_str().unwrap()),
            false,
        );
        assert_eq!(cli_p.root(), custom_cli);
    }

    #[test]
    fn playset_crud_vanilla_and_ordering() {
        let mut cfg = SyncableConfig::default();
        assert!(cfg.is_vanilla());
        assert!(cfg.active_playset().is_none());

        // Reject empty names
        assert!(matches!(
            cfg.create_playset("   "),
            Err(ConfigError::EmptyPlaysetName)
        ));

        // Create two playsets
        let id1 = cfg.create_playset("空战常用").unwrap().id.clone();
        let id2 = cfg.create_playset("陆战拟真").unwrap().id.clone();

        // Duplicate name rejected case-insensitively/trimmed
        assert!(matches!(
            cfg.create_playset("  空战常用 "),
            Err(ConfigError::DuplicatePlaysetName(_))
        ));

        // Toggle & reorder mods in playset 1
        {
            let ps = cfg.get_playset_mut(&id1).unwrap();
            ps.set_skin_enabled("skin-j35", true);
            ps.set_skin_enabled("skin-j35", true); // idempotent
            ps.set_sound_enabled("snd-pla", true);
            ps.set_sound_enabled("snd-chisa", true);
            ps.set_sound_enabled("snd-animals", true);
            ps.set_sound_bank_disabled("snd-chisa", "tanks_weapons.bank", true);
            ps.set_sight_enabled("sight-song", true);
            ps.set_loc_enabled("loc-newzh", true);
            ps.set_loc_enabled("loc-custom", true);

            assert_eq!(ps.enabled_skins, vec!["skin-j35"]);
            assert_eq!(
                ps.enabled_sounds,
                vec!["snd-pla", "snd-chisa", "snd-animals"]
            );
            assert!(ps.is_sound_bank_disabled("snd-chisa", "TANKS_WEAPONS.BANK"));

            assert!(ps.move_sound_priority("snd-animals", 0));
            assert_eq!(
                ps.enabled_sounds,
                vec!["snd-animals", "snd-pla", "snd-chisa"]
            );

            ps.reorder_sounds(&["snd-chisa".into(), "snd-pla".into()]);
            assert_eq!(
                ps.enabled_sounds,
                vec!["snd-chisa", "snd-pla", "snd-animals"]
            );

            ps.reorder_locs(&["loc-custom".into(), "loc-newzh".into()]);
            assert_eq!(ps.enabled_locs, vec!["loc-custom", "loc-newzh"]);

            ps.set_hangar_enabled("hangar-island", true);
            ps.set_mission_enabled("mission-polygon", true);
            assert_eq!(ps.enabled_hangar.as_deref(), Some("hangar-island"));
            assert_eq!(ps.enabled_missions, vec!["mission-polygon"]);
        }

        // Clone playset preserves contents & order (including hangar & missions)
        let id_clone = cfg.clone_playset(&id1, "空战备份").unwrap().id.clone();
        assert_ne!(id_clone, id1);
        let cloned = cfg.get_playset(&id_clone).unwrap();
        assert_eq!(
            cloned.enabled_sounds,
            vec!["snd-chisa", "snd-pla", "snd-animals"]
        );
        assert!(cloned.is_sound_bank_disabled("snd-chisa", "tanks_weapons.bank"));
        assert_eq!(cloned.enabled_hangar.as_deref(), Some("hangar-island"));
        assert_eq!(cloned.enabled_missions, vec!["mission-polygon"]);

        // Rename playset
        cfg.rename_playset(&id2, "陆战历史").unwrap();
        assert_eq!(cfg.get_playset(&id2).unwrap().name, "陆战历史");
        assert!(matches!(
            cfg.rename_playset(&id2, "空战常用"),
            Err(ConfigError::DuplicatePlaysetName(_))
        ));

        // Activate playset then delete it -> falls back to Vanilla
        cfg.set_active_playset(Some(&id1)).unwrap();
        assert!(!cfg.is_vanilla());
        assert_eq!(cfg.active_playset().unwrap().id, id1);

        cfg.delete_playset(&id1).unwrap();
        assert!(cfg.is_vanilla());
        assert!(cfg.active_playset_id.is_none());

        // Activate id2 then delete with FirstRemainingOrVanilla -> falls back to id_clone
        cfg.set_active_playset(Some(&id2)).unwrap();
        cfg.delete_playset_with_fallback(&id2, DeleteActiveFallback::FirstRemainingOrVanilla)
            .unwrap();
        assert_eq!(cfg.active_playset_id.as_deref(), Some(id_clone.as_str()));
    }

    #[test]
    fn store_roundtrip_and_corruption_bak_recovery() {
        let dir = TempDir::new().unwrap();
        let paths = DataPaths::from_root(dir.path().join("WT-Wingman-Data"));
        paths.ensure_dirs().unwrap();

        let mut store = ConfigStore::open(paths.clone()).unwrap();
        assert!(store.notices().is_empty());

        // First save creates settings.toml
        let ps_id = store
            .syncable
            .create_playset("默认配置")
            .unwrap()
            .id
            .clone();
        store.syncable.set_active_playset(Some(&ps_id)).unwrap();
        store.syncable.language = Language::EnUs;
        store.local.game_dir = Some(PathBuf::from(r"D:\Games\War Thunder"));
        store.local.upsert_known_game_dir(DetectedGameDirRecord {
            path: PathBuf::from(r"D:\Games\War Thunder"),
            source: GameDirSource::Steam,
            version: Some("2.59.0.73".into()),
            last_verified_at: Some(1_700_000_000),
        });
        store.library.upsert_loc(LocModRecord {
            id: "loc-newzh".into(),
            display_name: "现实名称新改进汉化".into(),
            stored_path: paths.loc_overlays_dir().join("loc-newzh"),
            byte_size: 292_405,
            imported_at: 1_700_000_000,
            paradigm: LocParadigm::ModularBlkOverlay,
            target_csv_files: vec!["units.csv".into(), "menu.csv".into()],
            entry_count: 15_000,
            modular_blk_files: vec!["NewZh/NewZh_units.csv".into()],
            pack_json_name: None,
            pack_json_kind: None,
        });
        store
            .ledger
            .record_entry(DeployedEntry {
                relative_path: PathBuf::from("lang/NewZh/NewZh_units.csv"),
                surface: ManagedSurface::Lang,
                mod_id: "loc-newzh".into(),
                method: DeployMethod::Copy,
                byte_size: 659_947,
                deployed_at: 1_700_000_000,
                is_dir: false,
                source_path: None,
                source_mtime_secs: None,
            })
            .unwrap();
        store.save_all().unwrap();

        // Second save creates .bak of the first good state, then saves updated language
        store.syncable.language = Language::ZhCn;
        store.save_settings().unwrap();
        assert!(atomic::backup_path_for(&paths.settings_file()).exists());

        // Corrupt settings.toml on disk
        fs::write(paths.settings_file(), b"this is = [not valid toml!!!").unwrap();

        // Re-open should quarantine corrupted file and recover from .bak (which had EnUs)
        let reopened = ConfigStore::open(paths.clone()).unwrap();
        assert_eq!(reopened.notices().len(), 1);
        assert!(matches!(
            &reopened.notices()[0],
            StoreNotice::RecoveredFromBackup { quarantined_to, .. } if quarantined_to.exists()
        ));
        assert_eq!(reopened.syncable.language, Language::EnUs);
        assert_eq!(
            reopened.syncable.active_playset_id.as_deref(),
            Some(ps_id.as_str())
        );
        assert_eq!(reopened.library.locs.len(), 1);
        assert_eq!(reopened.ledger.entries.len(), 1);

        // Corrupt library.json when no .bak exists -> ResetToDefault
        fs::write(paths.library_file(), b"{broken json").unwrap();
        let reopened2 = ConfigStore::open(paths).unwrap();
        assert!(reopened2.library.locs.is_empty());
        assert!(matches!(
            reopened2.notices().first(),
            Some(StoreNotice::ResetToDefault { .. })
        ));
    }

    #[test]
    fn ledger_rejects_path_traversal_and_computes_stale_entries() {
        let mut ledger = DeploymentLedger::default();
        assert!(matches!(
            ledger.record_entry(DeployedEntry {
                relative_path: PathBuf::from("../outside.txt"),
                surface: ManagedSurface::UserSkins,
                mod_id: "m1".into(),
                method: DeployMethod::Copy,
                byte_size: 10,
                deployed_at: 0,
                is_dir: false,
                source_path: None,
                source_mtime_secs: None,
            }),
            Err(ConfigError::UnsafeRelativePath(_))
        ));
        assert!(matches!(
            ledger.record_entry(DeployedEntry {
                relative_path: PathBuf::from(r"C:\Windows\System32\evil.dll"),
                surface: ManagedSurface::UserSkins,
                mod_id: "m1".into(),
                method: DeployMethod::Copy,
                byte_size: 10,
                deployed_at: 0,
                is_dir: false,
                source_path: None,
                source_mtime_secs: None,
            }),
            Err(ConfigError::UnsafeRelativePath(_))
        ));

        ledger
            .record_entry(DeployedEntry {
                relative_path: PathBuf::from("sound/mod/crew.bank"),
                surface: ManagedSurface::SoundMod,
                mod_id: "s1".into(),
                method: DeployMethod::Hardlink,
                byte_size: 1024,
                deployed_at: 1,
                is_dir: false,
                source_path: None,
                source_mtime_secs: None,
            })
            .unwrap();
        ledger
            .record_entry(DeployedEntry {
                relative_path: PathBuf::from("sound/mod/weapons.bank"),
                surface: ManagedSurface::SoundMod,
                mod_id: "s2".into(),
                method: DeployMethod::Hardlink,
                byte_size: 2048,
                deployed_at: 1,
                is_dir: false,
                source_path: None,
                source_mtime_secs: None,
            })
            .unwrap();

        assert!(ledger.is_managed_path(Path::new("sound/mod/CREW.BANK")));
        let desired = BTreeSet::from([PathBuf::from("sound/mod/crew.bank")]);
        let stale = ledger.stale_entries(&desired);
        assert_eq!(stale.len(), 1);
        assert_eq!(
            stale[0].relative_path,
            PathBuf::from("sound/mod/weapons.bank")
        );

        // Entering Vanilla (empty desired set) removes all WT-Wingman-managed paths
        assert_eq!(ledger.stale_entries(&BTreeSet::new()).len(), 2);
    }

    #[test]
    fn app_settings_projection_and_library_pruning() {
        let dir = TempDir::new().unwrap();
        let paths = DataPaths::from_root(dir.path().join("WT-Wingman-Data"));
        let mut store = ConfigStore::open(paths.clone()).unwrap();

        let ps_id = store
            .syncable
            .create_playset("混合播放集")
            .unwrap()
            .id
            .clone();

        // Register all 6 mod types with only real extractable metadata
        store.library.upsert_skin(SkinRecord {
            id: "skin-1".into(),
            display_name: "安洁丽娜J35".into(),
            stored_path: paths.skins_dir().join("skin-1"),
            byte_size: 42_000,
            imported_at: 1_700_000_000,
            deploy_folder_name: None,
            vehicle_ids: vec!["j_35d".into()],
            blk_files: vec!["j_35d.blk".into()],
            missing_textures: vec![],
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
            dds_summary: None,
        });
        store.library.upsert_sound(SoundModRecord {
            id: "snd-1".into(),
            display_name: "PLA风格语音包".into(),
            stored_path: paths.sounds_dir().join("snd-1"),
            byte_size: 120_000,
            imported_at: 1_700_000_000,
            bank_files: vec!["_crew_dialogs_ground_zh.bank".into()],
            domain_tags: vec![SoundDomainTag::Crew],
            verified_game_version: None,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
            fmod_format_version: None,
            locales: vec![],
            has_masterbank: false,
        });
        store.library.upsert_sight(SightRecord {
            id: "sight-1".into(),
            display_name: "松松的瞄具".into(),
            stored_path: paths.sights_dir().join("sight-1"),
            byte_size: 8_000,
            imported_at: 1_700_000_000,
            blk_files: vec!["universal.blk".into()],
            scope: SightScope::AllTanks,
            has_usersights_structure: false,
            selected_targets: None,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
        });
        store.library.upsert_loc(LocModRecord {
            id: "loc-1".into(),
            display_name: "新改进汉化".into(),
            stored_path: paths.loc_overlays_dir().join("loc-1.json"),
            byte_size: 200_000,
            imported_at: 1_700_000_000,
            paradigm: LocParadigm::ModularBlkOverlay,
            target_csv_files: vec!["units.csv".into()],
            entry_count: 1000,
            modular_blk_files: vec!["NewZh/NewZh_units.csv".into()],
            pack_json_name: None,
            pack_json_kind: None,
        });
        store.library.upsert_hangar(HangarRecord {
            id: "hangar-1".into(),
            display_name: "Testsite".into(),
            stored_path: paths.hangars_dir().join("hangar-1"),
            byte_size: 30_000,
            imported_at: 1_700_000_000,
            entry_blk: "testsite_hangar.blk".into(),
            mission_blk: Some("testsite_hangar_mission.blk".into()),
            has_custom_content: false,
            file_count: 2,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
        });
        store.library.upsert_hangar(HangarRecord {
            id: "hangar-2".into(),
            display_name: "Block Island".into(),
            stored_path: paths.hangars_dir().join("hangar-2"),
            byte_size: 50_000,
            imported_at: 1_700_000_000,
            entry_blk: "island_block_v2.blk".into(),
            mission_blk: None,
            has_custom_content: true,
            file_count: 5,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
        });
        store.library.upsert_mission(MissionRecord {
            id: "mission-1".into(),
            display_name: "NazisDownfall".into(),
            stored_path: paths.missions_dir().join("mission-1"),
            byte_size: 10_000,
            imported_at: 1_700_000_000,
            mission_blks: vec!["NazisDownfall.blk".into()],
            has_loc_csv: true,
            has_custom_content: false,
            file_count: 4,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
        });
        assert_eq!(store.library.total_byte_size(), 460_000);

        {
            let ps = store.syncable.get_playset_mut(&ps_id).unwrap();
            ps.toggle_mod(ModKind::Skin, "skin-1", true);
            ps.set_skin_enabled("skin-missing", true);
            ps.toggle_mod(ModKind::Sound, "snd-1", true);
            ps.toggle_mod(ModKind::Sight, "sight-1", true);
            ps.toggle_mod(ModKind::Localization, "loc-1", true);
            // Mutually exclusive hangar toggling
            ps.toggle_mod(ModKind::Hangar, "hangar-1", true);
            assert_eq!(ps.enabled_hangar.as_deref(), Some("hangar-1"));
            ps.toggle_mod(ModKind::Hangar, "hangar-2", true);
            assert_eq!(ps.enabled_hangar.as_deref(), Some("hangar-2"));
            ps.toggle_mod(ModKind::Hangar, "hangar-1", false);
            assert_eq!(ps.enabled_hangar.as_deref(), Some("hangar-2"));
            ps.toggle_mod(ModKind::Hangar, "hangar-missing", true);
            // Multi-select missions
            ps.toggle_mod(ModKind::Mission, "mission-1", true);
            ps.toggle_mod(ModKind::Mission, "mission-missing", true);
        }

        // Prune removes stale references while preserving valid ones
        store.prune_playsets_against_library();
        let pruned_ps = store.syncable.get_playset(&ps_id).unwrap();
        assert_eq!(pruned_ps.enabled_skins, vec!["skin-1"]);
        assert_eq!(pruned_ps.enabled_hangar, None);
        assert_eq!(pruned_ps.enabled_missions, vec!["mission-1"]);
        assert_eq!(pruned_ps.total_enabled_mods(), 5);

        store.syncable.get_playset_mut(&ps_id).unwrap().toggle_mod(
            ModKind::Hangar,
            "hangar-2",
            true,
        );
        assert_eq!(
            store
                .syncable
                .get_playset(&ps_id)
                .unwrap()
                .total_enabled_mods(),
            6
        );

        // AppSettings projection roundtrip
        let mut settings = store.app_settings();
        assert_eq!(settings.theme_mode, ThemeMode::System);
        assert_eq!(settings.theme_seed, DEFAULT_THEME_SEED);
        settings.language = Language::EnUs;
        settings.deploy_strategy = DeployStrategy::AlwaysCopy;
        settings.theme_mode = ThemeMode::Dark;
        settings.theme_seed = 0xFF1E_88E5;
        settings.active_playset_id = Some(ps_id.clone());
        settings.backup_dir = dir.path().join("CustomData");
        store.apply_app_settings(settings.clone()).unwrap();
        assert_eq!(store.app_settings(), settings);
        assert!(!store.syncable.is_vanilla());
    }

    #[test]
    fn backwards_compatible_settings_toml_and_ledger_json_deserialization() {
        // Legacy settings.toml without theme_mode / theme_seed must deserialize with defaults.
        let legacy_toml = r#"
schema_version = 1
language = "zh-CN"
deploy_strategy = "AutoHardlink"
playsets = []
"#;
        let parsed: SyncableConfig = toml::from_str(legacy_toml).unwrap();
        assert_eq!(parsed.theme_mode, ThemeMode::System);
        assert_eq!(parsed.theme_seed, DEFAULT_THEME_SEED);

        // Snake-case theme_mode serialization roundtrip.
        let dark = SyncableConfig {
            theme_mode: ThemeMode::Dark,
            theme_seed: 0xFF33_6699,
            ..Default::default()
        };
        let encoded = toml::to_string_pretty(&dark).unwrap();
        assert!(encoded.contains("theme_mode = \"dark\""));
        let decoded: SyncableConfig = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.theme_mode, ThemeMode::Dark);
        assert_eq!(decoded.theme_seed, 0xFF33_6699);

        // Legacy ledger.json without source_path / source_mtime_secs / managed_loc_mod_ids.
        let legacy_ledger = r#"{
            "schema_version": 1,
            "game_dir": "F:\\War Thunder",
            "active_playset_id": "ps-1",
            "entries": [{
                "relative_path": "sound/mod/crew.bank",
                "surface": "sound_mod",
                "mod_id": "snd-1",
                "method": "copy",
                "byte_size": 1024,
                "deployed_at": 1700000000,
                "is_dir": false
            }],
            "managed_blk_entries": []
        }"#;
        let ledger: DeploymentLedger = serde_json::from_str(legacy_ledger).unwrap();
        assert_eq!(ledger.entries.len(), 1);
        assert_eq!(ledger.entries[0].source_path, None);
        assert_eq!(ledger.entries[0].source_mtime_secs, None);
        assert!(ledger.managed_loc_mod_ids.is_empty());
        assert_eq!(ledger.loc_overrides_fingerprint, None);
    }

    #[test]
    fn preview_paths_validation_metadata_backcompat_and_duplicate_playset() {
        let dir = TempDir::new().unwrap();
        let paths = DataPaths::from_root(dir.path().join("WT-Wingman-Data"));
        paths.ensure_dirs().unwrap();
        assert!(paths.previews_dir().is_dir());

        // Safe relative preview path resolves inside previews_dir
        let ok_path = paths.preview_file("skins/skin-1.webp").unwrap();
        assert_eq!(
            ok_path,
            paths.previews_dir().join("skins").join("skin-1.webp")
        );

        // Path traversal & absolute paths are rejected
        assert!(matches!(
            paths.preview_file("../escape.webp"),
            Err(ConfigError::UnsafeRelativePath(_))
        ));
        assert!(matches!(
            paths.preview_file("skins/../../escape.webp"),
            Err(ConfigError::UnsafeRelativePath(_))
        ));
        assert!(matches!(
            paths.preview_file(r"C:\Windows\evil.png"),
            Err(ConfigError::UnsafeRelativePath(_))
        ));
        assert!(matches!(
            paths.preview_file(""),
            Err(ConfigError::UnsafeRelativePath(_))
        ));

        // Legacy library.json without preview/favorite/tags/source_url deserializes cleanly
        let legacy_lib_json = r#"{
            "schema_version": 1,
            "skins": [{
                "id": "skin-old",
                "display_name": "Old Skin",
                "stored_path": "library/skins/skin-old",
                "byte_size": 100,
                "imported_at": 1700000000
            }],
            "sounds": [{
                "id": "snd-old",
                "display_name": "Old Sound",
                "stored_path": "library/sounds/snd-old",
                "byte_size": 200,
                "imported_at": 1700000000
            }],
            "sights": [{
                "id": "sight-old",
                "display_name": "Old Sight",
                "stored_path": "library/sights/sight-old",
                "byte_size": 50,
                "imported_at": 1700000000,
                "scope": { "kind": "all_tanks" }
            }],
            "hangars": [{
                "id": "hangar-old",
                "display_name": "Old Hangar",
                "stored_path": "library/hangars/hangar-old",
                "byte_size": 300,
                "imported_at": 1700000000,
                "entry_blk": "old.blk"
            }],
            "missions": [{
                "id": "mission-old",
                "display_name": "Old Mission",
                "stored_path": "library/missions/mission-old",
                "byte_size": 400,
                "imported_at": 1700000000
            }]
        }"#;
        let parsed: ModLibrary = serde_json::from_str(legacy_lib_json).unwrap();
        assert_eq!(parsed.skins[0].preview_image, None);
        assert_eq!(parsed.skins[0].preview_dimensions, None);
        assert!(!parsed.skins[0].favorite);
        assert!(parsed.skins[0].tags.is_empty());
        assert_eq!(parsed.skins[0].source_url, None);
        assert_eq!(parsed.skins[0].dds_summary, None);
        assert!(!parsed.sounds[0].favorite);
        assert!(!parsed.sights[0].favorite);
        assert!(!parsed.hangars[0].favorite);
        assert!(!parsed.missions[0].favorite);

        // Default optional fields are omitted when serializing
        let serialized = serde_json::to_string(&parsed).unwrap();
        assert!(!serialized.contains("\"preview_image\""));
        assert!(!serialized.contains("\"preview_dimensions\""));
        assert!(!serialized.contains("\"favorite\""));
        assert!(!serialized.contains("\"tags\""));
        assert!(!serialized.contains("\"source_url\""));
        assert!(!serialized.contains("\"dds_summary\""));

        // Tag & URL normalization helpers
        assert_eq!(
            normalize_mod_tags(vec![
                "  Anime ".into(),
                "".into(),
                "anime".into(),
                "8K".into(),
                " 8k ".into(),
            ]),
            vec!["Anime", "8K"]
        );
        assert_eq!(
            normalize_source_url(Some("  https://live.warthunder.com/post/123/en/ ".into()))
                .unwrap(),
            Some("https://live.warthunder.com/post/123/en/".into())
        );
        assert_eq!(normalize_source_url(Some("   ".into())).unwrap(), None);
        assert!(matches!(
            normalize_source_url(Some("ftp://example.com/file".into())),
            Err(ConfigError::InvalidSourceUrl(_))
        ));
        assert!(matches!(
            normalize_source_url(Some("javascript:alert(1)".into())),
            Err(ConfigError::InvalidSourceUrl(_))
        ));

        // duplicate_playset clones all fields into a new unique ID
        let mut cfg = SyncableConfig::default();
        let src_id = cfg.create_playset("Base").unwrap().id.clone();
        {
            let ps = cfg.get_playset_mut(&src_id).unwrap();
            ps.set_skin_enabled("skin-1", true);
            ps.set_sound_enabled("snd-1", true);
            ps.set_sound_bank_disabled("snd-1", "crew.bank", true);
            ps.set_hangar_enabled("hangar-1", true);
            ps.set_mission_enabled("mission-1", true);
        }
        let dup = cfg.duplicate_playset(&src_id, "Base Copy").unwrap();
        assert_ne!(dup.id, src_id);
        assert_eq!(dup.name, "Base Copy");
        assert_eq!(dup.enabled_skins, vec!["skin-1"]);
        assert_eq!(dup.enabled_sounds, vec!["snd-1"]);
        assert!(dup.is_sound_bank_disabled("snd-1", "crew.bank"));
        assert_eq!(dup.enabled_hangar.as_deref(), Some("hangar-1"));
        assert_eq!(dup.enabled_missions, vec!["mission-1"]);
    }

    #[test]
    fn atomic_backup_hardlink_isolation_compact_ledger_and_new_fields() {
        let dir = TempDir::new().unwrap();
        let paths = DataPaths::from_root(dir.path().join("WT-Wingman-Data"));
        paths.ensure_dirs().unwrap();

        // 1. atomic_write_with_backup keeps .bak pointing to a distinct intact inode.
        let target = dir.path().join("state.json");
        let bak = atomic::backup_path_for(&target);
        atomic_write_with_backup(&target, br#"{"v":1}"#).unwrap();
        assert!(!bak.exists());

        atomic_write_with_backup(&target, br#"{"v":2}"#).unwrap();
        assert_eq!(fs::read(&target).unwrap(), br#"{"v":2}"#);
        assert_eq!(fs::read(&bak).unwrap(), br#"{"v":1}"#);

        atomic_write_with_backup(&target, br#"{"v":3}"#).unwrap();
        assert_eq!(fs::read(&target).unwrap(), br#"{"v":3}"#);
        assert_eq!(fs::read(&bak).unwrap(), br#"{"v":2}"#);

        // Overwriting primary in-place must NEVER mutate .bak.
        fs::write(&target, b"CORRUPTED_PRIMARY").unwrap();
        assert_eq!(fs::read(&bak).unwrap(), br#"{"v":2}"#);

        let (recovered, notice): (serde_json::Value, _) = load_with_recovery(
            &target,
            |b| serde_json::from_slice(b).map_err(|e| e.to_string()),
            || serde_json::json!({"v": 0}),
        )
        .unwrap();
        assert_eq!(recovered["v"], 2);
        assert!(matches!(
            notice,
            Some(StoreNotice::RecoveredFromBackup { .. })
        ));

        // 2. Compact ledger JSON, DeployMethod::Symlink, managed_path_set, normalize_ledger_key,
        //    and loc_overrides_fingerprint roundtrip & clear().
        let mut store = ConfigStore::open(paths.clone()).unwrap();
        store.ledger.loc_overrides_fingerprint = Some("fp-abc-123".into());
        store
            .ledger
            .record_entry(DeployedEntry {
                relative_path: PathBuf::from(r"sound\mod\Crew.bank"),
                surface: ManagedSurface::SoundMod,
                mod_id: "snd-1".into(),
                method: DeployMethod::Symlink,
                byte_size: 4096,
                deployed_at: 1_700_000_001,
                is_dir: false,
                source_path: None,
                source_mtime_secs: None,
            })
            .unwrap();
        store
            .ledger
            .record_entry(DeployedEntry {
                relative_path: PathBuf::from("UserSkins/My_Skin"),
                surface: ManagedSurface::UserSkins,
                mod_id: "skin-1".into(),
                method: DeployMethod::Junction,
                byte_size: 8192,
                deployed_at: 1_700_000_002,
                is_dir: true,
                source_path: None,
                source_mtime_secs: None,
            })
            .unwrap();

        let managed = store.ledger.managed_path_set();
        assert_eq!(managed.len(), 2);
        assert!(managed.contains(&normalize_ledger_key(Path::new("SOUND/MOD/CREW.BANK"))));
        assert!(managed.contains(&normalize_ledger_key(Path::new(r"userskins\my_skin"))));
        assert!(!managed.contains(&normalize_ledger_key(Path::new("userskins/other"))));

        store.save_ledger().unwrap();
        let raw_ledger = fs::read_to_string(paths.ledger_file()).unwrap();
        assert!(
            !raw_ledger.contains('\n'),
            "ledger.json must be compact single-line JSON"
        );
        assert!(raw_ledger.contains(r#""method":"symlink""#));
        assert!(raw_ledger.contains(r#""loc_overrides_fingerprint":"fp-abc-123""#));

        let reopened = ConfigStore::open(paths.clone()).unwrap();
        assert_eq!(reopened.ledger.entries.len(), 2);
        assert_eq!(reopened.ledger.entries[0].method, DeployMethod::Symlink);
        assert_eq!(
            reopened.ledger.loc_overrides_fingerprint.as_deref(),
            Some("fp-abc-123")
        );

        store.ledger.clear();
        assert_eq!(store.ledger.loc_overrides_fingerprint, None);
        assert!(store.ledger.entries.is_empty());
        let empty_ledger_json = serde_json::to_string(&store.ledger).unwrap();
        assert!(!empty_ledger_json.contains("loc_overrides_fingerprint"));

        // 3. SkinRecord::dds_summary serde backcompat + omission when None.
        let mut skin = SkinRecord {
            id: "skin-dds".into(),
            display_name: "DDS Skin".into(),
            stored_path: paths.skins_dir().join("skin-dds"),
            byte_size: 1024,
            imported_at: 1_700_000_000,
            deploy_folder_name: None,
            vehicle_ids: vec!["f_16c".into()],
            blk_files: vec!["f_16c.blk".into()],
            missing_textures: vec![],
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
            dds_summary: None,
        };
        let encoded_none = serde_json::to_string(&skin).unwrap();
        assert!(!encoded_none.contains("dds_summary"));

        skin.dds_summary = Some("4K BC7".into());
        let encoded_some = serde_json::to_string(&skin).unwrap();
        assert!(encoded_some.contains(r#""dds_summary":"4K BC7""#));
        let decoded_skin: SkinRecord = serde_json::from_str(&encoded_some).unwrap();
        assert_eq!(decoded_skin.dds_summary.as_deref(), Some("4K BC7"));

        // 4. LibraryLookup O(1) index across all 6 mod categories.
        let mut library = ModLibrary::default();
        library.upsert_skin(skin.clone());
        library.upsert_sound(SoundModRecord {
            id: "snd-idx".into(),
            display_name: "Sound".into(),
            stored_path: paths.sounds_dir().join("snd-idx"),
            byte_size: 10,
            imported_at: 1,
            bank_files: vec![],
            domain_tags: vec![],
            verified_game_version: None,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
            fmod_format_version: None,
            locales: vec![],
            has_masterbank: false,
        });
        library.upsert_sight(SightRecord {
            id: "sight-idx".into(),
            display_name: "Sight".into(),
            stored_path: paths.sights_dir().join("sight-idx"),
            byte_size: 10,
            imported_at: 1,
            blk_files: vec![],
            scope: SightScope::AllTanks,
            has_usersights_structure: false,
            selected_targets: None,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
        });
        library.upsert_loc(LocModRecord {
            id: "loc-idx".into(),
            display_name: "Loc".into(),
            stored_path: paths.loc_overlays_dir().join("loc-idx"),
            byte_size: 10,
            imported_at: 1,
            paradigm: LocParadigm::CustomOverlay,
            target_csv_files: vec![],
            entry_count: 5,
            modular_blk_files: vec![],
            pack_json_name: None,
            pack_json_kind: None,
        });
        library.upsert_hangar(HangarRecord {
            id: "hangar-idx".into(),
            display_name: "Hangar".into(),
            stored_path: paths.hangars_dir().join("hangar-idx"),
            byte_size: 10,
            imported_at: 1,
            entry_blk: "h.blk".into(),
            mission_blk: None,
            has_custom_content: false,
            file_count: 1,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
        });
        library.upsert_mission(MissionRecord {
            id: "mission-idx".into(),
            display_name: "Mission".into(),
            stored_path: paths.missions_dir().join("mission-idx"),
            byte_size: 10,
            imported_at: 1,
            mission_blks: vec![],
            has_loc_csv: false,
            has_custom_content: false,
            file_count: 1,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
        });

        let idx = library.lookup();
        assert_eq!(idx.get_skin("skin-dds"), Some(&skin));
        assert!(idx.get_skin("missing").is_none());
        assert_eq!(idx.get_sound("snd-idx").unwrap().display_name, "Sound");
        assert_eq!(idx.get_sight("sight-idx").unwrap().display_name, "Sight");
        assert_eq!(idx.get_loc("loc-idx").unwrap().display_name, "Loc");
        assert_eq!(idx.get_hangar("hangar-idx").unwrap().display_name, "Hangar");
        assert_eq!(
            idx.get_mission("mission-idx").unwrap().display_name,
            "Mission"
        );
        assert!(idx.contains(ModKind::Skin, "skin-dds"));
        assert!(idx.contains(ModKind::Sound, "snd-idx"));
        assert!(idx.contains(ModKind::Sight, "sight-idx"));
        assert!(idx.contains(ModKind::Localization, "loc-idx"));
        assert!(idx.contains(ModKind::Hangar, "hangar-idx"));
        assert!(idx.contains(ModKind::Mission, "mission-idx"));
        assert!(!idx.contains(ModKind::Skin, "snd-idx"));
    }

    #[test]
    fn sound_disable_preserves_disabled_banks_and_new_config_fields_roundtrip() {
        // 1. Disabling and re-enabling a sound mod must preserve per-bank customizations.
        let mut ps = Playset::new("ps-snd", "Audio");
        ps.set_sound_enabled("snd-1", true);
        ps.set_sound_bank_disabled("snd-1", "tanks_weapons.bank", true);
        assert!(ps.is_sound_bank_disabled("snd-1", "tanks_weapons.bank"));

        ps.set_sound_enabled("snd-1", false);
        assert!(!ps.is_mod_enabled(ModKind::Sound, "snd-1"));
        assert!(
            ps.is_sound_bank_disabled("snd-1", "tanks_weapons.bank"),
            "disabling a sound mod must preserve disabled_sound_banks"
        );

        ps.set_sound_enabled("snd-1", true);
        assert!(ps.is_sound_bank_disabled("snd-1", "tanks_weapons.bank"));

        // 2. LocalMachineConfig.user_sights_dir_override and DeploymentLedger.hangar_blk_managed
        // round-trip cleanly and default safely for legacy configs.
        let dir = TempDir::new().unwrap();
        let paths = DataPaths::from_root(dir.path().join("data"));
        paths.ensure_dirs().unwrap();

        let mut store = ConfigStore::open(paths.clone()).unwrap();
        let custom_sights = PathBuf::from(
            r"C:\Users\Pilot\Documents\My Games\WarThunder\Saves\12345\production\UserSights",
        );
        store.local.user_sights_dir_override = Some(custom_sights.clone());
        store.ledger.hangar_blk_managed = true;
        store.save_all().unwrap();

        let reopened = ConfigStore::open(paths).unwrap();
        assert_eq!(
            reopened.local.user_sights_dir_override.as_deref(),
            Some(custom_sights.as_path())
        );
        assert!(reopened.ledger.hangar_blk_managed);

        let mut cleared = reopened.ledger.clone();
        cleared.clear();
        assert!(!cleared.hangar_blk_managed);
    }
}
