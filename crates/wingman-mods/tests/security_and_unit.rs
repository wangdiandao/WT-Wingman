use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

use encoding_rs::GB18030;
use tempfile::TempDir;
use wingman_config::{
    DataPaths, DeployStrategy, DeploymentLedger, LocModRecord, LocParadigm, ModLibrary, Playset,
    SightRecord, SightScope, SkinRecord, SoundDomainTag, SoundModRecord,
};
use wingman_game::GamePaths;
use wingman_mods::{
    ArchiveFormat, ExtractBudget, ModKind, ModsError, ReconcileOptions, RejectedReason,
    SecurityViolation, SniffOutcome, SniffWarning, VariantMetadata, classify_bank_domain,
    compute_sound_conflicts, detect_source_format, extract_source, import_from_path,
    reconcile_playset, sanitize_archive_path, scan_and_adopt_user_skins, sniff_path,
    sniff_path_with_budget,
};
use wingman_sys::MockProcessChecker;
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
        }],
        tga_texture_count: 0,
        missing_textures: vec![],
        extension_mismatches: vec![],
        total_replacements: 1,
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
