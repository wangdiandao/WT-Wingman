use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use encoding_rs::GB18030;
use tempfile::TempDir;
use wingman_config::{
    DataPaths, DeployMethod, DeployStrategy, DeploymentLedger, HangarRecord, LocModRecord,
    LocParadigm, ManagedSurface, MissionRecord, ModLibrary, Playset, SightRecord, SightScope,
    SkinRecord, SoundDomainTag, SoundModRecord,
};
use wingman_game::GamePaths;
use wingman_loc::{LocSourceKind, LocSourceRecord, LocWorkspace};
use wingman_mods::{
    ArchiveFormat, DuplicateMatchReason, ExtractBudget, ImportOptions, ImportedMod, ModKind,
    ModsError, ReconcileOptions, RejectedReason, SecurityViolation, SniffOutcome, SniffWarning,
    SurfaceMask, VariantMetadata, classify_bank_domain, compute_sound_conflicts,
    detect_source_format, extract_loc_pack_for_diff_from_extracted, extract_source,
    fix_skin_extension_mismatches, import_from_extracted, import_from_path,
    populate_existing_matches, reconcile_playset, sanitize_archive_path,
    scan_and_adopt_user_sights, scan_and_adopt_user_skins, sniff_path, sniff_path_staged,
    sniff_path_with_budget,
};
use wingman_sys::{MockProcessChecker, is_directory_junction};
use zip::write::SimpleFileOptions;

