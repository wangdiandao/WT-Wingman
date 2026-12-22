use std::fs;
use std::path::Path;

use tempfile::TempDir;
use wingman_core::{
    CommitImportOptions, CoreError, DataPaths, HangarParamPatch, LocValidationKind, ModKind,
    SightParamPatch, SightScope, WingmanCore,
};
use wingman_sys::MockProcessChecker;

/// Builds a minimal valid RIFF/FEV FMOD Studio `.bank` header with the given `format_version`.
fn make_fmod_bank(format_version: u32) -> Vec<u8> {
    // RIFF <size> FEV  + FMT  <chunk_size=8> <format_version:u32 LE> <compat:u32 LE>
    let mut buf = Vec::new();
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&20u32.to_le_bytes());
    buf.extend_from_slice(b"FEV ");
    buf.extend_from_slice(b"FMT ");
    buf.extend_from_slice(&8u32.to_le_bytes());
    buf.extend_from_slice(&format_version.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf
}

fn setup_fake_game_dir(root: &Path) {
    fs::create_dir_all(root.join("win64")).unwrap();
    fs::create_dir_all(root.join("UserSkins")).unwrap();
    fs::create_dir_all(root.join("UserSights")).unwrap();
    fs::create_dir_all(root.join("UserMissions")).unwrap();
    fs::create_dir_all(root.join("sound")).unwrap();
    fs::create_dir_all(root.join("lang")).unwrap();
    fs::write(root.join("win64").join("aces.exe"), b"MZ").unwrap();
    fs::write(
        root.join("config.blk"),
        "graphics {\r\n  texquality:t=\"high\"\r\n}\r\nsound {\r\n  enable_mod:b=no\r\n}\r\ndebug {\r\n  testLocalization:b=no\r\n}\r\n",
    )
    .unwrap();
    fs::write(
        root.join("lang").join("localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n}\r\n",
    )
    .unwrap();
    fs::write(
        root.join("lang").join("menu.csv"),
        "<ID|readonly|noverify>;<English>;<Chinese>;<TChinese>\r\n\
         menu/kill;Destroyed {target} (%d);击毁 {target} (%d);\r\n\
         menu/ok;OK;确定;\r\n",
    )
    .unwrap();
    fs::write(
        root.join("sound").join("masterbank.bank"),
        make_fmod_bank(140),
    )
    .unwrap();
}

fn open_test_core(tmp: &TempDir) -> (WingmanCore<MockProcessChecker>, std::path::PathBuf) {
    let game_dir = tmp.path().join("WarThunder");
    setup_fake_game_dir(&game_dir);
    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let mut core = WingmanCore::open_with_process_checker(data_paths, MockProcessChecker::idle())
        .expect("open core");
    core.set_game_dir(game_dir.clone()).expect("set game dir");
    let primary_sights = game_dir.join("UserSights");
    core.set_user_sights_dir(Some(primary_sights));
    (core, game_dir)
}

#[test]
fn skins_orphan_clean_clone_and_generic_blk_edit() {
    let tmp = TempDir::new().unwrap();
    let (mut core, game_dir) = open_test_core(&tmp);

    let ps_id = core.create_playset("SkinsTest").unwrap().id;
    core.switch_playset(Some(ps_id.clone())).unwrap();

    // Create a skin package with one referenced texture and one orphan texture.
    let src_skin = tmp.path().join("src_skin");
    fs::create_dir_all(&src_skin).unwrap();
    fs::write(
        src_skin.join("f_16a.blk"),
        "name:t=\"user\"\r\nreplace_tex {\r\n  from:t=\"f_16a_c*\"\r\n  to:t=\"f_16a_c.dds\"\r\n}\r\n",
    )
    .unwrap();
    fs::write(src_skin.join("f_16a_c.dds"), b"DDS_USED_DATA_1234").unwrap();
    fs::write(
        src_skin.join("unused_orphan.dds"),
        b"DDS_ORPHAN_GARBAGE_99999",
    )
    .unwrap();

    let sniff = core.sniff_path(&src_skin).unwrap();
    let commit = core
        .commit_import(
            &sniff,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap();
    let skin_id = commit.import_report.imported[0].id().to_owned();

    // Clean orphan texture
    let clean_report = core.clean_skin_orphan_textures(&skin_id).unwrap();
    assert_eq!(clean_report.removed_count, 1);
    assert!(clean_report.freed_bytes > 0);
    let details_after = core.inspect_skin(&skin_id).unwrap();
    assert!(details_after.orphan_textures.is_empty());

    // Clone skin .blk for another vehicle
    let cloned_blk = core
        .clone_skin_for_vehicle(&skin_id, "f_16a.blk", "f_16c_block_50")
        .unwrap();
    assert_eq!(cloned_blk, "f_16c_block_50.blk");
    let rec = core.store().library.get_skin(&skin_id).unwrap();
    assert!(rec.blk_files.iter().any(|b| b == "f_16c_block_50.blk"));
    assert!(rec.vehicle_ids.iter().any(|v| v == "f_16c_block_50"));

    // Read & save generic .blk text (and reject invalid syntax / traversal)
    let raw_blk = core
        .read_mod_blk_text(ModKind::Skin, &skin_id, "f_16c_block_50.blk")
        .unwrap();
    assert!(raw_blk.contains("f_16a_c.dds"));

    assert!(
        core.read_mod_blk_text(ModKind::Skin, &skin_id, "../escape.blk")
            .is_err()
    );
    assert!(
        core.save_mod_blk_text(ModKind::Skin, &skin_id, "f_16c_block_50.blk", "broken {")
            .is_err()
    );

    let updated_blk = "name:t=\"user\"\r\nreplace_tex {\r\n  from:t=\"f_16c_c*\"\r\n  to:t=\"f_16a_c.dds\"\r\n}\r\n";
    core.save_mod_blk_text(ModKind::Skin, &skin_id, "f_16c_block_50.blk", updated_blk)
        .unwrap();
    let re_read = core
        .read_mod_blk_text(ModKind::Skin, &skin_id, "f_16c_block_50.blk")
        .unwrap();
    assert!(re_read.contains("f_16c_c*"));

    // Verify deployed skin folder contains the cloned & edited .blk
    let folder_name = core
        .store()
        .library
        .get_skin(&skin_id)
        .unwrap()
        .effective_deploy_folder()
        .to_owned();
    let deployed_blk = game_dir
        .join("UserSkins")
        .join(folder_name)
        .join("f_16c_block_50.blk");
    assert!(deployed_blk.is_file());
    assert!(
        fs::read_to_string(&deployed_blk)
            .unwrap()
            .contains("f_16c_c*")
    );
}

#[test]
fn sounds_fmod_version_metadata_and_atomic_pair_toggle() {
    let tmp = TempDir::new().unwrap();
    let (mut core, _game_dir) = open_test_core(&tmp);

    // Game masterbank.bank has FMOD format version 140.
    assert_eq!(core.snapshot().sounds.game_fmod_version, Some(140));

    let ps_id = core.create_playset("SoundTest").unwrap().id;
    core.switch_playset(Some(ps_id.clone())).unwrap();

    // Sound mod A: compatible FMOD 138, has paired banks + zh locale + masterbank.
    let src_snd_a = tmp.path().join("snd_a");
    fs::create_dir_all(&src_snd_a).unwrap();
    fs::write(src_snd_a.join("masterbank.bank"), make_fmod_bank(138)).unwrap();
    fs::write(
        src_snd_a.join("_crew_dialogs_ground_zh.bank"),
        make_fmod_bank(138),
    )
    .unwrap();
    fs::write(
        src_snd_a.join("_crew_dialogs_ground_zh.assets.bank"),
        make_fmod_bank(138),
    )
    .unwrap();

    let sniff_a = core.sniff_path(&src_snd_a).unwrap();
    let commit_a = core
        .commit_import(
            &sniff_a,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap();
    let snd_a_id = commit_a.import_report.imported[0].id().to_owned();

    // Sound mod B: incompatible FMOD 150 (> game's 140).
    let src_snd_b = tmp.path().join("snd_b");
    fs::create_dir_all(&src_snd_b).unwrap();
    fs::write(src_snd_b.join("tanks_weapons.bank"), make_fmod_bank(150)).unwrap();

    let sniff_b = core.sniff_path(&src_snd_b).unwrap();
    let commit_b = core
        .commit_import(
            &sniff_b,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap();
    let snd_b_id = commit_b.import_report.imported[0].id().to_owned();

    let snap = core.snapshot();
    let item_a = snap
        .sounds
        .items
        .iter()
        .find(|i| i.record.id == snd_a_id)
        .unwrap();
    assert_eq!(item_a.fmod_format_version, Some(138));
    assert!(!item_a.fmod_incompatible);
    assert!(item_a.has_masterbank);
    assert!(item_a.locales.iter().any(|l| l == "zh"));

    let item_b = snap
        .sounds
        .items
        .iter()
        .find(|i| i.record.id == snd_b_id)
        .unwrap();
    assert_eq!(item_b.fmod_format_version, Some(150));
    assert!(item_b.fmod_incompatible);

    // Toggling `.bank` disables its `.assets.bank` partner atomically.
    core.set_sound_bank_disabled_in_playset(
        &ps_id,
        &snd_a_id,
        "_crew_dialogs_ground_zh.bank",
        true,
    )
    .unwrap();
    let snap2 = core.snapshot();
    let item_a2 = snap2
        .sounds
        .items
        .iter()
        .find(|i| i.record.id == snd_a_id)
        .unwrap();
    assert!(
        item_a2
            .disabled_banks
            .iter()
            .any(|b| b.eq_ignore_ascii_case("_crew_dialogs_ground_zh.bank"))
    );
    assert!(
        item_a2
            .disabled_banks
            .iter()
            .any(|b| b.eq_ignore_ascii_case("_crew_dialogs_ground_zh.assets.bank"))
    );
    assert!(snap2.sounds.pair_mismatches.is_empty());
}

#[test]
fn sights_extra_dirs_param_patch_and_conflict_projection() {
    let tmp = TempDir::new().unwrap();
    let (mut core, game_dir) = open_test_core(&tmp);

    let extra_sights = tmp.path().join("Saves_Alt").join("UserSights");
    fs::create_dir_all(&extra_sights).unwrap();
    core.set_extra_user_sights_dirs(vec![extra_sights.clone()])
        .unwrap();
    assert_eq!(
        core.snapshot().settings.settings.extra_user_sights_dirs,
        vec![extra_sights.clone()]
    );

    let ps_id = core.create_playset("SightsTest").unwrap().id;
    core.switch_playset(Some(ps_id.clone())).unwrap();

    // Two bare sights with the same `.blk` filename targeting `all_tanks` -> conflict!
    let src_s1 = tmp.path().join("sight_one");
    let src_s2 = tmp.path().join("sight_two");
    fs::create_dir_all(&src_s1).unwrap();
    fs::create_dir_all(&src_s2).unwrap();
    let sight_blk = "crosshairHorVertSize:p2=3, 2\r\nfontSizeMult:r=1.0\r\nlineSizeMult:r=1.0\r\nmatchExpClass {\r\n  exp_tank:b=yes\r\n}\r\n";
    fs::write(src_s1.join("shared_reticle.blk"), sight_blk).unwrap();
    fs::write(src_s2.join("shared_reticle.blk"), sight_blk).unwrap();

    let sniff1 = core.sniff_path(&src_s1).unwrap();
    let id1 = core
        .commit_import(
            &sniff1,
            vec![],
            CommitImportOptions {
                sight_scope_override: Some(SightScope::AllTanks),
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_owned();

    let sniff2 = core.sniff_path(&src_s2).unwrap();
    let _id2 = core
        .commit_import(
            &sniff2,
            vec![],
            CommitImportOptions {
                sight_scope_override: Some(SightScope::AllTanks),
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_owned();

    // Sight conflicts projected into SightsSlice
    let snap = core.snapshot();
    assert_eq!(snap.sights.sight_conflicts.len(), 1);
    assert_eq!(
        snap.sights.sight_conflicts[0].blk_name,
        "shared_reticle.blk"
    );

    // Patch sight params and verify reconciliation updates both primary and extra UserSights dirs
    core.patch_sight_params(
        &id1,
        "shared_reticle.blk",
        &SightParamPatch {
            font_size_mult: Some(1.75),
            crosshair_color: Some([255, 0, 128, 255]),
            ..Default::default()
        },
    )
    .unwrap();

    let primary_deployed = game_dir
        .join("UserSights")
        .join("all_tanks")
        .join("shared_reticle.blk");
    let extra_deployed = extra_sights.join("all_tanks").join("shared_reticle.blk");
    assert!(primary_deployed.is_file());
    assert!(extra_deployed.is_file());
    let deployed_text = fs::read_to_string(&extra_deployed).unwrap();
    assert!(deployed_text.contains("1.75"));
    assert!(deployed_text.contains("255, 0, 128, 255"));
}

#[test]
fn loc_validation_base_staleness_copy_column_and_export() {
    let tmp = TempDir::new().unwrap();
    let (mut core, game_dir) = open_test_core(&tmp);

    let ps_id = core.create_playset("LocTest").unwrap().id;
    core.switch_playset(Some(ps_id.clone())).unwrap();

    // Freshly loaded base is not stale.
    assert!(!core.snapshot().localization.base_stale);

    // Validation detects missing placeholder and unclosed color tag.
    let issues = core.validate_loc_entry_text(
        "menu.csv",
        "menu/kill",
        "Chinese",
        "<color=#ff0000>击毁目标",
    );
    assert!(
        issues
            .iter()
            .any(|i| matches!(i.kind, LocValidationKind::UnclosedColorTag { .. }))
    );
    assert!(
        issues
            .iter()
            .any(|i| matches!(i.kind, LocValidationKind::MissingPlaceholder { .. }))
    );

    // Set an override in Chinese, copy column to TChinese, and export as Paradigm A pack.
    core.set_loc_entry(
        &ps_id,
        "menu.csv",
        "menu/ok",
        "Chinese",
        "确认\u{200B}按钮".to_owned(),
        "Manual",
    )
    .unwrap();
    let copied = core
        .copy_loc_language_column(Some(&ps_id), "Chinese", "TChinese", true)
        .unwrap();
    assert_eq!(copied, 1);

    let export_dir = tmp.path().join("exported_pack");
    let export_report = core
        .export_loc_workspace_as_pack(Some(&ps_id), "MyCustomLoc", &export_dir)
        .unwrap();
    assert!(export_report.blk_path.is_file());
    assert_eq!(export_report.total_entries_written, 1);
    assert_eq!(export_report.total_cells_written, 2);

    // Mutating official base CSV on disk triggers `base_stale = true` on next snapshot rebuild.
    fs::write(
        game_dir.join("lang").join("menu.csv"),
        "<ID|readonly|noverify>;<English>;<Chinese>;<TChinese>\r\n\
         menu/kill;Destroyed {target} (%d);击毁 {target} (%d);\r\n\
         menu/ok;OK;确定;\r\n\
         menu/new;New;新增;\r\n",
    )
    .unwrap();
    core.set_loc_entry(
        &ps_id,
        "menu.csv",
        "menu/ok",
        "English",
        "Confirm".to_owned(),
        "Manual",
    )
    .unwrap();
    assert!(core.snapshot().localization.base_stale);

    // Refreshing base clears staleness.
    core.refresh_loc_base();
    assert!(!core.snapshot().localization.base_stale);
}

#[test]
fn hangars_missions_adopt_patch_and_inspect() {
    let tmp = TempDir::new().unwrap();
    let (mut core, game_dir) = open_test_core(&tmp);

    // Place an unmanaged custom hangar in <WT_ROOT> and point config.blk to it.
    fs::write(
        game_dir.join("my_custom_hangar.blk"),
        "level:t=\"levels/hangar_field.bin\"\r\ncameraPlanes:p2=0.1, 1000.0\r\nenv:t=\"Day\"\r\n",
    )
    .unwrap();
    fs::write(
        game_dir.join("config.blk"),
        "hangarBlk:t=\"my_custom_hangar.blk\"\r\nsound {\r\n  enable_mod:b=no\r\n}\r\n",
    )
    .unwrap();
    core.refresh_environment();

    let adopted = core
        .adopt_existing_hangars()
        .unwrap()
        .expect("should adopt hangar");
    assert_eq!(adopted.entry_blk, "my_custom_hangar.blk");

    // Patch hangar params
    core.patch_hangar_params(
        &adopted.id,
        &HangarParamPatch {
            dof_near_amount: Some(0.0),
            env: Some("Sunset".to_owned()),
            weather: Some("cloudy".to_owned()),
            ..Default::default()
        },
    )
    .unwrap();
    let hangar_blk_text = core
        .read_mod_blk_text(ModKind::Hangar, &adopted.id, &adopted.entry_blk)
        .unwrap();
    assert!(hangar_blk_text.contains("Sunset"));
    assert!(hangar_blk_text.contains("cloudy"));

    // Import a mission with a player unit and an imported sub-.blk
    let src_mission = tmp.path().join("src_mission");
    fs::create_dir_all(&src_mission).unwrap();
    fs::write(
        src_mission.join("duel.blk"),
        "selected_tag:t=\"\"\r\n\
         mission_settings {\r\n\
           player {\r\n\
             army:i=1\r\n\
             wing:t=\"player_01\"\r\n\
           }\r\n\
           mission {\r\n\
             type:t=\"singleMission\"\r\n\
             level:t=\"levels/avg_poland.bin\"\r\n\
             locName:t=\"missions/duel/name\"\r\n\
           }\r\n\
         }\r\n\
         imports {\r\n\
           import_record {\r\n\
             file:t=\"sub_triggers.blk\"\r\n\
           }\r\n\
         }\r\n\
         units {\r\n\
           armada {\r\n\
             name:t=\"player_01\"\r\n\
             unit_class:t=\"f_16a_block_10\"\r\n\
           }\r\n\
         }\r\n",
    )
    .unwrap();

    let sniff = core.sniff_path(&src_mission).unwrap();
    let mission_id = core
        .commit_import(&sniff, vec![], CommitImportOptions::default())
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_owned();

    let details = core.inspect_mission(&mission_id, None).unwrap();
    assert_eq!(details.player_unit_class.as_deref(), Some("f_16a_block_10"));
    assert!(
        details
            .missing_assets
            .iter()
            .any(|a| a == "sub_triggers.blk")
    );

    // Replace player vehicle and re-inspect
    core.replace_mission_player_vehicle(&mission_id, "duel.blk", "su_27sm")
        .unwrap();
    let details2 = core.inspect_mission(&mission_id, None).unwrap();
    assert_eq!(details2.player_unit_class.as_deref(), Some("su_27sm"));
}

#[test]
fn maintenance_config_restore_backup_roundtrip_and_diagnostics() {
    let tmp = TempDir::new().unwrap();
    let (mut core, game_dir) = open_test_core(&tmp);

    // Enable testLocalization -> creates config.blk.wt-wingman.bak and sets testLocalization:b=yes
    core.enable_test_localization().unwrap();
    assert_eq!(
        core.snapshot()
            .overview
            .config_blk
            .as_ref()
            .unwrap()
            .switches
            .test_localization,
        Some(true)
    );

    // Restore config.blk backup -> reverts testLocalization back to no
    core.restore_config_blk_backup().unwrap();
    assert_eq!(
        core.snapshot()
            .overview
            .config_blk
            .as_ref()
            .unwrap()
            .switches
            .test_localization,
        Some(false)
    );
    assert!(
        fs::read_to_string(game_dir.join("config.blk"))
            .unwrap()
            .contains("testLocalization:b=no")
    );

    // Create a playset, export config backup zip, delete playset, then restore from zip
    let ps = core.create_playset("BackupPlayset").unwrap();
    let backup_zip = tmp.path().join("config_backup.zip");
    let exp = core.export_config_backup_zip(&backup_zip, true).unwrap();
    assert!(exp.archive_path.is_file());
    assert!(exp.exported_files.iter().any(|f| f == "settings.toml"));

    core.delete_playset(&ps.id).unwrap();
    assert!(core.store().syncable.get_playset(&ps.id).is_none());

    let imp = core.import_config_backup_zip(&backup_zip).unwrap();
    assert!(imp.restored_files.iter().any(|f| f == "settings.toml"));
    assert!(core.store().syncable.get_playset(&ps.id).is_some());

    // Export diagnostics zip
    let diag_zip = tmp.path().join("diagnostics.zip");
    let diag_path = core.export_diagnostics_zip(&diag_zip).unwrap();
    assert!(diag_path.is_file());
    assert!(fs::metadata(&diag_path).unwrap().len() > 0);

    // launch_war_thunder errors cleanly when no game dir is configured
    let empty_core = WingmanCore::open_with_process_checker(
        DataPaths::from_root(tmp.path().join("EmptyData")),
        MockProcessChecker::idle(),
    )
    .unwrap();
    assert!(matches!(
        empty_core.launch_war_thunder(),
        Err(CoreError::NoGameDirConfigured)
    ));
}
