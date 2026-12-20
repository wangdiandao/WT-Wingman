use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

use encoding_rs::GB18030;
use tempfile::TempDir;
use wingman_config::{
    DataPaths, DeploymentLedger, ModLibrary, Playset, SoundDomainTag, SoundModRecord,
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