fn create_zip(path: &std::path::Path, entries: &[(&[u8], &[u8], Option<u32>)]) {
    let file = File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    for &(name_bytes, data, unix_mode) in entries {
        let mut opts = SimpleFileOptions::default();
        if let Some(mode) = unix_mode {
            opts = opts.unix_permissions(mode);
        }
        // Write UTF-8 name when valid, or fallback helper for raw bytes below.
        let name = std::str::from_utf8(name_bytes).unwrap();
        writer.start_file(name, opts).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn path_sanitizer_blocks_traversal_absolute_drive_and_reserved_names() {
    assert!(matches!(
        sanitize_archive_path("../evil.blk"),
        Err(SecurityViolation::PathTraversal(_))
    ));
    assert!(matches!(
        sanitize_archive_path("a/b/../../evil.blk"),
        Err(SecurityViolation::PathTraversal(_))
    ));
    assert!(matches!(
        sanitize_archive_path("/etc/passwd"),
        Err(SecurityViolation::PathTraversal(_))
    ));
    assert!(matches!(
        sanitize_archive_path(r"C:\Windows\System32\cmd.exe"),
        Err(SecurityViolation::PathTraversal(_))
    ));
    assert!(matches!(
        sanitize_archive_path("folder/CON.txt"),
        Err(SecurityViolation::ReservedWindowsName(_))
    ));
    assert!(matches!(
        sanitize_archive_path("NUL"),
        Err(SecurityViolation::ReservedWindowsName(_))
    ));
    assert!(matches!(
        sanitize_archive_path("dir/com1.blk"),
        Err(SecurityViolation::ReservedWindowsName(_))
    ));
    assert!(matches!(
        sanitize_archive_path("LPT9.dds"),
        Err(SecurityViolation::ReservedWindowsName(_))
    ));

    // Junk paths are silently skipped (`Ok(None)`).
    assert_eq!(sanitize_archive_path("__MACOSX/._skin.blk").unwrap(), None);
    assert_eq!(sanitize_archive_path("folder/.DS_Store").unwrap(), None);
    assert_eq!(sanitize_archive_path("desktop.ini").unwrap(), None);

    // Valid relative paths pass cleanly.
    let (norm, rel) = sanitize_archive_path(r"UserSights\all_tanks\my_sight.blk")
        .unwrap()
        .unwrap();
    assert_eq!(norm, "UserSights/all_tanks/my_sight.blk");
    assert_eq!(rel, PathBuf::from("UserSights/all_tanks/my_sight.blk"));
}

#[test]
fn zip_symlink_escape_and_budget_limits_are_blocked() {
    let dir = TempDir::new().unwrap();

    // 1. Symlink inside ZIP (real ZIP symlink entry via add_symlink)
    let symlink_zip = dir.path().join("symlink.zip");
    {
        let file = File::create(&symlink_zip).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .add_symlink("evil_link", "/etc/passwd", SimpleFileOptions::default())
            .unwrap();
        writer.finish().unwrap();
    }
    let err = extract_source(&symlink_zip, ExtractBudget::default()).unwrap_err();
    assert!(matches!(
        err,
        ModsError::SecurityViolation(SecurityViolation::SymlinkEscape(_))
    ));

    // 2. Zip bomb byte budget guard
    let bomb_zip = dir.path().join("bomb.zip");
    let big_payload = vec![b'A'; 100_000];
    create_zip(&bomb_zip, &[(b"payload.blk", &big_payload, None)]);
    let tiny_budget = ExtractBudget {
        max_files: 100,
        max_total_bytes: 1024,
        max_nested_depth: 1,
    };
    let err = sniff_path_with_budget(&bomb_zip, tiny_budget).unwrap_err();
    assert!(matches!(
        err,
        ModsError::SecurityViolation(SecurityViolation::ByteBudgetExceeded { .. })
    ));

    // 3. File count limit guard
    let many_zip = dir.path().join("many.zip");
    create_zip(
        &many_zip,
        &[
            (b"a.blk", b"x:i=1", None),
            (b"b.blk", b"x:i=2", None),
            (b"c.blk", b"x:i=3", None),
        ],
    );
    let count_budget = ExtractBudget {
        max_files: 2,
        max_total_bytes: 1024 * 1024,
        max_nested_depth: 1,
    };
    let err = sniff_path_with_budget(&many_zip, count_budget).unwrap_err();
    assert!(matches!(
        err,
        ModsError::SecurityViolation(SecurityViolation::FileCountLimitExceeded { .. })
    ));
}

#[test]
fn executables_are_never_extracted_and_mixed_archive_warns() {
    let dir = TempDir::new().unwrap();

    // Executable-only archive -> Rejected(ExecutableOnly)
    let exe_only = dir.path().join("only_exe.zip");
    create_zip(
        &exe_only,
        &[
            (b"installer.exe", b"MZfake", None),
            (b"run.bat", b"echo hi", None),
        ],
    );
    let res = sniff_path(&exe_only).unwrap();
    assert!(matches!(
        res.outcome,
        SniffOutcome::Rejected(RejectedReason::ExecutableOnly { ref executables })
            if executables.len() == 2
    ));

    // Mixed valid sound mod + executable -> executable stripped (never extracted!), warning emitted
    let mixed = dir.path().join("mixed.zip");
    create_zip(
        &mixed,
        &[
            (b"aircraft_gui.bank", b"RIFFfakebank", None),
            (b"click_me.exe", b"MZevil", None),
        ],
    );
    let extracted = extract_source(&mixed, ExtractBudget::default()).unwrap();
    assert!(!extracted.root_dir.join("click_me.exe").exists());
    assert!(extracted.root_dir.join("aircraft_gui.bank").is_file());
    assert_eq!(extracted.stripped_executables, vec!["click_me.exe"]);

    let sniffed = sniff_path(&mixed).unwrap();
    assert!(matches!(
        sniffed.outcome,
        SniffOutcome::Ready {
            kind: ModKind::Sound,
            ..
        }
    ));
    assert!(sniffed.warnings.iter().any(|w| matches!(
        w,
        SniffWarning::StrippedExecutables { files } if files == &vec!["click_me.exe".to_string()]
    )));
}

#[test]
fn magic_bytes_detection_and_7z_and_single_file_and_raw_dir() {
    let dir = TempDir::new().unwrap();

    // 1. Magic bytes override wrong extension (ZIP renamed to `.dat`)
    let disguised = dir.path().join("renamed_archive.dat");
    create_zip(&disguised, &[(b"aircraft_gui.bank", b"BANKDATA", None)]);
    assert_eq!(
        detect_source_format(&disguised).unwrap(),
        ArchiveFormat::Zip
    );
    let res = sniff_path(&disguised).unwrap();
    assert!(matches!(
        res.outcome,
        SniffOutcome::Ready {
            kind: ModKind::Sound,
            ..
        }
    ));

    // 2. Real `.7z` archive built via sevenz-rust2
    let src_7z_dir = dir.path().join("src_7z");
    fs::create_dir_all(src_7z_dir.join("UserSights/all_tanks")).unwrap();
    fs::write(
        src_7z_dir.join("UserSights/all_tanks/test_7z.blk"),
        "crosshairHorVertSize:p2=3,2\nmatchExpClass {\n  exp_tank:b=yes\n}\n",
    )
    .unwrap();
    let archive_7z = dir.path().join("my_sight.7z");
    sevenz_rust2::compress_to_path(&src_7z_dir, &archive_7z).unwrap();

    assert_eq!(
        detect_source_format(&archive_7z).unwrap(),
        ArchiveFormat::SevenZip
    );
    let res_7z = sniff_path(&archive_7z).unwrap();
    assert!(matches!(
        res_7z.outcome,
        SniffOutcome::Ready {
            kind: ModKind::Sight,
            ..
        }
    ));

    // 3. Single `.blk` file ingestion
    let single_blk = dir.path().join("bare_sight.blk");
    fs::write(
        &single_blk,
        "crosshairHorVertSize:p2=3,2\nthousandth:t=\"ussr\"\n",
    )
    .unwrap();
    let res_blk = sniff_path(&single_blk).unwrap();
    assert_eq!(res_blk.format, ArchiveFormat::SingleFile);
    assert!(matches!(
        res_blk.outcome,
        SniffOutcome::Ready {
            kind: ModKind::Sight,
            ..
        }
    ));
    assert!(
        res_blk
            .warnings
            .iter()
            .any(|w| matches!(w, SniffWarning::SightMissingMatchExpClass { .. }))
    );

    // 4. Raw directory with skin missing a referenced texture
    let skin_dir = dir.path().join("raw_skin");
    fs::create_dir_all(&skin_dir).unwrap();
    fs::write(
        skin_dir.join("j_35d.blk"),
        "name:t=\"user\"\nreplace_tex{\n  from:t=\"j_35_c*\"\n  to:t=\"j_35_c.dds\"\n}\nreplace_tex{\n  from:t=\"j_35_n*\"\n  to:t=\"missing_normal.dds\"\n}\n",
    )
    .unwrap();
    fs::write(skin_dir.join("j_35_c.dds"), b"DDS ").unwrap();

    let res_skin = sniff_path(&skin_dir).unwrap();
    assert_eq!(res_skin.format, ArchiveFormat::Directory);
    if let SniffOutcome::Ready {
        kind: ModKind::Skin,
        variants,
        ..
    } = res_skin.outcome
    {
        assert_eq!(variants.len(), 1);
        if let VariantMetadata::Skin {
            missing_textures,
            vehicle_ids,
            ..
        } = &variants[0].metadata
        {
            assert_eq!(vehicle_ids, &vec!["j_35d".to_string()]);
            assert_eq!(missing_textures, &vec!["missing_normal.dds".to_string()]);
        } else {
            panic!("expected skin metadata");
        }
    } else {
        panic!("expected ready skin");
    }
}

#[test]
fn gb18030_non_utf8_zip_filenames_decode_cleanly() {
    let dir = TempDir::new().unwrap();
    let zip_path = dir.path().join("gbk_names.zip");

    // Craft a minimal valid ZIP (store method, bit 11 = 0) with raw GB18030 Chinese entry name.
    let (gbk_name, _, _) = GB18030.encode("语音包测试/_crew_dialogs_ground_zh.bank");
    let content = b"BANKDATA";
    let zip_bytes = build_raw_stored_zip(&gbk_name, content);
    fs::write(&zip_path, zip_bytes).unwrap();

    let extracted = extract_source(&zip_path, ExtractBudget::default()).unwrap();
    assert_eq!(extracted.files.len(), 1);
    assert_eq!(
        extracted.files[0].relative_path,
        "语音包测试/_crew_dialogs_ground_zh.bank"
    );
}

#[test]
fn sound_domain_classification_and_conflict_resolution_and_process_guard() {
    assert_eq!(
        classify_bank_domain("_crew_dialogs_ground_zh.assets.bank"),
        SoundDomainTag::Crew
    );
    assert_eq!(
        classify_bank_domain("aircraft_gui.bank"),
        SoundDomainTag::Ui
    );
    assert_eq!(
        classify_bank_domain("tanks_weapons.bank"),
        SoundDomainTag::Weapons
    );
    assert_eq!(
        classify_bank_domain("aircraft_engines.bank"),
        SoundDomainTag::Engines
    );
    assert_eq!(classify_bank_domain("music.bank"), SoundDomainTag::Music);

    let mut lib = ModLibrary::default();
    lib.upsert_sound(SoundModRecord {
        id: "snd-a".into(),
        display_name: "Pack A".into(),
        stored_path: PathBuf::from("/lib/snd-a"),
        byte_size: 100,
        imported_at: 1,
        bank_files: vec!["aircraft_gui.bank".into(), "music.bank".into()],
        domain_tags: vec![SoundDomainTag::Ui, SoundDomainTag::Music],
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
    lib.upsert_sound(SoundModRecord {
        id: "snd-b".into(),
        display_name: "Pack B".into(),
        stored_path: PathBuf::from("/lib/snd-b"),
        byte_size: 100,
        imported_at: 2,
        bank_files: vec![
            "aircraft_gui.bank".into(),
            "_crew_dialogs_ground_zh.bank".into(),
        ],
        domain_tags: vec![SoundDomainTag::Ui, SoundDomainTag::Crew],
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

    let graph = compute_sound_conflicts(&["snd-a".into(), "snd-b".into()], &lib, &BTreeMap::new());
    assert_eq!(graph.conflicts.len(), 1);
    assert_eq!(graph.conflicts[0].bank_name, "aircraft_gui.bank");
    assert_eq!(graph.conflicts[0].winner_mod_id, "snd-a");
    assert_eq!(graph.conflicts[0].overridden_mod_ids, vec!["snd-b"]);
    assert_eq!(graph.effective_banks.len(), 3);

    // Disable `aircraft_gui.bank` in snd-a -> conflict disappears & snd-b wins it!
    let mut disabled = BTreeMap::new();
    disabled.insert("snd-a".into(), vec!["aircraft_gui.bank".into()]);
    let graph2 = compute_sound_conflicts(&["snd-a".into(), "snd-b".into()], &lib, &disabled);
    assert!(graph2.conflicts.is_empty());
    let gui_entry = graph2
        .effective_banks
        .iter()
        .find(|e| e.bank_name == "aircraft_gui.bank")
        .unwrap();
    assert_eq!(gui_entry.winner_mod_id, "snd-b");

    // Process guard blocks reconciliation when aces.exe is running
    let tmp = TempDir::new().unwrap();
    let game_dir = tmp.path().join("WT");
    fs::create_dir_all(&game_dir).unwrap();
    fs::write(
        game_dir.join("config.blk"),
        "sound{\n  enable_mod:b=no\n}\n",
    )
    .unwrap();

    let game_paths = GamePaths::new(game_dir);
    let mut ledger = DeploymentLedger::default();
    let running_checker = MockProcessChecker::with_names(["aces.exe"]);
    let err = reconcile_playset(
        None,
        &game_paths,
        &lib,
        &mut ledger,
        &running_checker,
        &ReconcileOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, ModsError::GameRunning { .. }));
}

#[test]
fn adopt_existing_user_skins_is_non_destructive() {
    let tmp = TempDir::new().unwrap();
    let game_dir = tmp.path().join("WT");
    let player_skin = game_dir.join("UserSkins/my_f16_skin");
    fs::create_dir_all(&player_skin).unwrap();
    fs::write(
        player_skin.join("f_16c.blk"),
        "name:t=\"user\"\nreplace_tex{\n  from:t=\"f_16c_c*\"\n  to:t=\"f_16c_c.dds\"\n}\n",
    )
    .unwrap();
    fs::write(player_skin.join("f_16c_c.dds"), b"DDSFAKE").unwrap();

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let game_paths = GamePaths::new(game_dir);
    let mut library = ModLibrary::default();
    let ledger = DeploymentLedger::default();

    let adopted =
        scan_and_adopt_user_skins(&game_paths, &data_paths, &mut library, &ledger).unwrap();
    assert_eq!(adopted.len(), 1);
    assert_eq!(adopted[0].display_name, "my_f16_skin");
    assert_eq!(adopted[0].vehicle_ids, vec!["f_16c"]);
    assert!(adopted[0].stored_path.join("f_16c.blk").is_file());
    // Original player skin in UserSkins is still untouched
    assert!(player_skin.join("f_16c.blk").is_file());

    // Running again is idempotent (doesn't duplicate)
    let adopted_again =
        scan_and_adopt_user_skins(&game_paths, &data_paths, &mut library, &ledger).unwrap();
    assert!(adopted_again.is_empty());

    // Also test direct import_from_path on a playset
    let _ps = Playset::new("p1", "Test");
    let rep =
        import_from_path(&player_skin, &data_paths, &mut library, &Default::default()).unwrap();
    assert_eq!(rep.imported.len(), 1);
}

#[test]
fn diff_reconcile_keeps_unchanged_mods_and_skips_unchanged_config_and_loc() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(wt_root.join("lang")).unwrap();
    fs::write(
        wt_root.join("config.blk"),
        "sound{\n  enable_mod:b=no\n}\ndebug{\n  testLocalization:b=no\n}\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("lang/localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n}\r\n",
    )
    .unwrap();

    // Build managed library assets (Skin1, Skin2, Sound1, Loc1, and a 64-file SightPack1)
    let lib_root = tmp.path().join("library");
    let skin1_dir = lib_root.join("skins/skin1");
    let skin2_dir = lib_root.join("skins/skin2");
    let sound1_dir = lib_root.join("sounds/sound1");
    let sight1_dir = lib_root.join("sights/sight1");
    let loc1_dir = lib_root.join("loc_overlays/loc1");
    fs::create_dir_all(&skin1_dir).unwrap();
    fs::create_dir_all(&skin2_dir).unwrap();
    fs::create_dir_all(&sound1_dir).unwrap();
    fs::create_dir_all(&loc1_dir).unwrap();

    fs::write(skin1_dir.join("a.blk"), b"skin1").unwrap();
    fs::write(skin2_dir.join("b.blk"), b"skin2").unwrap();
    fs::write(sound1_dir.join("crew.bank"), b"SHARED_SOUND_BANK_BYTES").unwrap();

    // 64 structured sight files (> PARALLEL_DEPLOY_THRESHOLD = 32) to exercise parallel batch deploy!
    let mut sight_blks = Vec::new();
    for i in 0..64 {
        let tank_dir = sight1_dir.join(format!("tank_{:02}", i % 8));
        fs::create_dir_all(&tank_dir).unwrap();
        let fname = format!("sight_{i:03}.blk");
        fs::write(tank_dir.join(&fname), format!("sight_index:i={i}\n")).unwrap();
        sight_blks.push(fname);
    }

    let mut overlay =
        wingman_loc::LocOverlay::new("loc1", "Test Loc", LocParadigm::ModularBlkOverlay);
    overlay.set_entry("menu.csv", "mainmenu/ok", "Chinese", "确定");
    overlay.save_json(&loc1_dir.join("overlay.json")).unwrap();

    let mut library = ModLibrary::default();
    library.upsert_skin(SkinRecord {
        id: "skin1".into(),
        display_name: "Skin 1".into(),
        stored_path: skin1_dir.clone(),
        byte_size: 5,
        imported_at: 1,
        deploy_folder_name: None,
        vehicle_ids: vec!["a".into()],
        blk_files: vec!["a.blk".into()],
        missing_textures: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
        dds_summary: None,
    });
    library.upsert_skin(SkinRecord {
        id: "skin2".into(),
        display_name: "Skin 2".into(),
        stored_path: skin2_dir.clone(),
        byte_size: 5,
        imported_at: 2,
        deploy_folder_name: None,
        vehicle_ids: vec!["b".into()],
        blk_files: vec!["b.blk".into()],
        missing_textures: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
        dds_summary: None,
    });
    library.upsert_sound(SoundModRecord {
        id: "sound1".into(),
        display_name: "Sound 1".into(),
        stored_path: sound1_dir.clone(),
        byte_size: 23,
        imported_at: 3,
        bank_files: vec!["crew.bank".into()],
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
    library.upsert_sight(SightRecord {
        id: "sight1".into(),
        display_name: "Big Sight Pack".into(),
        stored_path: sight1_dir.clone(),
        byte_size: 1024,
        imported_at: 4,
        blk_files: sight_blks,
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
        id: "loc1".into(),
        display_name: "Loc 1".into(),
        stored_path: loc1_dir.clone(),
        byte_size: 100,
        imported_at: 5,
        paradigm: LocParadigm::ModularBlkOverlay,
        target_csv_files: vec!["menu.csv".into()],
        entry_count: 1,
        modular_blk_files: vec![],
        pack_json_name: None,
        pack_json_kind: None,
    });

    // Playset A: [Skin1, Sound1, Sight1 (64 files), Loc1]
    let mut ps_a = Playset::new("ps-a", "Playset A");
    ps_a.set_skin_enabled("skin1", true);
    ps_a.set_sound_enabled("sound1", true);
    ps_a.set_sight_enabled("sight1", true);
    ps_a.set_loc_enabled("loc1", true);

    // Playset B: [Skin2, Sound1, Sight1 (64 files), Loc1]
    let mut ps_b = Playset::new("ps-b", "Playset B");
    ps_b.set_skin_enabled("skin2", true);
    ps_b.set_sound_enabled("sound1", true);
    ps_b.set_sight_enabled("sight1", true);
    ps_b.set_loc_enabled("loc1", true);

    let game_paths = GamePaths::new(wt_root.clone());
    let mut ledger = DeploymentLedger::default();
    let idle = MockProcessChecker::idle();
    let opts = ReconcileOptions {
        strategy: DeployStrategy::AlwaysCopy,
        user_sights_dir: None,
        sync_config_blk: true,
        loc_workspaces_dir: None,
        ..ReconcileOptions::default()
    };

    // 1. Deploy Playset A from scratch
    let rep_a = reconcile_playset(
        Some(&ps_a),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &opts,
    )
    .expect("reconcile A");
    assert!(rep_a.kept_paths.is_empty());
    assert!(rep_a.removed_paths.is_empty());
    assert_eq!(rep_a.deployed_paths.len(), 1 + 1 + 64 + 1); // skin1 + crew.bank + 64 sights + loc1 csv
    assert!(rep_a.config_blk_updated);

    // Stamp old mtimes on deployed Sound1, config.blk, and localization.blk so any rewrite is detectable!
    let sound_dst = wt_root.join("sound/mod/crew.bank");
    let config_dst = wt_root.join("config.blk");
    let loc_blk_dst = wt_root.join("lang/localization.blk");
    let sentinel_time =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    for p in [&sound_dst, &config_dst, &loc_blk_dst] {
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(sentinel_time).unwrap();
    }

    // 2. Switch to Playset B: ONLY Skin1 removed & Skin2 deployed; Sound1, 64 sights, Loc1 KEPT!
    let rep_b = reconcile_playset(
        Some(&ps_b),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &opts,
    )
    .expect("reconcile B");
    assert_eq!(rep_b.removed_paths, vec![PathBuf::from("UserSkins/skin1")]);
    assert_eq!(rep_b.deployed_paths, vec![PathBuf::from("UserSkins/skin2")]);
    assert_eq!(
        rep_b.kept_paths.len(),
        1 + 64 + 1,
        "Sound1 + 64 sights + Loc1 must all be kept in place"
    );
    assert!(
        rep_b
            .kept_paths
            .contains(&PathBuf::from("sound/mod/crew.bank"))
    );
    assert!(
        !rep_b.config_blk_updated,
        "config.blk must not be rewritten when switches are unchanged"
    );

    // Verify Sound1, config.blk, and localization.blk were physically untouched (mtime preserved!)
    assert_eq!(
        fs::metadata(&sound_dst).unwrap().modified().unwrap(),
        sentinel_time,
        "Sound1 file must not be deleted or re-copied"
    );
    assert_eq!(
        fs::metadata(&config_dst).unwrap().modified().unwrap(),
        sentinel_time,
        "config.blk must not be rewritten when switches did not change"
    );
    assert_eq!(
        fs::metadata(&loc_blk_dst).unwrap().modified().unwrap(),
        sentinel_time,
        "localization.blk must not be rewritten when enabled_locs did not change"
    );
    assert!(!wt_root.join("UserSkins/skin1").exists());
    assert!(wt_root.join("UserSkins/skin2/b.blk").is_file());

    // 3. If a deployed file is externally deleted, re-reconciling self-heals ONLY that file!
    fs::remove_file(&sound_dst).unwrap();
    let rep_heal = reconcile_playset(
        Some(&ps_b),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &opts,
    )
    .expect("reconcile self-heal");
    assert_eq!(
        rep_heal.deployed_paths,
        vec![PathBuf::from("sound/mod/crew.bank")]
    );
    assert_eq!(rep_heal.kept_paths.len(), 1 + 64 + 1); // skin2 + 64 sights + loc1
    assert!(sound_dst.is_file());
    assert!(!rep_heal.config_blk_updated);
}

/// Builds a minimal stored-method ZIP with arbitrary raw filename bytes and GP flag bit 11 = 0.
fn build_raw_stored_zip(raw_name: &[u8], data: &[u8]) -> Vec<u8> {
    let crc = crc32_simple(data);
    let size = data.len() as u32;
    let name_len = raw_name.len() as u16;

    let mut out = Vec::new();
    // Local file header
    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flags (bit 11 = 0)
    out.extend_from_slice(&0u16.to_le_bytes()); // method = store
    out.extend_from_slice(&0u16.to_le_bytes()); // time
    out.extend_from_slice(&0u16.to_le_bytes()); // date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&name_len.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra len
    out.extend_from_slice(raw_name);
    out.extend_from_slice(data);

    let cd_offset = out.len() as u32;
    // Central directory header
    out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&name_len.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // local header offset
    out.extend_from_slice(raw_name);

    let cd_size = (out.len() as u32) - cd_offset;
    // End of central directory
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn crc32_simple(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[test]
fn skin_resolution_summary_and_duplicate_match_detection() {
    use wingman_config::{HangarRecord, MissionRecord};
    use wingman_mods::{
        DdsTextureInfo, DuplicateMatchReason, SkinDetails, detect_existing_matches,
    };

    let details = SkinDetails {
        deploy_folder_name: "J35".into(),
        vehicle_ids: vec!["j_35d".into()],
        blk_files: vec!["j_35d.blk".into()],
        dds_textures: vec![DdsTextureInfo {
            file_name: "j_35d_c.dds".into(),
            width: 8192,
            height: 8192,
            format: "BC7".into(),
            byte_size: 64_000_000,
            mipmap_count: 14,
        }],
        tga_texture_count: 0,
        missing_textures: vec![],
        extension_mismatches: vec![],
        total_replacements: 1,
        missing_mipmap_textures: vec![],
        orphan_textures: vec![],
        orphan_bytes: 0,
    };
    assert_eq!(
        details.resolution_format_summary().as_deref(),
        Some("8K · BC7")
    );

    // Sound bank overlap duplicate detection
    let tmp = TempDir::new().unwrap();
    let snd_dir = tmp.path().join("CrewVoiceV2");
    fs::create_dir_all(&snd_dir).unwrap();
    fs::write(snd_dir.join("_crew_dialogs_ground_zh.bank"), b"A").unwrap();
    fs::write(snd_dir.join("dialogs_chat_zh.bank"), b"B").unwrap();
    let sniffed_snd = sniff_path(&snd_dir).unwrap();

    let mut lib = ModLibrary::default();
    lib.upsert_sound(SoundModRecord {
        id: "snd-old".into(),
        display_name: "Old Crew Pack".into(),
        stored_path: PathBuf::from("/lib/snd-old"),
        byte_size: 10,
        imported_at: 1,
        bank_files: vec![
            "_crew_dialogs_ground_zh.bank".into(),
            "dialogs_chat_zh.bank".into(),
        ],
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
    let snd_matches = detect_existing_matches(&sniffed_snd, &lib);
    assert_eq!(snd_matches.len(), 1);
    assert_eq!(
        snd_matches[0].reason,
        DuplicateMatchReason::HighBankOverlap {
            shared_banks: 2,
            total_incoming_banks: 2,
        }
    );

    // Hangar entry_blk duplicate detection
    let hangar_dir = tmp.path().join("IslandV2");
    fs::create_dir_all(&hangar_dir).unwrap();
    fs::write(
        hangar_dir.join("island_hangar.blk"),
        "level:t=\"levels/hangar_military_base.bin\"\ncameraPlanes:p2=0.1, 10000\n",
    )
    .unwrap();
    let sniffed_hangar = sniff_path(&hangar_dir).unwrap();
    lib.upsert_hangar(HangarRecord {
        id: "hangar-old".into(),
        display_name: "Original Island".into(),
        stored_path: PathBuf::from("/lib/hangar-old"),
        byte_size: 100,
        imported_at: 1,
        entry_blk: "island_hangar.blk".into(),
        mission_blk: None,
        has_custom_content: false,
        file_count: 1,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    let hangar_matches = detect_existing_matches(&sniffed_hangar, &lib);
    assert_eq!(hangar_matches.len(), 1);
    assert_eq!(
        hangar_matches[0].reason,
        DuplicateMatchReason::SameHangarEntryBlk
    );

    // Mission blk duplicate detection
    let mission_dir = tmp.path().join("PolygonUpdate");
    fs::create_dir_all(&mission_dir).unwrap();
    fs::write(
        mission_dir.join("polygon.blk"),
        "mission_settings{\n  mission{\n    name:t=\"polygon\"\n  }\n}\ntriggers{}\n",
    )
    .unwrap();
    let sniffed_mission = sniff_path(&mission_dir).unwrap();
    lib.upsert_mission(MissionRecord {
        id: "mission-old".into(),
        display_name: "Old Polygon".into(),
        stored_path: PathBuf::from("/lib/mission-old"),
        byte_size: 100,
        imported_at: 1,
        mission_blks: vec!["polygon.blk".into()],
        has_loc_csv: false,
        has_custom_content: false,
        file_count: 1,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    let mission_matches = detect_existing_matches(&sniffed_mission, &lib);
    assert_eq!(mission_matches.len(), 1);
    assert_eq!(
        mission_matches[0].reason,
        DuplicateMatchReason::SameMissionBlk
    );

    // Skin sniffer ignores PNG explicitly referenced by skin .blk replace_tex
    let skin_dir = tmp.path().join("SkinRefTex");
    fs::create_dir_all(&skin_dir).unwrap();
    fs::write(
        skin_dir.join("yak_3.blk"),
        "name:t=\"user\"\nreplace_tex{\n  from:t=\"yak_3_c*\"\n  to:t=\"yak_3_c.png\"\n}\n",
    )
    .unwrap();
    fs::write(skin_dir.join("yak_3_c.png"), b"FAKEPNGDATA").unwrap();
    let sniffed_skin = sniff_path(&skin_dir).unwrap();
    assert!(
        sniffed_skin.preview_bytes.is_none(),
        "skin texture referenced by .blk must not be mistaken for a preview image"
    );
}

fn make_dds_header_bytes(width: u32, height: u32, fourcc: &[u8; 4]) -> Vec<u8> {
    let mut buf = vec![0u8; 128];
    buf[0..4].copy_from_slice(b"DDS ");
    buf[4..8].copy_from_slice(&124u32.to_le_bytes());
    buf[8..12].copy_from_slice(&0x1007u32.to_le_bytes());
    buf[12..16].copy_from_slice(&height.to_le_bytes());
    buf[16..20].copy_from_slice(&width.to_le_bytes());
    buf[76..80].copy_from_slice(&32u32.to_le_bytes());
    buf[80..84].copy_from_slice(&0x4u32.to_le_bytes()); // DDPF_FOURCC
    buf[84..88].copy_from_slice(fourcc);
    buf
}

#[test]
fn surface_mask_partial_reconcile_skips_untouched_surfaces_and_preserves_config() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(wt_root.join("lang")).unwrap();
    fs::write(
        wt_root.join("config.blk"),
        "sound{\n  enable_mod:b=no\n}\ndebug{\n  testLocalization:b=no\n}\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("lang/localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n}\r\n",
    )
    .unwrap();

    let lib_root = tmp.path().join("library");
    let skin1_dir = lib_root.join("skins/skin1");
    let skin2_dir = lib_root.join("skins/skin2");
    let sound1_dir = lib_root.join("sounds/sound1");
    let hangar1_dir = lib_root.join("hangars/hangar1");
    let loc1_dir = lib_root.join("loc_overlays/loc1");
    for d in [&skin1_dir, &skin2_dir, &sound1_dir, &hangar1_dir, &loc1_dir] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(skin1_dir.join("a.blk"), b"skin1").unwrap();
    fs::write(skin2_dir.join("b.blk"), b"skin2").unwrap();
    fs::write(sound1_dir.join("crew.bank"), b"BANK_BYTES").unwrap();
    fs::write(
        hangar1_dir.join("my_hangar.blk"),
        "level:t=\"levels/hangar_military_base.bin\"\n",
    )
    .unwrap();
    let mut overlay = wingman_loc::LocOverlay::new("loc1", "Loc 1", LocParadigm::ModularBlkOverlay);
    overlay.set_entry("menu.csv", "mainmenu/ok", "Chinese", "确定");
    overlay.save_json(&loc1_dir.join("overlay.json")).unwrap();

    let mut library = ModLibrary::default();
    library.upsert_skin(SkinRecord {
        id: "skin1".into(),
        display_name: "Skin 1".into(),
        stored_path: skin1_dir,
        byte_size: 5,
        imported_at: 1,
        deploy_folder_name: None,
        vehicle_ids: vec![],
        blk_files: vec!["a.blk".into()],
        missing_textures: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
        dds_summary: None,
    });
    library.upsert_skin(SkinRecord {
        id: "skin2".into(),
        display_name: "Skin 2".into(),
        stored_path: skin2_dir,
        byte_size: 5,
        imported_at: 2,
        deploy_folder_name: None,
        vehicle_ids: vec![],
        blk_files: vec!["b.blk".into()],
        missing_textures: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
        dds_summary: None,
    });
    library.upsert_sound(SoundModRecord {
        id: "sound1".into(),
        display_name: "Sound 1".into(),
        stored_path: sound1_dir,
        byte_size: 10,
        imported_at: 3,
        bank_files: vec!["crew.bank".into()],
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
    library.upsert_hangar(HangarRecord {
        id: "hangar1".into(),
        display_name: "Hangar 1".into(),
        stored_path: hangar1_dir,
        byte_size: 40,
        imported_at: 4,
        entry_blk: "my_hangar.blk".into(),
        mission_blk: None,
        has_custom_content: false,
        file_count: 1,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_loc(LocModRecord {
        id: "loc1".into(),
        display_name: "Loc 1".into(),
        stored_path: loc1_dir,
        byte_size: 80,
        imported_at: 5,
        paradigm: LocParadigm::ModularBlkOverlay,
        target_csv_files: vec!["menu.csv".into()],
        entry_count: 1,
        modular_blk_files: vec![],
        pack_json_name: None,
        pack_json_kind: None,
    });

    let mut ps = Playset::new("p1", "Main");
    ps.set_skin_enabled("skin1", true);
    ps.set_sound_enabled("sound1", true);
    ps.set_hangar_enabled("hangar1", true);
    ps.set_loc_enabled("loc1", true);

    let game_paths = GamePaths::new(wt_root.clone());
    let mut ledger = DeploymentLedger::default();
    let idle = MockProcessChecker::idle();

    // 1. Initial full reconcile.
    let full_rep = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions::default(),
    )
    .unwrap();
    assert!(full_rep.config_blk_updated);
    assert_eq!(ledger.entries.len(), 4); // skin1 + crew.bank + my_hangar.blk + loc1 csv

    // Stamp old mtimes on config.blk and localization.blk to detect any unintended writes.
    let config_dst = wt_root.join("config.blk");
    let loc_blk_dst = wt_root.join("lang/localization.blk");
    let sentinel_time =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    for p in [&config_dst, &loc_blk_dst] {
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(sentinel_time).unwrap();
    }

    // 2. Toggle Skin1 -> Skin2 using SurfaceMask::USER_SKINS ONLY!
    ps.set_skin_enabled("skin1", false);
    ps.set_skin_enabled("skin2", true);
    let skin_only_opts = ReconcileOptions {
        surfaces: SurfaceMask::USER_SKINS,
        ..ReconcileOptions::default()
    };
    let skin_rep = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &skin_only_opts,
    )
    .unwrap();

    assert_eq!(
        skin_rep.removed_paths,
        vec![PathBuf::from("UserSkins/skin1")]
    );
    assert_eq!(
        skin_rep.deployed_paths,
        vec![PathBuf::from("UserSkins/skin2")]
    );
    assert_eq!(
        skin_rep.kept_paths.len(),
        3,
        "sound, hangar, and loc entries must be preserved verbatim"
    );
    assert!(
        skin_rep.sound_conflicts.effective_banks.is_empty(),
        "compute_sound_conflicts must be skipped when SOUND_MOD is not in SurfaceMask"
    );
    assert!(!skin_rep.config_blk_updated);
    assert!(skin_rep.config_switches.is_none());
    assert_eq!(
        fs::metadata(&config_dst).unwrap().modified().unwrap(),
        sentinel_time
    );
    assert_eq!(
        fs::metadata(&loc_blk_dst).unwrap().modified().unwrap(),
        sentinel_time
    );
    assert_eq!(ledger.entries.len(), 4);
    assert!(
        ledger
            .entries
            .iter()
            .any(|e| e.surface == ManagedSurface::SoundMod)
    );
    assert!(
        ledger
            .entries
            .iter()
            .any(|e| e.surface == ManagedSurface::Lang)
    );
    assert!(
        ledger
            .entries
            .iter()
            .any(|e| e.surface == ManagedSurface::Hangar)
    );

    // 3. Toggle Sound off using SurfaceMask::SOUND_MOD ONLY: must flip enable_mod=no while leaving
    // testLocalization=yes and hangarBlk="my_hangar.blk" intact!
    ps.set_sound_enabled("sound1", false);
    let sound_only_opts = ReconcileOptions {
        surfaces: SurfaceMask::SOUND_MOD,
        ..ReconcileOptions::default()
    };
    let sound_rep = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &sound_only_opts,
    )
    .unwrap();
    assert!(sound_rep.config_blk_updated);
    let switches = sound_rep.config_switches.unwrap();
    assert_eq!(switches.enable_sound_mod, Some(false));
    assert_eq!(switches.test_localization, Some(true));
    assert_eq!(switches.hangar_blk.as_deref(), Some("my_hangar.blk"));
    assert_eq!(
        fs::metadata(&loc_blk_dst).unwrap().modified().unwrap(),
        sentinel_time,
        "localization.blk must remain untouched during SOUND_MOD-only reconcile"
    );
}

#[test]
fn exclusive_sight_target_uses_junction_and_shared_or_unmanaged_falls_back_to_files() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(wt_root.join("UserSights/ussr_t_80bvm")).unwrap();
    // Unmanaged player sight inside `ussr_t_80bvm` must NEVER be clobbered by a junction!
    let player_sight = wt_root.join("UserSights/ussr_t_80bvm/player_custom.blk");
    fs::write(&player_sight, "crosshairHorVertSize:p2=2,2\n").unwrap();

    let lib_root = tmp.path().join("library");
    let sight_a_dir = lib_root.join("sights/sight_a");
    let sight_b_dir = lib_root.join("sights/sight_b");
    fs::create_dir_all(sight_a_dir.join("germ_leopard_2a7v")).unwrap();
    fs::create_dir_all(sight_a_dir.join("all_tanks")).unwrap();
    fs::create_dir_all(sight_a_dir.join("ussr_t_80bvm")).unwrap();
    fs::create_dir_all(sight_b_dir.join("all_tanks")).unwrap();

    fs::write(
        sight_a_dir.join("germ_leopard_2a7v/leo_1.blk"),
        "crosshairHorVertSize:p2=3,2\n",
    )
    .unwrap();
    fs::write(
        sight_a_dir.join("germ_leopard_2a7v/leo_2.blk"),
        "crosshairHorVertSize:p2=4,2\n",
    )
    .unwrap();
    fs::write(
        sight_a_dir.join("all_tanks/a_shared.blk"),
        "crosshairHorVertSize:p2=3,2\n",
    )
    .unwrap();
    fs::write(
        sight_a_dir.join("ussr_t_80bvm/t80_managed.blk"),
        "crosshairHorVertSize:p2=3,2\n",
    )
    .unwrap();
    fs::write(
        sight_b_dir.join("all_tanks/b_shared.blk"),
        "crosshairHorVertSize:p2=5,2\n",
    )
    .unwrap();

    let mut library = ModLibrary::default();
    library.upsert_sight(SightRecord {
        id: "sight_a".into(),
        display_name: "Sight Pack A".into(),
        stored_path: sight_a_dir,
        byte_size: 200,
        imported_at: 1,
        blk_files: vec![
            "germ_leopard_2a7v/leo_1.blk".into(),
            "germ_leopard_2a7v/leo_2.blk".into(),
            "all_tanks/a_shared.blk".into(),
            "ussr_t_80bvm/t80_managed.blk".into(),
        ],
        scope: SightScope::Vehicles(vec![
            "germ_leopard_2a7v".into(),
            "all_tanks".into(),
            "ussr_t_80bvm".into(),
        ]),
        has_usersights_structure: true,
        selected_targets: None,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_sight(SightRecord {
        id: "sight_b".into(),
        display_name: "Sight Pack B".into(),
        stored_path: sight_b_dir,
        byte_size: 100,
        imported_at: 2,
        blk_files: vec!["all_tanks/b_shared.blk".into()],
        scope: SightScope::AllTanks,
        has_usersights_structure: true,
        selected_targets: None,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });

    let mut ps = Playset::new("p1", "Sights");
    ps.set_sight_enabled("sight_a", true);
    ps.set_sight_enabled("sight_b", true);

    let game_paths = GamePaths::new(wt_root.clone());
    let mut ledger = DeploymentLedger::default();
    let idle = MockProcessChecker::idle();
    let opts = ReconcileOptions {
        strategy: DeployStrategy::AutoHardlink,
        sync_config_blk: false,
        ..ReconcileOptions::default()
    };

    reconcile_playset(Some(&ps), &game_paths, &library, &mut ledger, &idle, &opts).unwrap();

    // 1. Exclusive target `germ_leopard_2a7v` -> single directory junction!
    let leo_dst = wt_root.join("UserSights/germ_leopard_2a7v");
    assert!(
        is_directory_junction(&leo_dst),
        "exclusive structured sight target must deploy as a directory junction"
    );
    assert!(leo_dst.join("leo_1.blk").is_file());
    assert!(leo_dst.join("leo_2.blk").is_file());
    let leo_entry = ledger
        .entries
        .iter()
        .find(|e| e.relative_path == std::path::Path::new("UserSights/germ_leopard_2a7v"))
        .expect("ledger entry for exclusive junction");
    assert!(leo_entry.is_dir);
    assert_eq!(leo_entry.method, DeployMethod::Junction);

    // 2. Shared target `all_tanks` -> file-level fallback containing both sights' BLKs!
    let all_dst = wt_root.join("UserSights/all_tanks");
    assert!(!is_directory_junction(&all_dst));
    assert!(all_dst.join("a_shared.blk").is_file());
    assert!(all_dst.join("b_shared.blk").is_file());

    // 3. Target with unmanaged file `ussr_t_80bvm` -> file-level fallback, player file intact!
    let t80_dst = wt_root.join("UserSights/ussr_t_80bvm");
    assert!(!is_directory_junction(&t80_dst));
    assert!(player_sight.is_file());
    assert!(t80_dst.join("t80_managed.blk").is_file());

    // 4. scan_and_adopt_user_sights must skip the managed directory junction & adopt ONLY player_custom.blk!
    let data_paths = DataPaths::from_root(tmp.path().join("data"));
    let adopted = scan_and_adopt_user_sights(
        &wt_root.join("UserSights"),
        &data_paths,
        &mut library,
        &ledger,
    )
    .unwrap();
    assert_eq!(adopted.len(), 1);
    assert_eq!(adopted[0].display_name, "ussr_t_80bvm - player_custom");

    // 5. Disable Sight B -> `all_tanks` becomes exclusive and upgrades cleanly to a directory junction!
    ps.set_sight_enabled("sight_b", false);
    reconcile_playset(Some(&ps), &game_paths, &library, &mut ledger, &idle, &opts).unwrap();
    assert!(
        is_directory_junction(&all_dst),
        "all_tanks should upgrade cleanly to a directory junction once exclusive"
    );
    assert!(all_dst.join("a_shared.blk").is_file());
    assert!(!all_dst.join("b_shared.blk").exists());
}

#[test]
fn staged_sniff_and_import_from_extracted_avoids_double_extract_and_persists_dds_summary() {
    let tmp = TempDir::new().unwrap();
    let data_paths = DataPaths::from_root(tmp.path().join("data"));
    let staging_dir = data_paths.library_dir().join(".staging");

    // 1. Skin archive with 4K DXT5 DDS texture and a `.tga` extension mismatch in `.blk`.
    let skin_zip = tmp.path().join("f16_4k_skin.zip");
    let dds_bytes = make_dds_header_bytes(4096, 4096, b"DXT5");
    create_zip(
        &skin_zip,
        &[
            (
                b"f16_camo/f_16c.blk",
                b"name:t=\"user\"\nreplace_tex{\n  from:t=\"f_16c_c*\"\n  to:t=\"f_16c_c.tga\"\n}\n",
                None,
            ),
            (b"f16_camo/f_16c_c.dds", &dds_bytes, None),
        ],
    );

    let (extracted, sniffed) =
        sniff_path_staged(&skin_zip, Some(&staging_dir), ExtractBudget::default()).unwrap();
    assert!(extracted.is_temp_staged());
    assert!(extracted.root_dir.starts_with(&staging_dir));

    // Delete the original ZIP BEFORE calling import_from_extracted to prove ZERO second extraction!
    fs::remove_file(&skin_zip).unwrap();

    let mut library = ModLibrary::default();
    let report = import_from_extracted(
        &extracted,
        &sniffed,
        &data_paths,
        &mut library,
        &ImportOptions::default(),
    )
    .unwrap();
    assert_eq!(report.imported.len(), 1);
    let ImportedMod::Skin(skin) = &report.imported[0] else {
        panic!("expected imported skin");
    };
    assert_eq!(skin.dds_summary.as_deref(), Some("4K · DXT5"));
    assert!(skin.stored_path.join("f_16c.blk").is_file());
    assert!(skin.stored_path.join("f_16c_c.dds").is_file());

    let fix_report = fix_skin_extension_mismatches(skin).unwrap();
    assert_eq!(fix_report.fixed_entries, 1);
    assert_eq!(fix_report.dds_summary.as_deref(), Some("4K · DXT5"));

    // 2. Localization archive: sniff_path_staged -> delete ZIP -> extract_loc_pack_for_diff_from_extracted!
    let loc_zip = tmp.path().join("custom_loc.zip");
    create_zip(
        &loc_zip,
        &[(
            b"menu.csv",
            b"\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\"mainmenu/play\";\"Play\";\"\xE5\xBC\x80\xE5\xA7\x8B\"\r\n",
            None,
        )],
    );
    let (loc_extracted, loc_sniffed) =
        sniff_path_staged(&loc_zip, Some(&staging_dir), ExtractBudget::default()).unwrap();
    fs::remove_file(&loc_zip).unwrap();

    let diff_pack =
        extract_loc_pack_for_diff_from_extracted(&loc_extracted, &loc_sniffed, None, false)
            .unwrap();
    assert!(diff_pack.patches.contains_key("menu.csv"));
}

#[test]
fn workspace_loc_overrides_fingerprint_invariance_and_incremental_dirty_csv() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(wt_root.join("lang")).unwrap();
    fs::write(
        wt_root.join("config.blk"),
        "debug{\n  testLocalization:b=no\n}\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("lang/localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/units.csv\"\r\n}\r\n",
    )
    .unwrap();

    let manual_source = || LocSourceRecord {
        id: "manual".into(),
        label: "Manual".into(),
        kind: LocSourceKind::Manual,
        created_at: 1,
        paradigm: None,
    };
    let mut ws = LocWorkspace::new("ps-loc");
    ws.set_override(
        "menu.csv",
        "mainmenu/ok",
        "Chinese",
        "确定".to_string(),
        None,
        manual_source(),
    );
    ws.set_override(
        "units.csv",
        "us_m1a2_shop",
        "Chinese",
        "M1A2艾布拉姆斯".to_string(),
        None,
        manual_source(),
    );

    let ps = Playset::new("ps-loc", "Loc Playset");
    let library = ModLibrary::default();
    let game_paths = GamePaths::new(wt_root.clone());
    let mut ledger = DeploymentLedger::default();
    let idle = MockProcessChecker::idle();

    // 1. Initial workspace deploy using cached_loc_workspace (no JSON file on disk!).
    let opts1 = ReconcileOptions {
        surfaces: SurfaceMask::LANG,
        cached_loc_workspace: Some(Arc::new(ws.clone())),
        ..ReconcileOptions::default()
    };
    let rep1 =
        reconcile_playset(Some(&ps), &game_paths, &library, &mut ledger, &idle, &opts1).unwrap();
    assert_eq!(rep1.deployed_paths.len(), 2);
    assert_eq!(
        ledger.loc_overrides_fingerprint.as_deref(),
        Some(ws.overrides_fingerprint().as_str())
    );

    let menu_csv = wt_root.join("lang/wt_wingman/ws_ps-loc/ws_ps-loc_menu.csv");
    let units_csv = wt_root.join("lang/wt_wingman/ws_ps-loc/ws_ps-loc_units.csv");
    let loc_blk = wt_root.join("lang/localization.blk");
    assert!(menu_csv.is_file());
    assert!(units_csv.is_file());

    let sentinel_time =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    for p in [&menu_csv, &units_csv, &loc_blk] {
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(sentinel_time).unwrap();
    }

    // 2. Toggle favorite ONLY -> overrides_fingerprint is invariant -> ZERO CSV recompilation!
    ws.toggle_favorite("units.csv", "us_m1a2_shop");
    let opts2 = ReconcileOptions {
        surfaces: SurfaceMask::LANG,
        cached_loc_workspace: Some(Arc::new(ws.clone())),
        ..ReconcileOptions::default()
    };
    let rep2 =
        reconcile_playset(Some(&ps), &game_paths, &library, &mut ledger, &idle, &opts2).unwrap();
    assert!(rep2.deployed_paths.is_empty());
    assert_eq!(rep2.kept_paths.len(), 2);
    assert_eq!(
        fs::metadata(&menu_csv).unwrap().modified().unwrap(),
        sentinel_time
    );
    assert_eq!(
        fs::metadata(&units_csv).unwrap().modified().unwrap(),
        sentinel_time
    );
    assert_eq!(
        fs::metadata(&loc_blk).unwrap().modified().unwrap(),
        sentinel_time
    );

    // 3. Edit ONLY units.csv and pass dirty_loc_csvs = {"units.csv"} -> menu.csv & localization.blk untouched!
    ws.set_override(
        "units.csv",
        "us_m1a2_shop",
        "Chinese",
        "M1A2精锐".to_string(),
        None,
        manual_source(),
    );
    let mut dirty = BTreeSet::new();
    dirty.insert("units.csv".to_string());
    let opts3 = ReconcileOptions {
        surfaces: SurfaceMask::LANG,
        cached_loc_workspace: Some(Arc::new(ws.clone())),
        dirty_loc_csvs: Some(dirty),
        ..ReconcileOptions::default()
    };
    let rep3 =
        reconcile_playset(Some(&ps), &game_paths, &library, &mut ledger, &idle, &opts3).unwrap();
    assert_eq!(
        rep3.deployed_paths,
        vec![PathBuf::from(
            "lang/wt_wingman/ws_ps-loc/ws_ps-loc_units.csv"
        )]
    );
    assert_eq!(
        rep3.kept_paths,
        vec![PathBuf::from(
            "lang/wt_wingman/ws_ps-loc/ws_ps-loc_menu.csv"
        )]
    );
    assert_eq!(
        fs::metadata(&menu_csv).unwrap().modified().unwrap(),
        sentinel_time,
        "clean menu.csv must not be rewritten when only units.csv is dirty"
    );
    assert_eq!(
        fs::metadata(&loc_blk).unwrap().modified().unwrap(),
        sentinel_time,
        "localization.blk must not be rewritten when mounted CSV list is unchanged"
    );
    assert!(fs::read_to_string(&units_csv).unwrap().contains("M1A2精锐"));
}

#[test]
fn content_free_mission_uses_junction_and_parallel_bulk_deletion_cleans_up() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(&wt_root).unwrap();

    let lib_root = tmp.path().join("library");
    let mission_pure_dir = lib_root.join("missions/m_pure");
    let mission_content_dir = lib_root.join("missions/m_content");
    fs::create_dir_all(&mission_pure_dir).unwrap();
    fs::create_dir_all(mission_content_dir.join("content/pkg_local/levels")).unwrap();
    fs::write(mission_pure_dir.join("polygon.blk"), b"mission_settings{}").unwrap();
    fs::write(
        mission_content_dir.join("custom.blk"),
        b"mission_settings{}",
    )
    .unwrap();
    fs::write(
        mission_content_dir.join("content/pkg_local/levels/map.bin"),
        b"MAP",
    )
    .unwrap();

    // Also add 40 sound banks (> PARALLEL_DEPLOY_THRESHOLD = 32) to exercise parallel bulk deletion.
    let sound_dir = lib_root.join("sounds/many_banks");
    fs::create_dir_all(&sound_dir).unwrap();
    let mut banks = Vec::new();
    for i in 0..40 {
        let name = format!("bank_{i:02}.bank");
        fs::write(sound_dir.join(&name), format!("BANK_{i}")).unwrap();
        banks.push(name);
    }

    let mut library = ModLibrary::default();
    library.upsert_mission(MissionRecord {
        id: "m_pure".into(),
        display_name: "Pure Mission".into(),
        stored_path: mission_pure_dir,
        byte_size: 18,
        imported_at: 1,
        mission_blks: vec!["polygon.blk".into()],
        has_loc_csv: false,
        has_custom_content: false,
        file_count: 1,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_mission(MissionRecord {
        id: "m_content".into(),
        display_name: "Content Mission".into(),
        stored_path: mission_content_dir,
        byte_size: 21,
        imported_at: 2,
        mission_blks: vec!["custom.blk".into()],
        has_loc_csv: false,
        has_custom_content: true,
        file_count: 2,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_sound(SoundModRecord {
        id: "many_banks".into(),
        display_name: "Many Banks".into(),
        stored_path: sound_dir,
        byte_size: 400,
        imported_at: 3,
        bank_files: banks,
        domain_tags: vec![SoundDomainTag::Effects],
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

    let mut ps = Playset::new("p1", "Missions+Banks");
    ps.set_mission_enabled("m_pure", true);
    ps.set_mission_enabled("m_content", true);
    ps.set_sound_enabled("many_banks", true);

    let game_paths = GamePaths::new(wt_root.clone());
    let mut ledger = DeploymentLedger::default();
    let idle = MockProcessChecker::idle();
    let opts = ReconcileOptions {
        sync_config_blk: false,
        ..ReconcileOptions::default()
    };

    reconcile_playset(Some(&ps), &game_paths, &library, &mut ledger, &idle, &opts).unwrap();

    // Content-free mission -> directory junction at UserMissions/m_pure!
    let pure_dst = wt_root.join("UserMissions/m_pure");
    assert!(is_directory_junction(&pure_dst));
    assert!(pure_dst.join("polygon.blk").is_file());

    // Mission with content/ -> file-level deployment splitting UserMissions/ and content/!
    let content_dst = wt_root.join("UserMissions/m_content");
    assert!(!is_directory_junction(&content_dst));
    assert!(content_dst.join("custom.blk").is_file());
    assert!(wt_root.join("content/pkg_local/levels/map.bin").is_file());

    // Switch to Vanilla -> removes all 43 entries via parallel bulk deletion cleanly!
    let vanilla_rep =
        reconcile_playset(None, &game_paths, &library, &mut ledger, &idle, &opts).unwrap();
    assert_eq!(vanilla_rep.removed_paths.len(), 43);
    assert!(ledger.entries.is_empty());
    assert!(!pure_dst.exists());
    assert!(!content_dst.exists());
    assert!(!wt_root.join("content/pkg_local/levels/map.bin").exists());
}

#[test]
fn mixed_kind_bundle_emits_all_categories_and_imports_cleanly() {
    let dir = TempDir::new().unwrap();
    let pack = dir.path().join("ThemeBundle");
    fs::create_dir_all(pack.join("SkinA")).unwrap();
    fs::create_dir_all(pack.join("Audio/sound/mod")).unwrap();
    fs::create_dir_all(pack.join("germ_leopard_2a7v")).unwrap();

    // Skin with `.tga` -> `.dds` extension mismatch
    fs::write(
        pack.join("SkinA/us_m1a2_abrams.blk"),
        r#"name:t="user"
replace_tex { from:t="us_m1a2_body_c*" to:t="body_c.tga" }
"#,
    )
    .unwrap();
    fs::write(pack.join("SkinA/body_c.dds"), b"DDS fake").unwrap();

    // Sound with valid RIFF header + VWS domain
    fs::write(
        pack.join("Audio/sound/mod/aircraft_vws_zh.bank"),
        b"RIFF\x24\x00\x00\x00FEV ",
    )
    .unwrap();

    // Bare vehicle-folder sight without outer `UserSights/`
    fs::write(
        pack.join("germ_leopard_2a7v/leopard.blk"),
        "crosshairHorVertSize:p2=3, 2\nthousandth:t=\"nato\"\ndrawLines {}\n",
    )
    .unwrap();

    let sniff = sniff_path(&pack).unwrap();
    let SniffOutcome::Ready {
        variants,
        mutually_exclusive,
        ..
    } = &sniff.outcome
    else {
        panic!("expected Ready for mixed bundle, got {:?}", sniff.outcome);
    };
    assert!(!mutually_exclusive);
    assert_eq!(variants.len(), 3);
    assert!(variants.iter().any(|v| v.kind == ModKind::Sound));
    assert!(variants.iter().any(|v| v.kind == ModKind::Skin));
    assert!(variants.iter().any(|v| v.kind == ModKind::Sight));

    // Skin mismatch warning emitted
    assert!(sniff.warnings.iter().any(|w| matches!(
        w,
        SniffWarning::SkinTextureExtensionMismatch { mismatched, .. } if mismatched.len() == 1
    )));

    // Bare `<vehicle_id>/*.blk` sight preserves structured vehicle scope
    let sight_v = variants.iter().find(|v| v.kind == ModKind::Sight).unwrap();
    match &sight_v.metadata {
        VariantMetadata::Sight {
            has_usersights_structure,
            vehicle_targets,
            ..
        } => {
            assert!(*has_usersights_structure);
            assert_eq!(vehicle_targets, &vec!["germ_leopard_2a7v".to_string()]);
        }
        other => panic!("expected Sight metadata, got {other:?}"),
    }

    // VWS domain classified accurately
    let sound_v = variants.iter().find(|v| v.kind == ModKind::Sound).unwrap();
    match &sound_v.metadata {
        VariantMetadata::Sound { domain_tags, .. } => {
            assert!(domain_tags.contains(&SoundDomainTag::Vws));
        }
        other => panic!("expected Sound metadata, got {other:?}"),
    }

    // Import all 3 variants in one call and verify IdenticalContent fingerprint match
    let data_dir = dir.path().join("data");
    let data_paths = DataPaths::from_root(data_dir);
    let mut library = ModLibrary::default();
    let report =
        import_from_path(&pack, &data_paths, &mut library, &ImportOptions::default()).unwrap();
    assert_eq!(report.imported.len(), 3);
    assert_eq!(library.skins.len(), 1);
    assert_eq!(library.sounds.len(), 1);
    assert_eq!(library.sights.len(), 1);

    let mut resniff = sniff_path(&pack).unwrap();
    populate_existing_matches(&mut resniff, &library);
    let SniffOutcome::Ready { variants, .. } = &resniff.outcome else {
        panic!("expected Ready");
    };
    for v in variants {
        assert!(
            v.existing_matches
                .iter()
                .any(|m| m.reason == DuplicateMatchReason::IdenticalContent),
            "expected IdenticalContent for variant {:?}, got {:?}",
            v.id,
            v.existing_matches
        );
    }
}

#[test]
fn multi_nested_archives_and_directory_archives_unwrap_with_outer_preview() {
    let dir = TempDir::new().unwrap();

    // Inner zip 1: sound v1
    let z1 = dir.path().join("v1_pack.zip");
    create_zip(
        &z1,
        &[(
            b"v1/sound/mod/crew_dialogs_ground_zh.bank",
            b"RIFF\x10\x00\x00\x00FEV ",
            None,
        )],
    );
    // Inner zip 2: sound v2 (same bank name -> mutually exclusive variants with meaningful names!)
    let z2 = dir.path().join("v2_pack.zip");
    create_zip(
        &z2,
        &[(
            b"v2/sound/mod/crew_dialogs_ground_zh.bank",
            b"RIFF\x12\x00\x00\x00FEV !!",
            None,
        )],
    );

    // Outer folder containing both zips + an outer preview image
    let folder = dir.path().join("DownloadFolder");
    fs::create_dir_all(&folder).unwrap();
    fs::copy(&z1, folder.join("v1_pack.zip")).unwrap();
    fs::copy(&z2, folder.join("v2_pack.zip")).unwrap();
    fs::write(folder.join("preview.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();

    let sniff = sniff_path(&folder).unwrap();
    assert!(sniff.preview_bytes.is_some());
    let SniffOutcome::Ready {
        kind,
        variants,
        mutually_exclusive,
    } = &sniff.outcome
    else {
        panic!("expected Ready, got {:?}", sniff.outcome);
    };
    assert_eq!(*kind, ModKind::Sound);
    assert!(*mutually_exclusive);
    assert_eq!(variants.len(), 2);
    // Labels must skip generic `sound`/`mod` segments
    assert!(variants.iter().any(|v| v.label == "v1"));
    assert!(variants.iter().any(|v| v.label == "v2"));
}

#[test]
fn invalid_bank_header_and_binary_blk_emit_clear_warnings() {
    let dir = TempDir::new().unwrap();
    let pack = dir.path().join("DiagPack");
    fs::create_dir_all(&pack).unwrap();
    fs::write(pack.join("broken.bank"), b"NOT_FMOD_DATA").unwrap();
    // Binary BLK header (`\x00BBF`)
    fs::write(pack.join("compiled.blk"), b"\x00BBF\x03\x00\x00\x00").unwrap();

    let sniff = sniff_path(&pack).unwrap();
    assert!(sniff.warnings.iter().any(|w| matches!(
        w,
        SniffWarning::InvalidBankFiles { files } if files.iter().any(|f| f.ends_with("broken.bank"))
    )));
    assert!(sniff.warnings.iter().any(|w| matches!(
        w,
        SniffWarning::BinaryBlkSkipped { files } if files.iter().any(|f| f.ends_with("compiled.blk"))
    )));
}

#[test]
fn multi_paradigm_a_loc_variant_selection_extracts_chosen_blk_for_diff_and_import() {
    let dir = TempDir::new().unwrap();
    let pack = dir.path().join("MultiBlkLoc");
    let sc_dir = pack.join("Simplified/lang");
    let tc_dir = pack.join("Traditional/lang");
    fs::create_dir_all(sc_dir.join("my_mod")).unwrap();
    fs::create_dir_all(tc_dir.join("my_mod")).unwrap();

    let blk = r#"locTable {
  file:t="%lang/my_mod/menu_override.csv"
}
"#;
    fs::write(sc_dir.join("localization.blk"), blk).unwrap();
    fs::write(tc_dir.join("localization.blk"), blk).unwrap();
    fs::write(
        sc_dir.join("my_mod/menu_override.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\n\"mainmenu/btnPlay\";\"Play\";\"开始游戏\"\n",
    )
    .unwrap();
    fs::write(
        tc_dir.join("my_mod/menu_override.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\n\"mainmenu/btnPlay\";\"Play\";\"開始遊戲\"\n",
    )
    .unwrap();

    let sniff = sniff_path(&pack).unwrap();
    let SniffOutcome::Ready {
        kind: ModKind::Localization,
        variants,
        mutually_exclusive,
    } = &sniff.outcome
    else {
        panic!("expected Ready Localization, got {:?}", sniff.outcome);
    };
    assert!(*mutually_exclusive);
    assert_eq!(variants.len(), 2);

    let trad = variants
        .iter()
        .find(|v| v.label == "Traditional")
        .expect("Traditional variant present");
    assert_eq!(trad.id, "loc-a1");

    // 1. Diff preview for loc-a1 must read Traditional's CSV, not Simplified's.
    let diff = wingman_mods::extract_loc_pack_for_diff(&pack, Some(&trad.id), false).unwrap();
    assert_eq!(diff.selected_variant_id, trad.id);
    let trad_val = diff
        .patches
        .get("menu.csv")
        .and_then(|m| m.get("mainmenu/btnPlay"))
        .and_then(|l| l.get("Chinese"))
        .map(String::as_str);
    assert_eq!(trad_val, Some("開始遊戲"));

    // 2. Importing loc-a1 must persist Traditional's overlay.
    let data_dir = dir.path().join("data");
    let data_paths = DataPaths::from_root(data_dir);
    let mut library = ModLibrary::default();
    let report = import_from_path(
        &pack,
        &data_paths,
        &mut library,
        &ImportOptions {
            selected_variant_ids: vec![trad.id.clone()],
            ..ImportOptions::default()
        },
    )
    .unwrap();
    assert_eq!(report.imported.len(), 1);
    let ImportedMod::Localization(rec) = &report.imported[0] else {
        panic!("expected ImportedMod::Localization");
    };
    let overlay =
        wingman_loc::LocOverlay::load_json(&rec.stored_path.join("overlay.json")).unwrap();
    let imported_val = overlay
        .patches
        .get("menu.csv")
        .and_then(|m| m.get("mainmenu/btnPlay"))
        .and_then(|l| l.get("Chinese"))
        .map(String::as_str);
    assert_eq!(imported_val, Some("開始遊戲"));
}

#[test]
fn ledger_stays_intact_on_mid_reconcile_error_and_config_blk_skips_none_false_rewrite() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(&wt_root).unwrap();
    // config.blk has NO `enable_mod` key at all (`enable_sound_mod == None`).
    let config_path = wt_root.join("config.blk");
    fs::write(&config_path, "video{\n  mode:t=\"fullscreen\"\n}\n").unwrap();
    let sentinel_time =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_650_000_000);
    {
        let f = fs::OpenOptions::new()
            .write(true)
            .open(&config_path)
            .unwrap();
        f.set_modified(sentinel_time).unwrap();
    }

    let lib_root = tmp.path().join("lib");
    let skin_dir = lib_root.join("skins/s1");
    let snd_dir = lib_root.join("sounds/snd1");
    fs::create_dir_all(&skin_dir).unwrap();
    fs::create_dir_all(&snd_dir).unwrap();
    fs::write(skin_dir.join("a.blk"), b"skin").unwrap();
    fs::write(snd_dir.join("crew.bank"), b"BANK").unwrap();

    let mut library = ModLibrary::default();
    library.upsert_skin(SkinRecord {
        id: "s1".into(),
        display_name: "Skin 1".into(),
        stored_path: skin_dir,
        byte_size: 4,
        imported_at: 1,
        deploy_folder_name: None,
        vehicle_ids: vec!["a".into()],
        blk_files: vec!["a.blk".into()],
        missing_textures: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
        dds_summary: None,
    });
    library.upsert_sound(SoundModRecord {
        id: "snd1".into(),
        display_name: "Sound 1".into(),
        stored_path: snd_dir,
        byte_size: 4,
        imported_at: 2,
        bank_files: vec!["crew.bank".into()],
        domain_tags: vec![SoundDomainTag::Crew],
        verified_game_version: None,
        fmod_format_version: None,
        has_masterbank: false,
        locales: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });

    let game_paths = GamePaths::new(wt_root.clone());
    let idle = MockProcessChecker::idle();
    let mut ledger = DeploymentLedger::default();

    // 1. Reconcile playset with Skin1 only (no sound mods) when config.blk has no `enable_mod`:
    // must NOT rewrite config.blk or create a backup!
    let mut ps = Playset::new("ps1", "Test");
    ps.set_skin_enabled("s1", true);
    let rep = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions {
            strategy: DeployStrategy::AlwaysCopy,
            surfaces: SurfaceMask::USER_SKINS | SurfaceMask::SOUND_MOD,
            ..ReconcileOptions::default()
        },
    )
    .unwrap();
    assert!(!rep.config_blk_updated);
    assert!(!game_paths.config_blk_backup().exists());
    assert_eq!(
        fs::metadata(&config_path).unwrap().modified().unwrap(),
        sentinel_time
    );
    assert_eq!(ledger.entries.len(), 1);

    // 2. Make config.blk read-only and enable Sound1 -> file deploys to disk, config.blk step fails,
    // and `ledger.entries` MUST NOT be wiped empty (must track BOTH s1 and crew.bank!).
    let mut perms = fs::metadata(&config_path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&config_path, perms).unwrap();

    ps.set_sound_enabled("snd1", true);
    let err = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions {
            strategy: DeployStrategy::AlwaysCopy,
            surfaces: SurfaceMask::SOUND_MOD,
            ..ReconcileOptions::default()
        },
    )
    .unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("read-only") || matches!(err, ModsError::Game(_))
    );
    assert_eq!(
        ledger.entries.len(),
        2,
        "ledger must retain untouched skin entry AND newly deployed sound bank on config.blk error"
    );
    assert!(ledger.is_managed_path(std::path::Path::new("UserSkins/s1")));
    assert!(ledger.is_managed_path(std::path::Path::new("sound/mod/crew.bank")));

    // Clear read-only before TempDir cleanup.
    let mut perms = fs::metadata(&config_path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&config_path, perms).unwrap();
}

#[test]
fn cross_game_dir_switch_never_deletes_unmanaged_files_in_new_game_dir() {
    let tmp = TempDir::new().unwrap();
    let wt_old = tmp.path().join("WT_Old");
    let wt_new = tmp.path().join("WT_New");
    fs::create_dir_all(&wt_old).unwrap();
    fs::create_dir_all(wt_new.join("UserSkins/s1")).unwrap();
    fs::create_dir_all(wt_new.join("sound/mod")).unwrap();

    // Unmanaged player files in WT_New with identical relative paths to WT_Old's managed mods!
    fs::write(wt_new.join("UserSkins/s1/player.blk"), b"PLAYER_SKIN").unwrap();
    fs::write(wt_new.join("sound/mod/crew.bank"), b"PLAYER_BANK").unwrap();

    let lib_root = tmp.path().join("lib");
    let skin_dir = lib_root.join("skins/s1");
    let snd_dir = lib_root.join("sounds/snd1");
    fs::create_dir_all(&skin_dir).unwrap();
    fs::create_dir_all(&snd_dir).unwrap();
    fs::write(skin_dir.join("a.blk"), b"MANAGED_SKIN").unwrap();
    fs::write(snd_dir.join("crew.bank"), b"MANAGED_BANK").unwrap();

    let mut library = ModLibrary::default();
    library.upsert_skin(SkinRecord {
        id: "s1".into(),
        display_name: "Skin 1".into(),
        stored_path: skin_dir,
        byte_size: 12,
        imported_at: 1,
        deploy_folder_name: None,
        vehicle_ids: vec!["a".into()],
        blk_files: vec!["a.blk".into()],
        missing_textures: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
        dds_summary: None,
    });
    library.upsert_sound(SoundModRecord {
        id: "snd1".into(),
        display_name: "Sound 1".into(),
        stored_path: snd_dir,
        byte_size: 12,
        imported_at: 2,
        bank_files: vec!["crew.bank".into()],
        domain_tags: vec![SoundDomainTag::Crew],
        verified_game_version: None,
        fmod_format_version: None,
        has_masterbank: false,
        locales: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });

    let mut ps = Playset::new("ps1", "Test");
    ps.set_skin_enabled("s1", true);
    ps.set_sound_enabled("snd1", true);

    let idle = MockProcessChecker::idle();
    let mut ledger = DeploymentLedger::default();
    let opts = ReconcileOptions {
        strategy: DeployStrategy::AlwaysCopy,
        sync_config_blk: false,
        ..ReconcileOptions::default()
    };

    // Deploy to WT_Old first.
    reconcile_playset(
        Some(&ps),
        &GamePaths::new(wt_old.clone()),
        &library,
        &mut ledger,
        &idle,
        &opts,
    )
    .unwrap();
    assert_eq!(ledger.game_dir.as_deref(), Some(wt_old.as_path()));
    assert_eq!(ledger.entries.len(), 2);

    // Now reconcile Vanilla against WT_New: WT_New's unmanaged files must NEVER be deleted!
    let rep_vanilla = reconcile_playset(
        None,
        &GamePaths::new(wt_new.clone()),
        &library,
        &mut ledger,
        &idle,
        &opts,
    )
    .unwrap();
    assert!(rep_vanilla.removed_paths.is_empty());
    assert_eq!(
        fs::read(wt_new.join("UserSkins/s1/player.blk")).unwrap(),
        b"PLAYER_SKIN"
    );
    assert_eq!(
        fs::read(wt_new.join("sound/mod/crew.bank")).unwrap(),
        b"PLAYER_BANK"
    );
    // And WT_Old's files were not touched either (detached).
    assert!(wt_old.join("sound/mod/crew.bank").is_file());
    assert_eq!(ledger.game_dir.as_deref(), Some(wt_new.as_path()));
    assert!(ledger.entries.is_empty());

    // Now reconcile active playset against WT_New: unmanaged files in WT_New must be skipped with warnings!
    let rep_active = reconcile_playset(
        Some(&ps),
        &GamePaths::new(wt_new.clone()),
        &library,
        &mut ledger,
        &idle,
        &opts,
    )
    .unwrap();
    assert!(rep_active.deployed_paths.is_empty());
    assert!(
        rep_active.warnings.len() >= 2,
        "expected collision warnings for both skin and sound, got {:?}",
        rep_active.warnings
    );
    assert_eq!(
        fs::read(wt_new.join("UserSkins/s1/player.blk")).unwrap(),
        b"PLAYER_SKIN"
    );
    assert_eq!(
        fs::read(wt_new.join("sound/mod/crew.bank")).unwrap(),
        b"PLAYER_BANK"
    );
}

#[test]
fn unmanaged_collision_guards_protect_player_sights_and_sounds() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(wt_root.join("sound/mod")).unwrap();
    fs::create_dir_all(wt_root.join("UserSights/all_tanks")).unwrap();
    fs::create_dir_all(wt_root.join("UserSights/tank_a")).unwrap();

    // Pre-existing unmanaged player files across sounds + all 3 sight file layouts.
    fs::write(wt_root.join("sound/mod/crew.bank"), b"PLAYER_BANK").unwrap();
    fs::write(
        wt_root.join("UserSights/all_tanks/bare.blk"),
        b"PLAYER_BARE",
    )
    .unwrap();
    fs::write(wt_root.join("UserSights/loose.blk"), b"PLAYER_LOOSE").unwrap();
    fs::write(
        wt_root.join("UserSights/tank_a/struct.blk"),
        b"PLAYER_STRUCT",
    )
    .unwrap();

    let lib_root = tmp.path().join("lib");
    let snd_dir = lib_root.join("sounds/snd1");
    let bare_sight_dir = lib_root.join("sights/bare");
    let struct_sight_dir = lib_root.join("sights/struct");
    fs::create_dir_all(&snd_dir).unwrap();
    fs::create_dir_all(&bare_sight_dir).unwrap();
    fs::create_dir_all(struct_sight_dir.join("tank_a")).unwrap();

    fs::write(snd_dir.join("crew.bank"), b"MOD_BANK").unwrap();
    fs::write(snd_dir.join("music.bank"), b"MOD_MUSIC").unwrap();
    fs::write(bare_sight_dir.join("bare.blk"), b"MOD_BARE").unwrap();
    fs::write(bare_sight_dir.join("bare_ok.blk"), b"MOD_BARE_OK").unwrap();
    fs::write(struct_sight_dir.join("loose.blk"), b"MOD_LOOSE").unwrap();
    fs::write(struct_sight_dir.join("tank_a/struct.blk"), b"MOD_STRUCT").unwrap();
    fs::write(
        struct_sight_dir.join("tank_a/struct_ok.blk"),
        b"MOD_STRUCT_OK",
    )
    .unwrap();

    let mut library = ModLibrary::default();
    library.upsert_sound(SoundModRecord {
        id: "snd1".into(),
        display_name: "Sound 1".into(),
        stored_path: snd_dir,
        byte_size: 16,
        imported_at: 1,
        bank_files: vec!["crew.bank".into(), "music.bank".into()],
        domain_tags: vec![SoundDomainTag::Crew, SoundDomainTag::Music],
        verified_game_version: None,
        fmod_format_version: None,
        has_masterbank: false,
        locales: vec![],
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_sight(SightRecord {
        id: "bare".into(),
        display_name: "Bare Sight".into(),
        stored_path: bare_sight_dir,
        byte_size: 16,
        imported_at: 2,
        blk_files: vec!["bare.blk".into(), "bare_ok.blk".into()],
        scope: SightScope::AllTanks,
        has_usersights_structure: false,
        selected_targets: None,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_sight(SightRecord {
        id: "struct".into(),
        display_name: "Struct Sight".into(),
        stored_path: struct_sight_dir,
        byte_size: 24,
        imported_at: 3,
        blk_files: vec![
            "loose.blk".into(),
            "struct.blk".into(),
            "struct_ok.blk".into(),
        ],
        scope: SightScope::AllTanks,
        has_usersights_structure: true,
        selected_targets: None,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });

    let mut ps = Playset::new("ps1", "Collision Test");
    ps.set_sound_enabled("snd1", true);
    ps.set_sight_enabled("bare", true);
    ps.set_sight_enabled("struct", true);

    let game_paths = GamePaths::new(wt_root.clone());
    let idle = MockProcessChecker::idle();
    let mut ledger = DeploymentLedger::default();
    let rep = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions {
            strategy: DeployStrategy::AlwaysCopy,
            sync_config_blk: false,
            ..ReconcileOptions::default()
        },
    )
    .unwrap();

    // All 4 unmanaged files must remain untouched!
    assert_eq!(
        fs::read(wt_root.join("sound/mod/crew.bank")).unwrap(),
        b"PLAYER_BANK"
    );
    assert_eq!(
        fs::read(wt_root.join("UserSights/all_tanks/bare.blk")).unwrap(),
        b"PLAYER_BARE"
    );
    assert_eq!(
        fs::read(wt_root.join("UserSights/loose.blk")).unwrap(),
        b"PLAYER_LOOSE"
    );
    assert_eq!(
        fs::read(wt_root.join("UserSights/tank_a/struct.blk")).unwrap(),
        b"PLAYER_STRUCT"
    );

    // Non-colliding files must still deploy cleanly!
    assert_eq!(
        fs::read(wt_root.join("sound/mod/music.bank")).unwrap(),
        b"MOD_MUSIC"
    );
    assert_eq!(
        fs::read(wt_root.join("UserSights/all_tanks/bare_ok.blk")).unwrap(),
        b"MOD_BARE_OK"
    );
    assert_eq!(
        fs::read(wt_root.join("UserSights/tank_a/struct_ok.blk")).unwrap(),
        b"MOD_STRUCT_OK"
    );

    assert_eq!(
        rep.warnings.len(),
        4,
        "expected 4 collision warnings: {:?}",
        rep.warnings
    );
}

#[test]
fn hangar_ownership_usermissions_prune_cross_surface_content_and_mission_junction_transition() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(wt_root.join("UserMissions")).unwrap();
    let config_path = wt_root.join("config.blk");
    fs::write(
        &config_path,
        "hangarBlk:t=\"manual_player_hangar.blk\"\nsound{\n  enable_mod:b=no\n}\n",
    )
    .unwrap();

    let lib_root = tmp.path().join("lib");
    let hangar_dir = lib_root.join("hangars/h1");
    let mission_shared_dir = lib_root.join("missions/m_shared");
    let mission_junc_dir = lib_root.join("missions/m_junc");
    let mission_collide_dir = lib_root.join("missions/m_collide");

    fs::create_dir_all(hangar_dir.join("content/pkg_local/levels")).unwrap();
    fs::create_dir_all(hangar_dir.join("UserMissions")).unwrap();
    fs::write(hangar_dir.join("custom_hangar.blk"), b"HANGAR_BLK").unwrap();
    fs::write(
        hangar_dir.join("UserMissions/hangar_bg.blk"),
        b"HANGAR_MISSION",
    )
    .unwrap();
    fs::write(
        hangar_dir.join("content/pkg_local/levels/shared.bin"),
        b"HANGAR_BIN",
    )
    .unwrap();

    fs::create_dir_all(mission_shared_dir.join("content/pkg_local/levels")).unwrap();
    fs::write(mission_shared_dir.join("test_flight.blk"), b"MISSION_BLK").unwrap();
    fs::write(
        mission_shared_dir.join("content/pkg_local/levels/shared.bin"),
        b"MISSION_BIN",
    )
    .unwrap();

    fs::create_dir_all(&mission_junc_dir).unwrap();
    fs::write(mission_junc_dir.join("drive.blk"), b"DRIVE_BLK").unwrap();

    fs::create_dir_all(mission_collide_dir.join("content/pkg_local/levels")).unwrap();
    fs::write(mission_collide_dir.join("collide.blk"), b"COLLIDE_BLK").unwrap();
    fs::write(
        mission_collide_dir.join("content/pkg_local/levels/unmanaged.bin"),
        b"MOD_BIN",
    )
    .unwrap();

    // Place an unmanaged file that mission_collide will hit in content/.
    fs::create_dir_all(wt_root.join("content/pkg_local/levels")).unwrap();
    fs::write(
        wt_root.join("content/pkg_local/levels/unmanaged.bin"),
        b"PLAYER_BIN",
    )
    .unwrap();

    let mut library = ModLibrary::default();
    library.upsert_hangar(HangarRecord {
        id: "h1".into(),
        display_name: "Custom Hangar".into(),
        stored_path: hangar_dir,
        byte_size: 32,
        imported_at: 1,
        entry_blk: "custom_hangar.blk".into(),
        mission_blk: Some("UserMissions/hangar_bg.blk".into()),
        has_custom_content: true,
        file_count: 3,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_mission(MissionRecord {
        id: "m_shared".into(),
        display_name: "Shared Content Mission".into(),
        stored_path: mission_shared_dir,
        byte_size: 24,
        imported_at: 2,
        mission_blks: vec!["test_flight.blk".into()],
        has_loc_csv: false,
        has_custom_content: true,
        file_count: 2,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_mission(MissionRecord {
        id: "m_junc".into(),
        display_name: "Junction Mission".into(),
        stored_path: mission_junc_dir,
        byte_size: 9,
        imported_at: 3,
        mission_blks: vec!["drive.blk".into()],
        has_loc_csv: false,
        has_custom_content: false,
        file_count: 1,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });
    library.upsert_mission(MissionRecord {
        id: "m_collide".into(),
        display_name: "Colliding Mission".into(),
        stored_path: mission_collide_dir,
        byte_size: 20,
        imported_at: 4,
        mission_blks: vec!["collide.blk".into()],
        has_loc_csv: false,
        has_custom_content: true,
        file_count: 2,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: vec![],
        source_url: None,
    });

    let game_paths = GamePaths::new(wt_root.clone());
    let idle = MockProcessChecker::idle();
    let mut ledger = DeploymentLedger::default();

    // 1. Vanilla reconcile with `hangar_blk_managed == false` must NOT strip manual `hangarBlk`!
    reconcile_playset(
        None,
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions::default(),
    )
    .unwrap();
    assert!(!ledger.hangar_blk_managed);
    assert!(
        fs::read_to_string(&config_path)
            .unwrap()
            .contains("manual_player_hangar.blk"),
        "pre-existing manual hangarBlk must not be stripped when hangar_blk_managed is false"
    );

    // 2. Deploy Hangar h1 + content-free Mission m_junc (junction) + m_collide (must abort atomically!).
    let mut ps = Playset::new("ps1", "Full");
    ps.set_hangar_enabled("h1", true);
    ps.set_mission_enabled("m_junc", true);
    ps.set_mission_enabled("m_collide", true);

    let rep1 = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions::default(),
    )
    .unwrap();
    assert!(ledger.hangar_blk_managed);
    assert!(
        fs::read_to_string(&config_path)
            .unwrap()
            .contains("custom_hangar.blk")
    );
    // m_collide must be skipped atomically: neither its UserMissions/m_collide/collide.blk nor content/ deployed!
    assert!(!wt_root.join("UserMissions/m_collide/collide.blk").exists());
    assert_eq!(
        fs::read(wt_root.join("content/pkg_local/levels/unmanaged.bin")).unwrap(),
        b"PLAYER_BIN"
    );
    assert!(
        rep1.warnings
            .iter()
            .any(|w| w.contains("Colliding Mission"))
    );

    // 3. Scoped USER_MISSIONS reconcile with m_shared (shares content/pkg_local/levels/shared.bin with Hangar h1):
    // must recognize cross-surface ownership (warn cleanly, do NOT clobber Hangar's file!).
    ps.set_mission_enabled("m_shared", true);
    let rep_scoped = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions {
            surfaces: SurfaceMask::USER_MISSIONS,
            ..ReconcileOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        fs::read(wt_root.join("content/pkg_local/levels/shared.bin")).unwrap(),
        b"HANGAR_BIN"
    );
    assert!(
        rep_scoped
            .warnings
            .iter()
            .any(|w| w.contains("already managed by active Hangar")),
        "expected cross-surface warning, got {:?}",
        rep_scoped.warnings
    );

    // 4. Transition m_junc from Junction (AutoHardlink) -> File-Level (AlwaysCopy):
    // must NOT trigger false unmanaged self-collision!
    ps.set_mission_enabled("m_shared", false);
    ps.set_mission_enabled("m_collide", false);
    let rep_copy = reconcile_playset(
        Some(&ps),
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions {
            strategy: DeployStrategy::AlwaysCopy,
            surfaces: SurfaceMask::USER_MISSIONS,
            ..ReconcileOptions::default()
        },
    )
    .unwrap();
    assert!(
        rep_copy.warnings.is_empty(),
        "junction->file transition must not emit self-collision warnings: {:?}",
        rep_copy.warnings
    );
    assert!(!is_directory_junction(&wt_root.join("UserMissions/m_junc")));
    assert_eq!(
        fs::read(wt_root.join("UserMissions/m_junc/drive.blk")).unwrap(),
        b"DRIVE_BLK"
    );

    // 5. Switch to Vanilla: strips managed `hangarBlk`, resets `hangar_blk_managed`,
    // and pruning Hangar's `UserMissions/hangar_bg.blk` must NEVER delete `<WT_ROOT>/UserMissions`!
    reconcile_playset(
        None,
        &game_paths,
        &library,
        &mut ledger,
        &idle,
        &ReconcileOptions::default(),
    )
    .unwrap();
    assert!(!ledger.hangar_blk_managed);
    assert!(
        !fs::read_to_string(&config_path)
            .unwrap()
            .contains("hangarBlk"),
        "managed hangarBlk must be stripped on Vanilla rollback"
    );
    assert!(
        wt_root.join("UserMissions").is_dir(),
        "<WT_ROOT>/UserMissions root directory must never be deleted when pruning Hangar files"
    );
}

#[test]
fn two_stage_adopt_scans_all_six_surfaces_and_commits_cleanly() {
    use wingman_config::{DeployMethod, DeployedEntry, ManagedSurface};
    use wingman_mods::{
        AdoptCandidateMetadata, AdoptCommitOptions, AdoptSkipReason, AdoptWarning,
        commit_adopt_candidates, scan_local_game_surfaces,
    };

    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    let uid_a_sights = tmp.path().join("Saves/111111/production/UserSights");
    let uid_b_sights = tmp.path().join("Saves/222222/production/UserSights");
    let legacy_sights = wt_root.join("UserSights");
    fs::create_dir_all(wt_root.join("UserSkins/ManagedSkin")).unwrap();
    fs::create_dir_all(wt_root.join("UserSkins/WrappedSkin/InnerF16")).unwrap();
    fs::create_dir_all(wt_root.join("UserSkins/template_us_m1a2")).unwrap();
    fs::create_dir_all(wt_root.join("sound/mod/nested_bad")).unwrap();
    fs::create_dir_all(wt_root.join("UserMissions/MultiPack")).unwrap();
    fs::create_dir_all(wt_root.join("lang/NewZh")).unwrap();
    fs::create_dir_all(wt_root.join("lang/wt_wingman/ps1")).unwrap();
    fs::create_dir_all(uid_a_sights.join("all_tanks")).unwrap();
    fs::create_dir_all(uid_b_sights.join("all_tanks")).unwrap();
    fs::create_dir_all(uid_b_sights.join("germ_leopard_2a7v/sub")).unwrap();
    fs::create_dir_all(legacy_sights.join("tank_1")).unwrap();
    fs::create_dir_all(legacy_sights.join("tank_2")).unwrap();
    fs::create_dir_all(legacy_sights.join("tank_3")).unwrap();

    // config.blk pointing to active custom hangar
    fs::write(
        wt_root.join("config.blk"),
        "hangarBlk:t=\"island_hangar.blk\"\nsound{\n  enable_mod:b=yes\n}\n",
    )
    .unwrap();
    fs::write(wt_root.join("aces.blk"), "official:b=yes\n").unwrap();

    // 1. Skins: managed, 1-level wrapper (with missing tex), and stock template_* folder
    fs::write(
        wt_root.join("UserSkins/ManagedSkin/m1.blk"),
        "name:t=\"user\"\nreplace_tex{ from:t=\"a*\" to:t=\"a.dds\" }\n",
    )
    .unwrap();
    fs::write(wt_root.join("UserSkins/ManagedSkin/a.dds"), b"DDS").unwrap();
    fs::write(
        wt_root.join("UserSkins/WrappedSkin/InnerF16/f_16c.blk"),
        "name:t=\"user\"\nreplace_tex{ from:t=\"f16_c*\" to:t=\"f16_c.dds\" }\nreplace_tex{ from:t=\"f16_n*\" to:t=\"missing_n.dds\" }\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserSkins/WrappedSkin/InnerF16/f16_c.dds"),
        b"DDS_F16",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserSkins/template_us_m1a2/us_m1a2.blk"),
        "name:t=\"user\"\nreplace_tex{ from:t=\"m1*\" to:t=\"m1.tga\" }\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserSkins/template_us_m1a2/m1.tga"),
        b"TGA_TEMPLATE",
    )
    .unwrap();

    // 2. Sounds: 1 managed bank, 2 domains (Crew + Vws), 1 invalid bank, 1 nested bank
    fs::write(
        wt_root.join("sound/mod/managed_crew.bank"),
        b"RIFF\x10\x00\x00\x00FEV ",
    )
    .unwrap();
    fs::write(
        wt_root.join("sound/mod/_crew_dialogs_ground_zh.bank"),
        b"RIFF\x14\x00\x00\x00FEV CREW",
    )
    .unwrap();
    fs::write(
        wt_root.join("sound/mod/aircraft_vws_zh.bank"),
        b"RIFF\x14\x00\x00\x00FEV VWS!",
    )
    .unwrap();
    fs::write(wt_root.join("sound/mod/corrupt.bank"), b"NOT_A_BANK").unwrap();
    fs::write(
        wt_root.join("sound/mod/nested_bad/misplaced.bank"),
        b"RIFF\x10\x00\x00\x00FEV ",
    )
    .unwrap();

    // 3. Sights:
    //    - UID A has `all_tanks/shared.blk` managed by ledger (ledger.user_sights_dir = UID A)
    //    - UID B has IDENTICAL relative path `all_tanks/shared.blk` (unmanaged! cross-UID test!)
    //      plus a root `loose_root.blk` and nested `germ_leopard_2a7v/sub/nested.blk`
    //    - Legacy `<WT_ROOT>/UserSights` has 3 vehicle folders -> aggregated into 1 structured pack!
    let sight_blk = "thousandth:t=\"nato\"\nlineSizeMult:r=1.0\ndrawLines{}\n";
    fs::write(uid_a_sights.join("all_tanks/shared.blk"), sight_blk).unwrap();
    fs::write(uid_b_sights.join("all_tanks/shared.blk"), sight_blk).unwrap();
    fs::write(uid_b_sights.join("loose_root.blk"), sight_blk).unwrap();
    fs::write(
        uid_b_sights.join("germ_leopard_2a7v/sub/nested.blk"),
        sight_blk,
    )
    .unwrap();
    fs::write(legacy_sights.join("tank_1/s1.blk"), sight_blk).unwrap();
    fs::write(legacy_sights.join("tank_2/s2.blk"), sight_blk).unwrap();
    fs::write(legacy_sights.join("tank_3/s3.blk"), sight_blk).unwrap();

    // 4. Missions: loose `.blk` + companion `usr_*.csv`, plus multi-`.blk` subfolder
    fs::write(
        wt_root.join("UserMissions/polygon_solo.blk"),
        "mission_settings{ mission{ name:t=\"polygon_solo\" } }\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserMissions/usr_polygon_solo.csv"),
        "<ID|readonly|noverify>;<English>\nmissions/polygon_solo;Polygon Solo\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserMissions/MultiPack/m1.blk"),
        "mission_settings{ mission{ name:t=\"m1\" } }\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserMissions/MultiPack/m2.blk"),
        "mission_settings{ mission{ name:t=\"m2\" } }\n",
    )
    .unwrap();

    // 5. Hangars: active `island_hangar.blk` with sibling `island_hangar_m.blk`, plus another hangar
    fs::write(
        wt_root.join("island_hangar.blk"),
        "hangarMission:t=\"island_hangar_m.blk\"\ncameraPlanes:p2=1,1000\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("island_hangar_m.blk"),
        "mission_settings{ mission{ name:t=\"hangar_m\" } }\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("alt_hangar.blk"),
        "cameraPlanes:p2=1,2000\ndof_near_settings{}\n",
    )
    .unwrap();

    // 6. Localization: official + wt_wingman managed + third-party Paradigm A `NewZh`
    fs::write(
        wt_root.join("lang/localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/wt_wingman/ps1/ps1_menu.csv\"\r\n  file:t=\"%lang/NewZh/NewZh_units.csv\"\r\n}\r\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("lang/wt_wingman/ps1/ps1_menu.csv"),
        "<ID|readonly|noverify>;<Chinese>\nk;v\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("lang/NewZh/NewZh_units.csv"),
        "<ID|readonly|noverify>;<Chinese>\nus_m1a2;艾布拉姆斯\n",
    )
    .unwrap();

    // Ledger tracking ManagedSkin, managed_crew.bank, and UID A's `all_tanks/shared.blk`
    let mut ledger = DeploymentLedger {
        game_dir: Some(wt_root.clone()),
        user_sights_dir: Some(uid_a_sights.clone()),
        managed_blk_entries: vec!["%lang/wt_wingman/ps1/ps1_menu.csv".into()],
        ..DeploymentLedger::default()
    };
    ledger
        .record_entry(DeployedEntry {
            relative_path: PathBuf::from("UserSkins/ManagedSkin"),
            surface: ManagedSurface::UserSkins,
            mod_id: "skin-managed".into(),
            method: DeployMethod::Copy,
            byte_size: 10,
            deployed_at: 1,
            is_dir: true,
            source_path: None,
            source_mtime_secs: None,
        })
        .unwrap();
    ledger
        .record_entry(DeployedEntry {
            relative_path: PathBuf::from("sound/mod/managed_crew.bank"),
            surface: ManagedSurface::SoundMod,
            mod_id: "snd-managed".into(),
            method: DeployMethod::Copy,
            byte_size: 10,
            deployed_at: 1,
            is_dir: false,
            source_path: None,
            source_mtime_secs: None,
        })
        .unwrap();
    ledger
        .record_entry(DeployedEntry {
            relative_path: PathBuf::from("UserSights/all_tanks/shared.blk"),
            surface: ManagedSurface::UserSights,
            mod_id: "sight-managed".into(),
            method: DeployMethod::Copy,
            byte_size: 10,
            deployed_at: 1,
            is_dir: false,
            source_path: None,
            source_mtime_secs: None,
        })
        .unwrap();

    let game_paths = GamePaths::new(wt_root.clone());
    let mut library = ModLibrary::default();
    let report = scan_local_game_surfaces(
        Some(&game_paths),
        &[
            uid_a_sights.clone(),
            uid_b_sights.clone(),
            legacy_sights.clone(),
            uid_b_sights.clone(), // duplicate input dir must be deduplicated
        ],
        &library,
        &ledger,
        None,
    )
    .unwrap();

    assert_eq!(report.scanned_user_sights_dirs.len(), 3);
    assert_eq!(
        report.active_hangar_blk.as_deref(),
        Some("island_hangar.blk")
    );

    // Skins: ManagedSkin skipped, WrappedSkin unwrapped with missing texture warning, template_* unchecked
    let skins = report.candidates_by_kind(ModKind::Skin);
    assert_eq!(skins.len(), 2);
    let wrapped = skins
        .iter()
        .find(|c| c.display_name == "WrappedSkin")
        .expect("WrappedSkin detected");
    assert!(wrapped.selected_by_default);
    assert!(wrapped.warnings.iter().any(|w| matches!(
        w,
        AdoptWarning::MissingSkinTextures { missing } if missing == &vec!["missing_n.dds".to_string()]
    )));
    let tpl = skins
        .iter()
        .find(|c| c.display_name == "template_us_m1a2")
        .expect("template skin detected");
    assert!(!tpl.selected_by_default);
    assert!(tpl.warnings.contains(&AdoptWarning::TemplateSkinFolder));

    // Sounds: grouped into Crew + VWS (never "sound/mod (Adopted)"), invalid & nested warnings emitted
    let sounds = report.candidates_by_kind(ModKind::Sound);
    assert_eq!(sounds.len(), 2);
    assert!(
        sounds
            .iter()
            .all(|c| c.display_name != "sound/mod (Adopted)")
    );
    assert!(sounds.iter().any(|c| matches!(
        &c.metadata,
        AdoptCandidateMetadata::Sound { domain_tags, .. } if domain_tags.contains(&SoundDomainTag::Crew)
    )));
    assert!(sounds.iter().any(|c| matches!(
        &c.metadata,
        AdoptCandidateMetadata::Sound { domain_tags, .. } if domain_tags.contains(&SoundDomainTag::Vws)
    )));
    assert!(sounds.iter().any(|c| c.warnings.iter().any(|w| matches!(
        w,
        AdoptWarning::InvalidBankFiles { files } if files.contains(&"corrupt.bank".to_string())
    ))));
    assert!(sounds.iter().any(|c| c.warnings.iter().any(|w| matches!(
        w,
        AdoptWarning::NestedSoundBankFiles { files } if files.iter().any(|f| f.ends_with("misplaced.bank"))
    ))));

    // Sights: UID A's `shared.blk` skipped by ledger; UID B's `shared.blk`, `loose_root.blk`, and
    // nested `germ_leopard_2a7v/sub/nested.blk` ALL detected; legacy 3-vehicle root aggregated into 1 pack!
    let sights = report.candidates_by_kind(ModKind::Sight);
    assert_eq!(
        sights.len(),
        4,
        "expected 3 from UID B + 1 aggregated legacy pack, got {sights:?}"
    );
    assert!(sights.iter().any(|c| c.display_name == "shared"
        && c.source_path == uid_b_sights.join("all_tanks/shared.blk")));
    assert!(sights.iter().any(|c| c.display_name == "loose_root"));
    assert!(sights.iter().any(|c| matches!(
        &c.metadata,
        AdoptCandidateMetadata::Sight { blk_files, has_usersights_structure: true, .. }
            if blk_files.iter().any(|b| b == "germ_leopard_2a7v/sub/nested.blk")
    )));
    let agg = sights
        .iter()
        .find(|c| {
            matches!(
                &c.metadata,
                AdoptCandidateMetadata::Sight {
                    is_aggregated_pack: true,
                    ..
                }
            )
        })
        .expect("3-vehicle legacy UserSights aggregated into 1 pack");
    if let AdoptCandidateMetadata::Sight {
        vehicle_targets,
        blk_files,
        ..
    } = &agg.metadata
    {
        assert_eq!(vehicle_targets.len(), 3);
        assert_eq!(blk_files.len(), 3);
    }

    // Missions: loose `.blk` bound with companion `usr_polygon_solo.csv` + MultiPack subfolder
    let missions = report.candidates_by_kind(ModKind::Mission);
    assert_eq!(missions.len(), 2);
    let solo = missions
        .iter()
        .find(|c| c.display_name == "polygon_solo")
        .expect("solo mission");
    assert!(matches!(
        &solo.metadata,
        AdoptCandidateMetadata::Mission { companion_csvs, .. }
            if companion_csvs == &vec!["usr_polygon_solo.csv".to_string()]
    ));
    let multi = missions
        .iter()
        .find(|c| c.display_name == "MultiPack")
        .expect("MultiPack mission");
    assert!(matches!(
        &multi.metadata,
        AdoptCandidateMetadata::Mission { mission_blks, .. } if mission_blks.len() == 2
    ));

    // Hangars: active `island_hangar` first with sibling `island_hangar_m.blk`, official `aces.blk` skipped
    let hangars = report.candidates_by_kind(ModKind::Hangar);
    assert_eq!(hangars.len(), 2);
    assert_eq!(hangars[0].display_name, "island_hangar");
    assert!(matches!(
        &hangars[0].metadata,
        AdoptCandidateMetadata::Hangar {
            is_active_in_config: true,
            mission_blk: Some(m),
            ..
        } if m == "island_hangar_m.blk"
    ));
    assert!(report.skipped.iter().any(|s| {
        s.reason == AdoptSkipReason::OfficialGameFile && s.path == wt_root.join("aces.blk")
    }));

    // Localization: third-party `NewZh` detected, `wt_wingman/` skipped
    let locs = report.candidates_by_kind(ModKind::Localization);
    assert_eq!(locs.len(), 1);
    assert_eq!(locs[0].display_name, "NewZh");

    // Stage 2: Commit default-selected candidates -> copies into library/ without mutating <WT_ROOT>
    let data_paths = DataPaths::from_root(tmp.path().join("Data"));
    let default_ids = report.default_selected_ids();
    let commit = commit_adopt_candidates(
        &report,
        &default_ids,
        &data_paths,
        &mut library,
        &AdoptCommitOptions {
            current_game_version: Some("2.43.0.10".into()),
            auto_add_match_exp_class: false,
        },
    )
    .unwrap();
    assert!(commit.failed.is_empty());
    assert_eq!(library.skins.len(), 1);
    assert_eq!(library.sounds.len(), 2);
    assert_eq!(library.sights.len(), 4);
    assert_eq!(library.missions.len(), 2);
    assert_eq!(library.hangars.len(), 2);
    assert_eq!(commit.loc_candidates.len(), 1);
    assert_eq!(commit.loc_candidates[0].display_name, "NewZh");

    // Re-scanning after commit omits already-adopted identical candidates (moving them into
    // `skipped` with `AdoptSkipReason::AlreadyInLibrary`), leaving only non-adopted items
    // (the stock `template_*` skin folder and the third-party localization overlay).
    let rescan = scan_local_game_surfaces(
        Some(&game_paths),
        &[
            uid_a_sights.clone(),
            uid_b_sights.clone(),
            legacy_sights.clone(),
        ],
        &library,
        &ledger,
        None,
    )
    .unwrap();
    let rescan_non_loc: Vec<_> = rescan
        .candidates
        .iter()
        .filter(|c| c.kind != ModKind::Localization)
        .collect();
    assert_eq!(
        rescan_non_loc.len(),
        1,
        "only the unadopted template skin should remain as a non-localization candidate, got: {:?}",
        rescan_non_loc
            .iter()
            .map(|c| (&c.kind, &c.display_name))
            .collect::<Vec<_>>()
    );
    assert_eq!(rescan_non_loc[0].kind, ModKind::Skin);
    assert_eq!(rescan_non_loc[0].display_name, "template_us_m1a2");
    assert!(!rescan_non_loc[0].selected_by_default);

    let skipped_in_library: Vec<_> = rescan
        .skipped
        .iter()
        .filter(|s| s.reason == AdoptSkipReason::AlreadyInLibrary)
        .collect();
    // 1 skin + 2 sound groups + 4 sights + 2 missions + 2 hangars = 11 adopted candidates
    assert_eq!(skipped_in_library.len(), 11);

    // Modifying a local file's content changes its fingerprint, so it resurfaces as a candidate
    // (still flagged by name/path match and unchecked by default, rather than silently hidden).
    fs::write(
        uid_b_sights.join("loose_root.blk"),
        "crosshairHorVertSize:p2=4,3\ncrosshairDistHorSizeMain:p2=0.04,0.02\n",
    )
    .unwrap();
    let rescan_modified = scan_local_game_surfaces(
        Some(&game_paths),
        &[uid_a_sights, uid_b_sights, legacy_sights],
        &library,
        &ledger,
        Some(ModKind::Sight),
    )
    .unwrap();
    assert_eq!(rescan_modified.candidates.len(), 1);
    assert_eq!(rescan_modified.candidates[0].display_name, "loose_root");
    assert!(!rescan_modified.candidates[0].selected_by_default);
}

#[test]
fn adopt_sights_skips_tank_sight_presets_and_flags_stock_sight_1_templates() {
    use wingman_config::{DeploymentLedger, ModKind, ModLibrary};
    use wingman_mods::{AdoptSkipReason, AdoptWarning, scan_local_game_surfaces};

    let tmp = tempfile::tempdir().unwrap();
    let sights_root = tmp
        .path()
        .join("Documents/My Games/WarThunder/Saves/107443032/production/UserSights");

    // 1. Official built-in Sight Settings presets directory (`tank_sight_presets/`) — even if a
    //    preset contains `rangefinder*` properties, it must be skipped as `OfficialGameFile` and
    //    never counted as a vehicle folder or adopted.
    let presets_dir = sights_root.join("tank_sight_presets");
    fs::create_dir_all(&presets_dir).unwrap();
    fs::write(
        presets_dir.join("1.blk"),
        "crosshair:t=\"sight\"\ncrosshairColor:c=20, 255, 0, 255\nrangefinderTextScale:r=0.7\nbulletType{\n  visible:b=no\n}\n",
    )
    .unwrap();

    // 2. Unmodified stock `sight_1.blk` grid template (no drawLines/drawCircles/drawTexts/drawQuads)
    //    in two vehicles -> must be flagged with `TemplateSightFile` and `selected_by_default = false`.
    let stock_template_blk = "crosshairHorVertSize:p2=3, 2\nrangefinderProgressBarColor1:c=0, 255, 0, 64\ndrawCentralLineVert:b=yes\ncrosshair_distances{\n  distance:p3=400, 4, 0\n}\n";
    fs::create_dir_all(sights_root.join("ussr_t_72b3")).unwrap();
    fs::write(
        sights_root.join("ussr_t_72b3/sight_1.blk"),
        stock_template_blk,
    )
    .unwrap();

    // 3. Customized `sight_1.blk` WITH custom drawLines geometry -> NOT a stock template, stays
    //    `selected_by_default = true`.
    let custom_sight_1_blk = format!(
        "{stock_template_blk}drawLines{{\n  line {{ line:p4=-0.02, 0, 0.02, 0; move:b=no; thousandth:b=yes; }}\n}}\n"
    );
    fs::create_dir_all(sights_root.join("ussr_t_80bvm")).unwrap();
    fs::write(
        sights_root.join("ussr_t_80bvm/sight_1.blk"),
        &custom_sight_1_blk,
    )
    .unwrap();

    let library = ModLibrary::default();
    let ledger = DeploymentLedger::default();
    let report = scan_local_game_surfaces(
        None,
        std::slice::from_ref(&sights_root),
        &library,
        &ledger,
        Some(ModKind::Sight),
    )
    .unwrap();

    // `tank_sight_presets` must be skipped as `OfficialGameFile` and NOT trigger >=3 aggregation.
    assert!(
        report.skipped.iter().any(|s| {
            s.kind == ModKind::Sight
                && s.reason == AdoptSkipReason::OfficialGameFile
                && s.path == presets_dir
        }),
        "expected tank_sight_presets to be skipped as OfficialGameFile, got {:?}",
        report.skipped
    );
    assert_eq!(
        report.candidates.len(),
        2,
        "expected exactly 2 vehicle sights (no tank_sight_presets), got {:?}",
        report.candidates
    );

    let stock_cand = report
        .candidates
        .iter()
        .find(|c| c.source_path == sights_root.join("ussr_t_72b3/sight_1.blk"))
        .expect("stock sight_1.blk candidate");
    assert!(!stock_cand.selected_by_default);
    assert!(
        stock_cand
            .warnings
            .contains(&AdoptWarning::TemplateSightFile)
    );

    let custom_cand = report
        .candidates
        .iter()
        .find(|c| c.source_path == sights_root.join("ussr_t_80bvm/sight_1.blk"))
        .expect("customized sight_1.blk candidate");
    assert!(custom_cand.selected_by_default);
    assert!(
        !custom_cand
            .warnings
            .contains(&AdoptWarning::TemplateSightFile)
    );

    // 4. Aggregated multi-vehicle root where ALL >=3 vehicle folders only hold unmodified stock
    //    `sight_1.blk` templates -> aggregated pack must be flagged `TemplateSightFile` and
    //    `selected_by_default = false`.
    let all_stock_root = tmp
        .path()
        .join("Documents/My Games/WarThunder/Saves/999999/production/UserSights");
    for veh in ["us_m1a2_abrams", "germ_leopard_2a7v", "ussr_t_90m"] {
        fs::create_dir_all(all_stock_root.join(veh)).unwrap();
        fs::write(
            all_stock_root.join(veh).join("sight_1.blk"),
            stock_template_blk,
        )
        .unwrap();
    }
    let agg_report = scan_local_game_surfaces(
        None,
        std::slice::from_ref(&all_stock_root),
        &library,
        &ledger,
        Some(ModKind::Sight),
    )
    .unwrap();
    assert_eq!(agg_report.candidates.len(), 1);
    let agg = &agg_report.candidates[0];
    assert_eq!(agg.display_name, "UserSights Pack (999999)");
    assert!(!agg.selected_by_default);
    assert!(agg.warnings.contains(&AdoptWarning::TemplateSightFile));
}
