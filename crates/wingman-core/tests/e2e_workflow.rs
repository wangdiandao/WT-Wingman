use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tempfile::TempDir;
use wingman_core::{
    CommitImportOptions, CoreError, DEFAULT_THEME_SEED, DataPaths, DeployStrategy, Language,
    ModKind, SniffOutcome, ThemeMode, WingmanCore,
};
use wingman_loc::LocalizationBlk;
use wingman_mods::ModsError;
use wingman_sys::{ProcessChecker, RunningProcess};
use zip::write::SimpleFileOptions;

const SAMPLES_ROOT: &str = r"C:\Users\Lenovo\.gemini\antigravity\brain\4d613b45-2b46-4dbe-be17-8053a3808021\scratch\samples";

/// Dynamic mock process checker so tests can toggle `aces.exe` running mid-test.
#[derive(Clone, Default)]
struct ToggleProcessChecker {
    running: Arc<Mutex<Vec<String>>>,
}

impl ToggleProcessChecker {
    fn set_running(&self, procs: &[&str]) {
        let mut guard = self.running.lock().unwrap();
        *guard = procs.iter().map(|s| (*s).to_string()).collect();
    }
}

impl ProcessChecker for ToggleProcessChecker {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<RunningProcess> {
        let guard = self.running.lock().unwrap();
        guard
            .iter()
            .enumerate()
            .filter(|(_, p)| names.iter().any(|n| n.eq_ignore_ascii_case(p)))
            .map(|(i, p)| RunningProcess {
                pid: 1000 + i as u32,
                name: p.clone(),
            })
            .collect()
    }
}

fn setup_simulated_wt_dir(root: &Path) {
    fs::create_dir_all(root.join("content")).unwrap();
    fs::create_dir_all(root.join("lang")).unwrap();
    fs::create_dir_all(root.join("UserSkins/player_private_skin")).unwrap();
    fs::create_dir_all(root.join("UserMissions/player_private_mission")).unwrap();

    fs::write(root.join("content/pkg_main.ver"), "2.59.0.73\n").unwrap();
    fs::write(
        root.join("config.blk"),
        "// Player custom config\n\
         video {\n  resolution:t=\"2560 x 1440\"\n}\n\
         sound {\n  enable_mod:b=no\n}\n\
         debug {\n  testLocalization:b=no\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("lang/localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/units.csv\"\r\n}\r\n",
    )
    .unwrap();
    fs::write(
        root.join("UserSkins/player_private_skin/my_tank.blk"),
        "name:t=\"user\"\nreplace_tex{\n  from:t=\"a*\"\n  to:t=\"a.dds\"\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("UserSkins/player_private_skin/a.dds"),
        b"PRIVATE_SKIN_BYTES",
    )
    .unwrap();
    fs::write(
        root.join("UserMissions/player_private_mission/private.blk"),
        b"PRIVATE_MISSION_BYTES",
    )
    .unwrap();
}

fn make_synthetic_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let f = File::create(path).unwrap();
    let mut w = zip::ZipWriter::new(f);
    let opts = SimpleFileOptions::default();
    for &(name, data) in entries {
        w.start_file(name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn full_e2e_import_playset_conflicts_vanilla_rollback_and_delete() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);

    let modern_sights = tmp
        .path()
        .join("Documents/My Games/WarThunder/Saves/123456789/production/UserSights");
    fs::create_dir_all(&modern_sights).unwrap();

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();

    // Configure game dir & modern per-UID UserSights dir & AlwaysCopy for exact file verification
    let inst = core.set_game_dir(wt_root.clone()).unwrap();
    assert_eq!(inst.version.as_deref(), Some("2.59.0.73"));
    core.set_user_sights_dir(Some(modern_sights.clone()));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();
    core.set_language(Language::ZhCn).unwrap();

    // Starts in Vanilla (`纯净模式`)
    let snap0 = core.snapshot();
    assert!(snap0.overview.is_vanilla);
    assert_eq!(snap0.overview.game_version.as_deref(), Some("2.59.0.73"));

    // Prepare sources: use real samples if present on machine, otherwise create equivalent synthetic ZIPs.
    let samples = PathBuf::from(SAMPLES_ROOT);
    let use_real = samples.is_dir();

    let (skin_src, sound1_src, sound2_src, sound3_src, sight_src, loc_src) = if use_real {
        (
            samples.join("skins/67/Mudrock_ddsversion.zip"),
            samples.join("voice/7790/Chisa YamatamaruVWS空中语音告警 -.zip"),
            samples.join("sfx/9382/Animals_kill_sfx.zip"),
            samples.join("voice/4684/PLA风格语音包.zip"),
            samples.join("sights/9726/联动.zip"),
            samples.join("loc_ui/7701/现实名称新改进汉化2.59.0.73.zip"),
        )
    } else {
        let s_skin = tmp.path().join("s_skin.zip");
        make_synthetic_zip(
            &s_skin,
            &[
                (
                    "j_35d.blk",
                    b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
                ),
                ("a.dds", b"DDSDATA"),
            ],
        );
        let s_snd1 = tmp.path().join("s_snd1.zip");
        make_synthetic_zip(
            &s_snd1,
            &[
                ("v1/aircraft_gui.bank", b"V1_GUI"),
                ("v2/aircraft_gui.bank", b"V2_GUI_BYTES"),
            ],
        );
        let s_snd2 = tmp.path().join("s_snd2.zip");
        make_synthetic_zip(&s_snd2, &[("aircraft_gui.bank", b"ANIMALS_GUI_BYTES")]);
        let s_snd3 = tmp.path().join("s_snd3.zip");
        make_synthetic_zip(&s_snd3, &[("_crew_dialogs_ground_zh.bank", b"CREW_PLA")]);
        let s_sight = tmp.path().join("s_sight.zip");
        make_synthetic_zip(
            &s_sight,
            &[(
                "sight.blk",
                b"crosshairHorVertSize:p2=3,2\nmatchExpClass{\n exp_tank:b=yes\n}\n",
            )],
        );
        let s_loc = tmp.path().join("s_loc.zip");
        make_synthetic_zip(
            &s_loc,
            &[
                (
                    "localization.blk",
                    b"locTable{\r\n file:t=\"%lang/menu.csv\"\r\n file:t=\"%lang/NewZh/NewZh_menu.csv\"\r\n}\r\n",
                ),
                (
                    "NewZh/NewZh_menu.csv",
                    "<ID|readonly|noverify>;<Chinese>\r\nmainmenu/ok;确定\u{200B}！\r\n".as_bytes(),
                ),
            ],
        );
        (s_skin, s_snd1, s_snd2, s_snd3, s_sight, s_loc)
    };

    // Create & activate Playset "全能战斗配置"
    let playset = core.create_playset("全能战斗配置").unwrap();
    core.switch_playset(Some(playset.id.clone())).unwrap();
    assert!(!core.snapshot().overview.is_vanilla);

    let commit_opts = CommitImportOptions {
        enable_in_active_playset: true,
        ..Default::default()
    };

    // Import all 6 mods into library & auto-enable in active playset
    let p_skin = core.sniff_path(&skin_src).unwrap();
    let r_skin = core
        .commit_import(&p_skin, vec![], commit_opts.clone())
        .unwrap();
    let skin_id = r_skin.import_report.imported[0].id().to_string();

    // Sound 1 (multi-version #7790 -> explicitly pick default v2.3)
    let p_snd1 = core.sniff_path(&sound1_src).unwrap();
    let snd1_variant_id = match &p_snd1.outcome {
        SniffOutcome::Ready { variants, .. } => variants
            .iter()
            .find(|v| v.selected_by_default)
            .unwrap()
            .id
            .clone(),
        other => panic!("expected ready sound1, got {other:?}"),
    };
    let r_snd1 = core
        .commit_import(&p_snd1, vec![snd1_variant_id], commit_opts.clone())
        .unwrap();
    let snd1_id = r_snd1.import_report.imported[0].id().to_string();

    // Sound 2 (#9382 -> conflicts with Sound 1 on `aircraft_gui.bank`!)
    let p_snd2 = core.sniff_path(&sound2_src).unwrap();
    let r_snd2 = core
        .commit_import(&p_snd2, vec![], commit_opts.clone())
        .unwrap();
    let snd2_id = r_snd2.import_report.imported[0].id().to_string();

    // Sound 3 (#4684 -> crew dialogs, no conflict)
    let p_snd3 = core.sniff_path(&sound3_src).unwrap();
    let r_snd3 = core
        .commit_import(&p_snd3, vec![], commit_opts.clone())
        .unwrap();
    let _snd3_id = r_snd3.import_report.imported[0].id().to_string();

    // Sight (#9726 -> bare .blk with matchExpClass -> deploys to modern UserSights/all_tanks/)
    let p_sight = core.sniff_path(&sight_src).unwrap();
    let _r_sight = core
        .commit_import(&p_sight, vec![], commit_opts.clone())
        .unwrap();

    // Loc (#7701 -> Paradigm A -> deploys to lang/wt_wingman/ + mounted in localization.blk)
    let p_loc = core.sniff_path(&loc_src).unwrap();
    let _r_loc = core
        .commit_import(&p_loc, vec![], commit_opts.clone())
        .unwrap();

    // Inspect snapshot & filesystem after full deployment!
    let snap = core.snapshot();
    assert_eq!(snap.skins.enabled_count, 1);
    let skin_deploy_folder = snap.skins.items[0]
        .record
        .effective_deploy_folder()
        .to_owned();
    assert_eq!(snap.sounds.enabled_count, 3);
    assert_eq!(snap.sights.enabled_count, 1);
    assert_eq!(snap.localization.enabled_count, 1);

    // Sound conflict on `aircraft_gui.bank`: snd1 (index 0) beats snd2 (index 1)
    assert!(
        snap.sounds
            .conflicts
            .iter()
            .any(|c| c.bank_name == "aircraft_gui.bank" && c.winner_mod_id == snd1_id),
        "expected aircraft_gui.bank conflict won by snd1, got {:?}",
        snap.sounds.conflicts
    );

    // Verify physical deployed files (skins use human-readable deploy folder name)
    assert!(wt_root.join("UserSkins").join(&skin_deploy_folder).is_dir());
    assert!(wt_root.join("sound/mod/aircraft_gui.bank").is_file());
    assert!(
        wt_root
            .join("sound/mod/_crew_dialogs_ground_zh.bank")
            .is_file()
    );
    assert!(modern_sights.join("all_tanks/sight.blk").is_file());

    // Verify localization.blk mounted entries & config.blk flags + backup!
    let blk_deployed = LocalizationBlk::parse_file(&wt_root.join("lang/localization.blk")).unwrap();
    assert!(!blk_deployed.custom_overlay_entries().is_empty());
    let cfg_status = snap.overview.config_blk.as_ref().unwrap();
    assert_eq!(cfg_status.switches.enable_sound_mod, Some(true));
    assert_eq!(cfg_status.switches.test_localization, Some(true));
    assert!(wt_root.join("config.blk.wt-wingman.bak").is_file());

    let gui_size_snd1 = fs::metadata(wt_root.join("sound/mod/aircraft_gui.bank"))
        .unwrap()
        .len();

    // Move snd2 up in priority (delta = -1 -> becomes index 0, beating snd1!)
    core.move_sound_priority(&snd2_id, -1).unwrap();
    let snap_reordered = core.snapshot();
    let conflict_after = snap_reordered
        .sounds
        .conflicts
        .iter()
        .find(|c| c.bank_name == "aircraft_gui.bank")
        .unwrap();
    assert_eq!(conflict_after.winner_mod_id, snd2_id);
    let gui_size_snd2 = fs::metadata(wt_root.join("sound/mod/aircraft_gui.bank"))
        .unwrap()
        .len();
    assert_ne!(
        gui_size_snd1, gui_size_snd2,
        "deployed aircraft_gui.bank should now come from snd2"
    );

    // Disable `aircraft_gui.bank` on snd2 -> snd1 wins it back & conflict resolves!
    core.set_sound_bank_disabled_in_active_playset(&snd2_id, "aircraft_gui.bank", true)
        .unwrap();
    assert!(
        !core
            .snapshot()
            .sounds
            .conflicts
            .iter()
            .any(|c| c.bank_name == "aircraft_gui.bank")
    );

    // Process Guard: simulate aces.exe running -> refuse Vanilla switch without mutating state!
    proc_checker.set_running(&["aces.exe"]);
    let err = core.switch_playset(None).unwrap_err();
    assert!(matches!(
        err,
        CoreError::Mods(ModsError::GameRunning { .. })
    ));
    assert!(!core.snapshot().overview.is_vanilla);
    proc_checker.set_running(&[]);

    // Switch to Vanilla (`纯净模式`) -> clean rollback of ALL managed files & config.blk flags!
    let vanilla_report = core.switch_playset(None).unwrap().unwrap();
    assert!(vanilla_report.is_vanilla);
    assert!(core.snapshot().overview.is_vanilla);
    assert_eq!(core.snapshot().overview.deployed_entry_count, 0);

    assert!(!wt_root.join("UserSkins").join(&skin_deploy_folder).exists());
    assert!(!wt_root.join("sound/mod/aircraft_gui.bank").exists());
    assert!(
        !wt_root
            .join("sound/mod/_crew_dialogs_ground_zh.bank")
            .exists()
    );
    assert!(!modern_sights.join("all_tanks/sight.blk").exists());

    // Localization.blk is completely clean again!
    let blk_vanilla = LocalizationBlk::parse_file(&wt_root.join("lang/localization.blk")).unwrap();
    assert!(blk_vanilla.custom_overlay_entries().is_empty());

    // config.blk flags rolled back to NO, while preserving original comment & resolution!
    let cfg_vanilla = fs::read_to_string(wt_root.join("config.blk")).unwrap();
    assert!(cfg_vanilla.contains("// Player custom config"));
    assert!(cfg_vanilla.contains("2560 x 1440"));
    let switches_vanilla = core
        .snapshot()
        .overview
        .config_blk
        .as_ref()
        .unwrap()
        .switches
        .clone();
    assert_eq!(switches_vanilla.enable_sound_mod, Some(false));
    assert_eq!(switches_vanilla.test_localization, Some(false));

    // Unmanaged player private skin is 100% UNTOUCHED!
    assert_eq!(
        fs::read(wt_root.join("UserSkins/player_private_skin/a.dds")).unwrap(),
        b"PRIVATE_SKIN_BYTES"
    );

    // Switch BACK to Playset -> everything redeploys cleanly!
    core.switch_playset(Some(playset.id.clone())).unwrap();
    assert!(wt_root.join("UserSkins").join(&skin_deploy_folder).is_dir());
    assert!(wt_root.join("sound/mod/aircraft_gui.bank").is_file());
    assert!(modern_sights.join("all_tanks/sight.blk").is_file());

    // Migrate backup_dir cleanly
    let migrated_backup = tmp.path().join("CustomBackupDir");
    core.set_backup_dir(migrated_backup.clone(), true).unwrap();
    assert_eq!(
        core.snapshot().settings.settings.backup_dir,
        migrated_backup
    );
    assert!(
        migrated_backup
            .join("library/skins")
            .join(&skin_id)
            .is_dir()
    );

    // Delete active playset -> automatic clean fallback to Vanilla & full rollback!
    let del_report = core.delete_playset(&playset.id).unwrap().unwrap();
    assert!(del_report.is_vanilla);
    assert!(core.snapshot().overview.is_vanilla);
    assert!(!wt_root.join("UserSkins").join(&skin_deploy_folder).exists());
    assert!(!wt_root.join("sound/mod/aircraft_gui.bank").exists());
    assert!(!modern_sights.join("all_tanks/sight.blk").exists());

    // Remove mod from library cleanly
    core.remove_mod_from_library(ModKind::Skin, &skin_id)
        .unwrap();
    assert_eq!(core.snapshot().skins.total_count, 0);
}

#[test]
fn e2e_hangars_and_missions_real_samples_deploy_switch_and_vanilla_rollback() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();

    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();

    let samples = PathBuf::from(SAMPLES_ROOT);
    let use_real = samples.is_dir();

    let (hangar_9069_src, hangar_3133_src, mission_7190_src, mission_677_src) = if use_real {
        (
            samples.join("hangar/9069/Testsite.zip"),
            samples.join("hangar/3133/block_island_v2.rar"),
            samples.join("mission/7190/NazisDownfall.zip"),
            samples.join("testdrive/677/TankPolygon+Update+Pack+2.1.2.zip"),
        )
    } else {
        let h1 = tmp.path().join("Testsite.zip");
        make_synthetic_zip(
            &h1,
            &[
                (
                    "Testsite/testsite_hangar.blk",
                    b"hangarMission:t=\"testsite_hangar_mission.blk\"\ncameraPlanes:p2=1,13000\n",
                ),
                (
                    "Testsite/testsite_hangar_mission.blk",
                    b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
                ),
            ],
        );
        let h2 = tmp.path().join("block_island_v2.zip");
        make_synthetic_zip(
            &h2,
            &[
                (
                    "block_island_v2/island_block_v2.blk",
                    b"objectSphereDefaultScreenAspectRatio:r=1.77\nadditionalHangarCameraBias:r=0.13\n",
                ),
                (
                    "block_island_v2/content/pkg_local/levels/asdasdasdd22.blk",
                    b"customLevelMap:t=\"levels\\asdasdasdd22.jpg\"\n",
                ),
                (
                    "block_island_v2/content/pkg_local/levels/asdasdasdd22.bin",
                    b"LEVELBIN",
                ),
                (
                    "block_island_v2/content/pkg_local/levels/asdasdasdd22.jpg",
                    b"JPGDATA",
                ),
                (
                    "block_island_v2/content/pkg_local/res/pkg_local_/asdasdasd.dxp.bin",
                    b"DXPDATA",
                ),
                ("block_island_v2/READ ME!.txt", b"readme"),
            ],
        );
        let m1 = tmp.path().join("NazisDownfall.zip");
        make_synthetic_zip(
            &m1,
            &[
                (
                    "UserMissions/NazisDownfall.blk",
                    b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"event\"\n  }\n}\n",
                ),
                (
                    "UserMissions/NazisDownfall_94km.blk",
                    b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"event\"\n  }\n}\n",
                ),
                (
                    "UserMissions/NazisDownfall_is2.blk",
                    b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"event\"\n  }\n}\n",
                ),
                (
                    "UserMissions/usr_NazisDownfall.csv",
                    b"\"<ID|readonly|noverify>\";\"<English>\"\r\n\"missions/nd\";\"Nazis Downfall\"\r\n",
                ),
                ("readme.txt", b"usage"),
            ],
        );
        let m2 = tmp.path().join("TankPolygon.zip");
        make_synthetic_zip(
            &m2,
            &[
                (
                    "TankPolygon/TankPolygon_Base.blk",
                    b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
                ),
                (
                    "TankPolygon/_All tiers/TankPolygon_Main.blk",
                    b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
                ),
                (
                    "TankPolygon/usr_TankPolygon_Base.csv",
                    b"\"<ID|readonly|noverify>\";\"<English>\"\r\n\"missions/tp\";\"Tank Polygon\"\r\n",
                ),
            ],
        );
        (h1, h2, m1, m2)
    };

    // Create & activate a playset
    let playset = core.create_playset("机库与试车场").unwrap();
    core.switch_playset(Some(playset.id.clone())).unwrap();

    let commit_enable = CommitImportOptions {
        enable_in_active_playset: true,
        ..Default::default()
    };

    // 1. Sniff, import & deploy Hangar #9069 (Testsite)
    let p_h1 = core.sniff_path(&hangar_9069_src).unwrap();
    let r_h1 = core
        .commit_import(&p_h1, vec![], commit_enable.clone())
        .unwrap();
    let h1_id = r_h1.import_report.imported[0].id().to_string();

    let snap1 = core.snapshot();
    assert_eq!(snap1.overview.hangars_total, 1);
    assert_eq!(snap1.overview.hangars_enabled, 1);
    assert_eq!(
        snap1.overview.hangar_blk.as_deref(),
        Some("testsite_hangar.blk")
    );
    assert_eq!(
        snap1.hangars.active_hangar_id.as_deref(),
        Some(h1_id.as_str())
    );
    assert_eq!(
        snap1.hangars.active_hangar_blk.as_deref(),
        Some("testsite_hangar.blk")
    );
    assert!(wt_root.join("testsite_hangar.blk").is_file());
    assert!(wt_root.join("testsite_hangar_mission.blk").is_file());
    assert!(
        fs::read_to_string(wt_root.join("config.blk"))
            .unwrap()
            .contains("hangarBlk:t=\"testsite_hangar.blk\"")
    );

    // 2. Sniff, import & deploy Hangar #3133 (RAR5 custom-content hangar) -> replaces #9069!
    let p_h2 = core.sniff_path(&hangar_3133_src).unwrap();
    let r_h2 = core
        .commit_import(&p_h2, vec![], commit_enable.clone())
        .unwrap();
    let h2_id = r_h2.import_report.imported[0].id().to_string();

    let snap2 = core.snapshot();
    assert_eq!(snap2.overview.hangars_total, 2);
    assert_eq!(snap2.overview.hangars_enabled, 1);
    assert_eq!(
        snap2.overview.hangar_blk.as_deref(),
        Some("island_block_v2.blk")
    );
    assert_eq!(
        snap2.hangars.active_hangar_id.as_deref(),
        Some(h2_id.as_str())
    );
    // Previous hangar files cleanly removed!
    assert!(!wt_root.join("testsite_hangar.blk").exists());
    assert!(!wt_root.join("testsite_hangar_mission.blk").exists());
    // New hangar entry + custom content deployed cleanly without README clutter!
    assert!(wt_root.join("island_block_v2.blk").is_file());
    assert!(
        wt_root
            .join("content/pkg_local/levels/asdasdasdd22.bin")
            .is_file()
    );
    assert!(
        wt_root
            .join("content/pkg_local/res/pkg_local_/asdasdasd.dxp.bin")
            .is_file()
    );
    assert!(!wt_root.join("READ ME!.txt").exists());
    assert!(
        fs::read_to_string(wt_root.join("config.blk"))
            .unwrap()
            .contains("hangarBlk:t=\"island_block_v2.blk\"")
    );

    // 3. Sniff, import & deploy BOTH Missions (#7190 PvE + #677 TankPolygon 703-BLK!)
    let p_m1 = core.sniff_path(&mission_7190_src).unwrap();
    let r_m1 = core
        .commit_import(&p_m1, vec![], commit_enable.clone())
        .unwrap();
    let m1_id = r_m1.import_report.imported[0].id().to_string();

    let p_m2 = core.sniff_path(&mission_677_src).unwrap();
    let r_m2 = core
        .commit_import(&p_m2, vec![], commit_enable.clone())
        .unwrap();
    let m2_id = r_m2.import_report.imported[0].id().to_string();

    let snap3 = core.snapshot();
    assert_eq!(snap3.overview.missions_total, 2);
    assert_eq!(snap3.overview.missions_enabled, 2);
    assert_eq!(snap3.missions.total_count, 2);
    assert_eq!(snap3.missions.enabled_count, 2);
    assert!(
        wt_root
            .join("UserMissions")
            .join(&m1_id)
            .join("NazisDownfall.blk")
            .is_file()
    );
    assert!(
        wt_root
            .join("UserMissions")
            .join(&m1_id)
            .join("usr_NazisDownfall.csv")
            .is_file()
    );
    assert!(
        wt_root
            .join("UserMissions")
            .join(&m2_id)
            .join("TankPolygon_Base.blk")
            .is_file()
    );
    assert!(
        wt_root
            .join("UserMissions")
            .join(&m2_id)
            .join("_All tiers/TankPolygon_Main.blk")
            .is_file()
    );
    assert!(
        wt_root
            .join("UserMissions")
            .join(&m2_id)
            .join("usr_TankPolygon_Base.csv")
            .is_file()
    );
    if use_real {
        let m2_rec = snap3
            .missions
            .items
            .iter()
            .find(|i| i.record.id == m2_id)
            .unwrap();
        assert_eq!(m2_rec.record.mission_blks.len(), 703);
        assert_eq!(m2_rec.record.file_count, 704);
    }

    // 4. Disable one mission while keeping the other enabled
    core.toggle_mod_in_active_playset(ModKind::Mission, &m1_id, false)
        .unwrap();
    assert_eq!(core.snapshot().overview.missions_enabled, 1);
    assert!(!wt_root.join("UserMissions").join(&m1_id).exists());
    assert!(
        wt_root
            .join("UserMissions")
            .join(&m2_id)
            .join("TankPolygon_Base.blk")
            .is_file()
    );

    // 5. Switch to Vanilla (`纯净模式`) -> ALL hangar files, content/pkg_local, managed missions,
    //    and `hangarBlk` in config.blk are cleanly removed, while official `content/pkg_main.ver`,
    //    config.blk comments, and player private mission remain 100% UNTOUCHED!
    let vanilla = core.switch_playset(None).unwrap().unwrap();
    assert!(vanilla.is_vanilla);
    let snap_v = core.snapshot();
    assert_eq!(snap_v.overview.deployed_entry_count, 0);
    assert_eq!(snap_v.overview.hangar_blk, None);
    assert_eq!(snap_v.overview.hangars_enabled, 0);
    assert_eq!(snap_v.overview.missions_enabled, 0);

    assert!(!wt_root.join("island_block_v2.blk").exists());
    assert!(!wt_root.join("content/pkg_local").exists());
    assert!(!wt_root.join("UserMissions").join(&m2_id).exists());
    // Official content & player private mission & config.blk comments strictly untouched!
    assert_eq!(
        fs::read_to_string(wt_root.join("content/pkg_main.ver")).unwrap(),
        "2.59.0.73\n"
    );
    assert_eq!(
        fs::read(wt_root.join("UserMissions/player_private_mission/private.blk")).unwrap(),
        b"PRIVATE_MISSION_BYTES"
    );
    let cfg_v = fs::read_to_string(wt_root.join("config.blk")).unwrap();
    assert!(cfg_v.contains("// Player custom config"));
    assert!(cfg_v.contains("2560 x 1440"));
    assert!(!cfg_v.contains("hangarBlk"));

    // 6. Untracked file collision protection: create an unmanaged `testsite_hangar.blk` at WT root,
    //    switch back & toggle #9069 -> WT-Wingman refuses to overwrite the player's untracked file!
    fs::write(
        wt_root.join("testsite_hangar.blk"),
        b"UNMANAGED_PLAYER_HANGAR",
    )
    .unwrap();
    core.switch_playset(Some(playset.id.clone())).unwrap();
    let collision_rep = core
        .toggle_mod_in_active_playset(ModKind::Hangar, &h1_id, true)
        .unwrap()
        .unwrap();
    assert!(
        collision_rep
            .warnings
            .iter()
            .any(|w| w.contains("unmanaged file already exists")),
        "expected unmanaged collision warning, got {:?}",
        collision_rep.warnings
    );
    assert_eq!(
        fs::read(wt_root.join("testsite_hangar.blk")).unwrap(),
        b"UNMANAGED_PLAYER_HANGAR"
    );
    assert_eq!(core.snapshot().overview.hangar_blk, None);
    fs::remove_file(wt_root.join("testsite_hangar.blk")).unwrap();

    // 7. Remove hangar & mission from library cleanly
    core.remove_mod_from_library(ModKind::Hangar, &h1_id)
        .unwrap();
    core.remove_mod_from_library(ModKind::Hangar, &h2_id)
        .unwrap();
    core.remove_mod_from_library(ModKind::Mission, &m1_id)
        .unwrap();
    core.remove_mod_from_library(ModKind::Mission, &m2_id)
        .unwrap();
    let final_snap = core.snapshot();
    assert_eq!(final_snap.overview.hangars_total, 0);
    assert_eq!(final_snap.overview.missions_total, 0);
}

#[test]
fn running_game_locks_active_playset_while_allowing_inactive_playset_edits_without_touching_game_dir()
 {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();

    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();

    // Prepare synthetic mods (two skins + two conflicting sound mods)
    let skin1_zip = tmp.path().join("skin1.zip");
    make_synthetic_zip(
        &skin1_zip,
        &[
            (
                "j_35d.blk",
                b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
            ),
            ("a.dds", b"SKIN1_BYTES"),
        ],
    );
    let skin2_zip = tmp.path().join("skin2.zip");
    make_synthetic_zip(
        &skin2_zip,
        &[
            (
                "f_16a.blk",
                b"name:t=\"user\"\nreplace_tex{\n from:t=\"b*\"\n to:t=\"b.dds\"\n}\n",
            ),
            ("b.dds", b"SKIN2_BYTES"),
        ],
    );
    let skin3_zip = tmp.path().join("skin3.zip");
    make_synthetic_zip(
        &skin3_zip,
        &[
            (
                "mig_29.blk",
                b"name:t=\"user\"\nreplace_tex{\n from:t=\"c*\"\n to:t=\"c.dds\"\n}\n",
            ),
            ("c.dds", b"SKIN3_BYTES"),
        ],
    );
    let snd1_zip = tmp.path().join("snd1.zip");
    make_synthetic_zip(&snd1_zip, &[("aircraft_gui.bank", b"SOUND1_GUI_DATA")]);
    let snd2_zip = tmp.path().join("snd2.zip");
    make_synthetic_zip(&snd2_zip, &[("aircraft_gui.bank", b"SOUND2_GUI_LONGER")]);

    // Create two playsets and activate ps_active while idle
    let ps_active = core.create_playset("陆战主力").unwrap();
    let ps_other = core.create_playset("空战备用").unwrap();
    core.switch_playset(Some(ps_active.id.clone())).unwrap();

    let enable_active = CommitImportOptions {
        enable_in_active_playset: true,
        ..Default::default()
    };
    let p_skin1 = core.sniff_path(&skin1_zip).unwrap();
    let skin1_id = core
        .commit_import(&p_skin1, vec![], enable_active.clone())
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();
    let p_snd1 = core.sniff_path(&snd1_zip).unwrap();
    let snd1_id = core
        .commit_import(&p_snd1, vec![], enable_active.clone())
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();
    let p_snd2 = core.sniff_path(&snd2_zip).unwrap();
    let snd2_id = core
        .commit_import(&p_snd2, vec![], enable_active)
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();

    // Confirm initial deployed state in <WT_ROOT>
    let skin1_deploy = core
        .snapshot()
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin1_id)
        .unwrap()
        .record
        .effective_deploy_folder()
        .to_owned();
    assert!(wt_root.join("UserSkins").join(&skin1_deploy).is_dir());
    assert_eq!(
        fs::read(wt_root.join("sound/mod/aircraft_gui.bank")).unwrap(),
        b"SOUND1_GUI_DATA"
    );

    // Start War Thunder!
    proc_checker.set_running(&["aces.exe"]);
    let running_snap = core.refresh_environment();
    assert!(running_snap.overview.game_running);
    assert!(core.is_war_thunder_running());

    // 1. ALL mutations targeting the active playset (or switching/deleting active playset, or
    //    deleting an active mod) MUST be refused with GameRunning!
    assert!(matches!(
        core.switch_playset(None),
        Err(CoreError::Mods(ModsError::GameRunning { .. }))
    ));
    assert!(matches!(
        core.switch_playset(Some(ps_other.id.clone())),
        Err(CoreError::Mods(ModsError::GameRunning { .. }))
    ));
    assert!(matches!(
        core.toggle_mod_in_playset(&ps_active.id, ModKind::Skin, &skin1_id, false),
        Err(CoreError::Mods(ModsError::GameRunning { .. }))
    ));
    assert!(matches!(
        core.move_sound_priority_in_playset(&ps_active.id, &snd2_id, -1),
        Err(CoreError::Mods(ModsError::GameRunning { .. }))
    ));
    assert!(matches!(
        core.set_sound_bank_disabled_in_playset(&ps_active.id, &snd2_id, "aircraft_gui.bank", true),
        Err(CoreError::Mods(ModsError::GameRunning { .. }))
    ));
    assert!(matches!(
        core.delete_playset(&ps_active.id),
        Err(CoreError::Mods(ModsError::GameRunning { .. }))
    ));
    assert!(matches!(
        core.remove_mod_from_library(ModKind::Skin, &skin1_id),
        Err(CoreError::Mods(ModsError::GameRunning { .. }))
    ));

    // 2. Creating a new playset, editing an INACTIVE playset (toggle, reorder, bank disable),
    //    and deleting a non-active playset MUST all succeed cleanly without touching <WT_ROOT>!
    let ps_temp = core.create_playset("临时方案").unwrap();
    assert_eq!(
        core.toggle_mod_in_playset(&ps_other.id, ModKind::Skin, &skin1_id, true)
            .unwrap(),
        None
    );
    assert_eq!(
        core.toggle_mod_in_playset(&ps_other.id, ModKind::Sound, &snd1_id, true)
            .unwrap(),
        None
    );
    assert_eq!(
        core.toggle_mod_in_playset(&ps_other.id, ModKind::Sound, &snd2_id, true)
            .unwrap(),
        None
    );
    // Reorder snd2 above snd1 in inactive ps_other
    assert_eq!(
        core.move_sound_priority_in_playset(&ps_other.id, &snd2_id, -1)
            .unwrap(),
        None
    );
    let other_snap = core.snapshot_for_playset(Some(&ps_other.id));
    assert_eq!(
        other_snap.overview.active_playset_id.as_deref(),
        Some(ps_active.id.as_str()),
        "overview must always reflect the real deployed active playset"
    );
    assert!(other_snap.overview.game_running);
    assert_eq!(other_snap.skins.enabled_count, 1);
    assert_eq!(other_snap.sounds.enabled_count, 2);
    assert_eq!(other_snap.sounds.items[0].record.id, snd2_id);
    assert_eq!(other_snap.sounds.items[0].priority_index, Some(0));
    assert_eq!(other_snap.sounds.conflicts.len(), 1);

    // Disable conflicting bank on snd2 inside inactive ps_other -> conflict resolves in ps_other
    assert_eq!(
        core.set_sound_bank_disabled_in_playset(&ps_other.id, &snd2_id, "aircraft_gui.bank", true)
            .unwrap(),
        None
    );
    assert!(
        core.snapshot_for_playset(Some(&ps_other.id))
            .sounds
            .conflicts
            .is_empty()
    );
    // Active playset's conflict graph is completely untouched!
    assert_eq!(core.snapshot().sounds.conflicts.len(), 1);

    // 3. Importing while running:
    //    - Targeting inactive ps_other enables in ps_other with no <WT_ROOT> write
    let p_skin2 = core.sniff_path(&skin2_zip).unwrap();
    let imp_other = core
        .commit_import(
            &p_skin2,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                target_playset_id: Some(ps_other.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    let skin2_id = imp_other.import_report.imported[0].id().to_string();
    assert_eq!(
        imp_other.enabled_in_playset_id.as_deref(),
        Some(ps_other.id.as_str())
    );
    assert!(imp_other.reconcile_report.is_none());
    let skin2_deploy = core
        .snapshot()
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin2_id)
        .unwrap()
        .record
        .effective_deploy_folder()
        .to_owned();
    assert!(!wt_root.join("UserSkins").join(&skin2_deploy).exists());
    assert_eq!(
        core.snapshot_for_playset(Some(&ps_other.id))
            .skins
            .enabled_count,
        2
    );

    //    - Targeting active ps_active while running still imports to library without enabling or
    //      deploying!
    let p_skin3 = core.sniff_path(&skin3_zip).unwrap();
    let imp_active = core
        .commit_import(
            &p_skin3,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                target_playset_id: None,
                ..Default::default()
            },
        )
        .unwrap();
    let skin3_id = imp_active.import_report.imported[0].id().to_string();
    assert_eq!(imp_active.enabled_in_playset_id, None);
    assert!(imp_active.reconcile_report.is_none());
    let skin3_deploy = core
        .snapshot()
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin3_id)
        .unwrap()
        .record
        .effective_deploy_folder()
        .to_owned();
    assert!(!wt_root.join("UserSkins").join(&skin3_deploy).exists());
    assert_eq!(core.snapshot().skins.enabled_count, 1);

    // 4. Removing a mod NOT enabled in the active playset succeeds cleanly while running!
    assert_eq!(
        core.remove_mod_from_library(ModKind::Skin, &skin2_id)
            .unwrap(),
        None
    );
    assert_eq!(
        core.snapshot_for_playset(Some(&ps_other.id))
            .skins
            .enabled_count,
        1
    );

    // 5. Deleting a non-active playset succeeds cleanly while running!
    assert_eq!(core.delete_playset(&ps_temp.id).unwrap(), None);
    assert_eq!(core.snapshot().overview.playsets.len(), 2);

    // 6. Verify <WT_ROOT> remained 100% untouched throughout all inactive playset operations!
    assert!(wt_root.join("UserSkins").join(&skin1_deploy).is_dir());
    assert_eq!(
        fs::read(wt_root.join("sound/mod/aircraft_gui.bank")).unwrap(),
        b"SOUND1_GUI_DATA"
    );
}

#[test]
fn appearance_settings_persist_and_bump_snapshot_revision() {
    let tmp = TempDir::new().unwrap();
    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();

    let mut core =
        WingmanCore::open_with_process_checker(data_paths.clone(), proc_checker.clone()).unwrap();
    let snap0 = core.snapshot();
    assert_eq!(snap0.settings.theme_mode(), ThemeMode::System);
    assert_eq!(snap0.settings.theme_seed(), DEFAULT_THEME_SEED);
    assert_eq!(snap0.settings.settings.theme_mode, ThemeMode::System);
    assert_eq!(snap0.settings.settings.theme_seed, DEFAULT_THEME_SEED);

    core.set_theme_mode(ThemeMode::Dark).unwrap();
    let snap1 = core.snapshot();
    assert!(snap1.revision > snap0.revision);
    assert_eq!(snap1.settings.theme_mode(), ThemeMode::Dark);
    assert_eq!(snap1.settings.settings.theme_mode, ThemeMode::Dark);

    core.set_theme_seed(0xFF3A_7CA5).unwrap();
    let snap2 = core.snapshot();
    assert!(snap2.revision > snap1.revision);
    assert_eq!(snap2.settings.theme_seed(), 0xFF3A_7CA5);
    assert_eq!(snap2.settings.settings.theme_seed, 0xFF3A_7CA5);

    // Reopen WingmanCore from disk -> appearance settings persisted atomically to settings.toml!
    let reopened = WingmanCore::open_with_process_checker(data_paths, proc_checker).unwrap();
    let snap_reopened = reopened.snapshot();
    assert_eq!(snap_reopened.settings.theme_mode(), ThemeMode::Dark);
    assert_eq!(snap_reopened.settings.theme_seed(), 0xFF3A_7CA5);
}

#[test]
fn switch_playset_keeps_shared_mods_and_skips_config_rewrite() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core = WingmanCore::open_with_process_checker(data_paths, proc_checker).unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();

    let skin1_zip = tmp.path().join("skin1.zip");
    make_synthetic_zip(
        &skin1_zip,
        &[
            (
                "j_35d.blk",
                b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
            ),
            ("a.dds", b"SKIN1"),
        ],
    );
    let skin2_zip = tmp.path().join("skin2.zip");
    make_synthetic_zip(
        &skin2_zip,
        &[
            (
                "f_16a.blk",
                b"name:t=\"user\"\nreplace_tex{\n from:t=\"b*\"\n to:t=\"b.dds\"\n}\n",
            ),
            ("b.dds", b"SKIN2"),
        ],
    );
    let snd1_zip = tmp.path().join("snd1.zip");
    make_synthetic_zip(
        &snd1_zip,
        &[("_crew_dialogs_ground_zh.bank", b"SHARED_CREW")],
    );

    let skin1_id = core
        .commit_import(
            &core.sniff_path(&skin1_zip).unwrap(),
            vec![],
            Default::default(),
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();
    let skin2_id = core
        .commit_import(
            &core.sniff_path(&skin2_zip).unwrap(),
            vec![],
            Default::default(),
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();
    let snd1_id = core
        .commit_import(
            &core.sniff_path(&snd1_zip).unwrap(),
            vec![],
            Default::default(),
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();

    let ps_a = core.create_playset("Playset A").unwrap();
    let ps_b = core.create_playset("Playset B").unwrap();
    core.toggle_mod_in_playset(&ps_a.id, ModKind::Skin, &skin1_id, true)
        .unwrap();
    core.toggle_mod_in_playset(&ps_a.id, ModKind::Sound, &snd1_id, true)
        .unwrap();
    core.toggle_mod_in_playset(&ps_b.id, ModKind::Skin, &skin2_id, true)
        .unwrap();
    core.toggle_mod_in_playset(&ps_b.id, ModKind::Sound, &snd1_id, true)
        .unwrap();

    // Activate Playset A
    let rep_a = core.switch_playset(Some(ps_a.id.clone())).unwrap().unwrap();
    assert!(rep_a.config_blk_updated);
    assert_eq!(rep_a.deployed_paths.len(), 2);
    assert!(rep_a.kept_paths.is_empty());

    // Switch Playset A -> Playset B: Sound1 kept, Skin1 removed, Skin2 deployed, config.blk untouched!
    let skin1_deploy = core
        .snapshot()
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin1_id)
        .unwrap()
        .record
        .effective_deploy_folder()
        .to_owned();
    let skin2_deploy = core
        .snapshot()
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin2_id)
        .unwrap()
        .record
        .effective_deploy_folder()
        .to_owned();
    let rep_b = core.switch_playset(Some(ps_b.id.clone())).unwrap().unwrap();
    assert_eq!(
        rep_b.removed_paths,
        vec![PathBuf::from("UserSkins").join(&skin1_deploy)]
    );
    assert_eq!(
        rep_b.deployed_paths,
        vec![PathBuf::from("UserSkins").join(&skin2_deploy)]
    );
    assert_eq!(
        rep_b.kept_paths,
        vec![PathBuf::from("sound/mod/_crew_dialogs_ground_zh.bank")]
    );
    assert!(!rep_b.config_blk_updated);
}

#[test]
fn localization_slice_keeps_stable_in_place_order_when_toggled() {
    let tmp = TempDir::new().unwrap();
    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core = WingmanCore::open_with_process_checker(data_paths, proc_checker).unwrap();

    let make_loc = |name: &str, subdir: &str, key: &str, val: &str| {
        let path = tmp.path().join(format!("{name}.zip"));
        let blk = format!(
            "locTable{{\r\n file:t=\"%lang/menu.csv\"\r\n file:t=\"%lang/{subdir}/{subdir}_menu.csv\"\r\n}}\r\n"
        );
        let csv = format!("<ID|readonly|noverify>;<Chinese>\r\n{key};{val}\r\n");
        make_synthetic_zip(
            &path,
            &[
                ("localization.blk", blk.as_bytes()),
                (&format!("{subdir}/{subdir}_menu.csv"), csv.as_bytes()),
            ],
        );
        path
    };

    let loc_a_zip = make_loc("LocAlpha", "LocA", "mainmenu/a", "甲");
    let loc_b_zip = make_loc("LocBeta", "LocB", "mainmenu/b", "乙");
    let loc_c_zip = make_loc("LocGamma", "LocC", "mainmenu/c", "丙");

    let mut import_loc = |zip_path: &Path| {
        let plan = core.sniff_path(zip_path).unwrap();
        core.commit_import(&plan, vec![], CommitImportOptions::default())
            .unwrap()
            .import_report
            .imported[0]
            .id()
            .to_string()
    };

    let id_a = import_loc(&loc_a_zip);
    let id_b = import_loc(&loc_b_zip);
    let id_c = import_loc(&loc_c_zip);

    let ps = core.create_playset("LocStableOrder").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    let expected_order = vec![id_a.clone(), id_b.clone(), id_c.clone()];
    let item_ids = |c: &WingmanCore<ToggleProcessChecker>| -> Vec<String> {
        c.snapshot()
            .localization
            .items
            .iter()
            .map(|i| i.record.id.clone())
            .collect()
    };
    assert_eq!(item_ids(&core), expected_order);

    // Enable the LAST localization mod (id_c) -> must NOT jump ahead of disabled items!
    core.toggle_mod_in_playset(&ps.id, ModKind::Localization, &id_c, true)
        .unwrap();
    assert_eq!(item_ids(&core), expected_order);
    let snap1 = core.snapshot();
    assert!(!snap1.localization.items[0].enabled);
    assert!(!snap1.localization.items[1].enabled);
    assert!(snap1.localization.items[2].enabled);
    assert_eq!(snap1.localization.items[2].priority_index, Some(0));

    // Enable id_a next -> order stays identical while enabled_locs preserves [id_c, id_a] overlay order!
    core.toggle_mod_in_playset(&ps.id, ModKind::Localization, &id_a, true)
        .unwrap();
    assert_eq!(item_ids(&core), expected_order);
    assert_eq!(
        core.store()
            .syncable
            .get_playset(&ps.id)
            .unwrap()
            .enabled_locs,
        vec![id_c.clone(), id_a.clone()]
    );

    // Disable id_c -> still stays in exact same spot!
    core.toggle_mod_in_playset(&ps.id, ModKind::Localization, &id_c, false)
        .unwrap();
    assert_eq!(item_ids(&core), expected_order);
}

#[test]
fn reorder_sound_in_playset_handles_active_inactive_disabled_and_running_lock() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();

    let snd_a_zip = tmp.path().join("SndAlpha.zip");
    make_synthetic_zip(&snd_a_zip, &[("aircraft_gui.bank", b"ALPHA_BANK")]);
    let snd_b_zip = tmp.path().join("SndBeta.zip");
    make_synthetic_zip(&snd_b_zip, &[("aircraft_gui.bank", b"BETA_BANK_LONGER")]);
    let snd_c_zip = tmp.path().join("SndGamma.zip");
    make_synthetic_zip(&snd_c_zip, &[("_crew_dialogs_ground_zh.bank", b"GAMMA")]);

    let mut import_snd = |zip_path: &Path| {
        let plan = core.sniff_path(zip_path).unwrap();
        core.commit_import(&plan, vec![], CommitImportOptions::default())
            .unwrap()
            .import_report
            .imported[0]
            .id()
            .to_string()
    };
    let snd_a = import_snd(&snd_a_zip);
    let snd_b = import_snd(&snd_b_zip);
    let snd_c = import_snd(&snd_c_zip);

    let ps_active = core.create_playset("Active").unwrap();
    let ps_other = core.create_playset("Other").unwrap();
    core.switch_playset(Some(ps_active.id.clone())).unwrap();

    // Enable snd_a (#1) and snd_b (#2), keep snd_c disabled in both playsets
    for ps_id in [&ps_active.id, &ps_other.id] {
        core.toggle_mod_in_playset(ps_id, ModKind::Sound, &snd_a, true)
            .unwrap();
        core.toggle_mod_in_playset(ps_id, ModKind::Sound, &snd_b, true)
            .unwrap();
    }
    assert_eq!(
        fs::read(wt_root.join("sound/mod/aircraft_gui.bank")).unwrap(),
        b"ALPHA_BANK"
    );

    // 1. Reordering a disabled sound is rejected!
    let err_disabled = core
        .reorder_sound_in_playset(&ps_active.id, &snd_c, 0)
        .unwrap_err();
    assert!(matches!(err_disabled, CoreError::ModNotFound(_)));

    // 2. Active playset + game idle: moving snd_b to target_index 0 reconciles <WT_ROOT>!
    let rep = core
        .reorder_sound_in_playset(&ps_active.id, &snd_b, 0)
        .unwrap();
    assert!(rep.is_some());
    assert_eq!(
        fs::read(wt_root.join("sound/mod/aircraft_gui.bank")).unwrap(),
        b"BETA_BANK_LONGER"
    );
    let snap = core.snapshot();
    assert_eq!(snap.sounds.items[0].record.id, snd_b);
    assert_eq!(snap.sounds.items[0].priority_index, Some(0));
    assert_eq!(snap.sounds.items[1].record.id, snd_a);
    assert_eq!(snap.sounds.items[1].priority_index, Some(1));
    assert_eq!(snap.sounds.items[2].record.id, snd_c);
    assert_eq!(snap.sounds.items[2].priority_index, None);

    // 3. Game running: active playset reorder is refused with GameRunning,
    //    while inactive playset reorder saves settings.toml only (Ok(None)) without touching <WT_ROOT>!
    proc_checker.set_running(&["aces.exe"]);
    let err_running = core
        .reorder_sound_in_playset(&ps_active.id, &snd_a, 0)
        .unwrap_err();
    assert!(matches!(
        err_running,
        CoreError::Mods(ModsError::GameRunning { .. })
    ));

    let inactive_rep = core
        .reorder_sound_in_playset(&ps_other.id, &snd_b, 0)
        .unwrap();
    assert!(inactive_rep.is_none());
    let other_snap = core.snapshot_for_playset(Some(&ps_other.id));
    assert_eq!(other_snap.sounds.items[0].record.id, snd_b);
    assert_eq!(other_snap.sounds.items[1].record.id, snd_a);
    // Active deployed file untouched
    assert_eq!(
        fs::read(wt_root.join("sound/mod/aircraft_gui.bank")).unwrap(),
        b"BETA_BANK_LONGER"
    );
}

#[test]
fn sight_auto_patch_scope_update_and_structured_pack_inspection() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);
    let sights_root = tmp.path().join("ModernUserSights");
    fs::create_dir_all(&sights_root).unwrap();

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(sights_root.clone()));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();

    let ps = core.create_playset("Ground RB").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    // 1. Bare sight `.blk` lacking `matchExpClass` with `auto_add_match_exp_class = true`
    let bare_blk = tmp.path().join("universal_bare.blk");
    let raw_bare = "thousandth:t=\"ussr\"\r\nlineSizeMult:r=1.2\r\n";
    fs::write(&bare_blk, raw_bare).unwrap();

    let plan_bare = core.sniff_path(&bare_blk).unwrap();
    let rep_bare = core
        .commit_import(
            &plan_bare,
            vec![],
            CommitImportOptions {
                sight_scope_override: Some(wingman_core::SightScope::AllTanks),
                auto_add_match_exp_class: true,
                enable_in_active_playset: true,
                ..CommitImportOptions::default()
            },
        )
        .unwrap();
    let bare_id = rep_bare.import_report.imported[0].id().to_string();

    // Original source file untouched; deployed file patched with matchExpClass in `all_tanks/`
    assert_eq!(fs::read_to_string(&bare_blk).unwrap(), raw_bare);
    let deployed_all = sights_root.join("all_tanks/universal_bare.blk");
    assert!(deployed_all.is_file());
    let deployed_text = fs::read_to_string(&deployed_all).unwrap();
    assert!(deployed_text.contains("matchExpClass"));
    assert!(deployed_text.contains("exp_tank:b=yes"));

    let details_bare = core.inspect_sight(&bare_id).unwrap();
    assert!(!details_bare.has_subdir_layout);
    assert_eq!(details_bare.target_dirs, vec!["all_tanks"]);
    assert_eq!(details_bare.missing_match_exp_class_count, 0);

    // 2. Bare sight imported for specific vehicle WITHOUT patching, then switched to all_tanks
    //    with auto-patch!
    let spec_blk = tmp.path().join("short_75.blk");
    fs::write(&spec_blk, "thousandth:t=\"nato\"\nlineSizeMult:r=1.0\n").unwrap();
    let plan_spec = core.sniff_path(&spec_blk).unwrap();
    let rep_spec = core
        .commit_import(
            &plan_spec,
            vec![],
            CommitImportOptions {
                sight_scope_override: Some(wingman_core::SightScope::Vehicles(vec![
                    " us_m4a3_75 ".into(),
                    "us_m4a3_75".into(),
                ])),
                auto_add_match_exp_class: false,
                enable_in_active_playset: true,
                ..CommitImportOptions::default()
            },
        )
        .unwrap();
    let spec_id = rep_spec.import_report.imported[0].id().to_string();
    let deployed_veh = sights_root.join("us_m4a3_75/short_75.blk");
    assert!(deployed_veh.is_file());
    assert!(
        !fs::read_to_string(&deployed_veh)
            .unwrap()
            .contains("matchExpClass")
    );

    let details_spec = core.inspect_sight(&spec_id).unwrap();
    assert!(!details_spec.has_subdir_layout);
    assert_eq!(details_spec.target_dirs, vec!["us_m4a3_75"]);
    assert_eq!(details_spec.missing_match_exp_class_count, 1);

    // Update scope to AllTanks with auto-patch -> old vehicle dir removed, all_tanks patched!
    core.update_sight_scope(&spec_id, wingman_core::SightScope::AllTanks, true)
        .unwrap();
    assert!(!deployed_veh.exists());
    let deployed_spec_all = sights_root.join("all_tanks/short_75.blk");
    assert!(deployed_spec_all.is_file());
    assert!(
        fs::read_to_string(&deployed_spec_all)
            .unwrap()
            .contains("exp_SPAA:b=yes")
    );
    let details_after = core.inspect_sight(&spec_id).unwrap();
    assert_eq!(details_after.target_dirs, vec!["all_tanks"]);
    assert_eq!(details_after.missing_match_exp_class_count, 0);

    // 3. Structured `UserSights/<vehicle_id>/` pack preserves layout and rejects scope mutation
    let pack_zip = tmp.path().join("StructuredSights.zip");
    make_synthetic_zip(
        &pack_zip,
        &[
            (
                "UserSights/ussr_t_80u/t80.blk",
                b"thousandth:t=\"ussr\"\nlineSizeMult:r=1.0\n",
            ),
            (
                "UserSights/germ_leopard_2a7v/leo.blk",
                b"thousandth:t=\"nato\"\nlineSizeMult:r=1.0\n",
            ),
        ],
    );
    let plan_pack = core.sniff_path(&pack_zip).unwrap();
    let rep_pack = core
        .commit_import(
            &plan_pack,
            vec![],
            CommitImportOptions {
                // Attempted override must be ignored for structured packs!
                sight_scope_override: Some(wingman_core::SightScope::AllTanks),
                auto_add_match_exp_class: true,
                enable_in_active_playset: true,
                ..CommitImportOptions::default()
            },
        )
        .unwrap();
    let pack_id = rep_pack.import_report.imported[0].id().to_string();
    assert!(sights_root.join("ussr_t_80u/t80.blk").is_file());
    assert!(sights_root.join("germ_leopard_2a7v/leo.blk").is_file());

    let details_pack = core.inspect_sight(&pack_id).unwrap();
    assert!(details_pack.has_subdir_layout);
    assert_eq!(
        details_pack.target_dirs,
        vec!["germ_leopard_2a7v", "ussr_t_80u"]
    );
    assert_eq!(details_pack.missing_match_exp_class_count, 0);
    assert!(
        core.update_sight_scope(&pack_id, wingman_core::SightScope::AllTanks, false)
            .is_err()
    );
    assert!(core.patch_sight_match_exp_class(&pack_id).is_err());

    // Selective target filtering on structured pack: keeps ONLY supported selected subdirs
    core.update_sight_targets(
        &pack_id,
        Some(vec![
            "germ_leopard_2a7v".into(),
            "unsupported_vehicle_id".into(),
        ]),
        false,
    )
    .unwrap();
    assert!(sights_root.join("germ_leopard_2a7v/leo.blk").is_file());
    assert!(!sights_root.join("ussr_t_80u/t80.blk").exists());

    // Clear all targets on structured pack -> removes remaining deployed sight file
    core.update_sight_targets(&pack_id, Some(vec![]), false)
        .unwrap();
    assert!(!sights_root.join("germ_leopard_2a7v/leo.blk").exists());

    // Restore all supported targets (`None`) -> redeploys both
    core.update_sight_targets(&pack_id, None, false).unwrap();
    assert!(sights_root.join("ussr_t_80u/t80.blk").is_file());
    assert!(sights_root.join("germ_leopard_2a7v/leo.blk").is_file());
}

fn make_synthetic_dds_dxt5(width: u32, height: u32) -> Vec<u8> {
    let mut buf = vec![0u8; 128];
    buf[0..4].copy_from_slice(b"DDS ");
    buf[4..8].copy_from_slice(&124u32.to_le_bytes());
    buf[12..16].copy_from_slice(&height.to_le_bytes());
    buf[16..20].copy_from_slice(&width.to_le_bytes());
    buf[76..80].copy_from_slice(&32u32.to_le_bytes());
    buf[80..84].copy_from_slice(&0x4u32.to_le_bytes()); // DDPF_FOURCC
    buf[84..88].copy_from_slice(b"DXT5");
    buf
}

fn make_synthetic_dds_dx10_bc7(width: u32, height: u32) -> Vec<u8> {
    let mut buf = vec![0u8; 148];
    buf[0..4].copy_from_slice(b"DDS ");
    buf[4..8].copy_from_slice(&124u32.to_le_bytes());
    buf[12..16].copy_from_slice(&height.to_le_bytes());
    buf[16..20].copy_from_slice(&width.to_le_bytes());
    buf[76..80].copy_from_slice(&32u32.to_le_bytes());
    buf[80..84].copy_from_slice(&0x4u32.to_le_bytes());
    buf[84..88].copy_from_slice(b"DX10");
    buf[128..132].copy_from_slice(&98u32.to_le_bytes()); // DXGI_FORMAT_BC7_UNORM
    buf
}

#[test]
fn phase2_skins_sounds_hangars_missions_and_adopt_workflows() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);
    // Write a realistic game version marker (`content/pkg_main.ver`) and `lang/units.csv`
    fs::create_dir_all(wt_root.join("content")).unwrap();
    fs::write(wt_root.join("content/pkg_main.ver"), "2.41.0.18\n").unwrap();
    fs::write(
        wt_root.join("lang/units.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\
         \"su_27_shop\";\"Su-27\";\"\u{200B}苏-27\"\r\n\
         \"ussr_t_80u_0\";\"T-80U\";\"T-80U 主战坦克\"\r\n",
    )
    .unwrap();

    let sights_root = tmp.path().join("ModernUserSights");
    fs::create_dir_all(&sights_root).unwrap();

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(sights_root.clone()));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();

    let ps = core.create_playset("FullSuite").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    // 1. Skin with human-readable deploy folder, DDS headers, `.tga`->`.dds` mismatch, cover, rename, units.csv lookup
    let skin_zip = tmp.path().join("Su27_Azure.zip");
    let dxt5_bytes = make_synthetic_dds_dxt5(4096, 4096);
    let bc7_bytes = make_synthetic_dds_dx10_bc7(2048, 2048);
    make_synthetic_zip(
        &skin_zip,
        &[
            (
                "su_27.blk",
                b"name:t=\"user\"\r\n// preserve comment\r\nreplace_tex{\r\n  from:t=\"su_27_c*\"\r\n  to:t=\"su_27_c.tga\"\r\n}\r\nreplace_tex{\r\n  from:t=\"su_27_n*\"\r\n  to:t=\"su_27_n.dds\"\r\n}\r\n",
            ),
            ("su_27_c.dds", &dxt5_bytes),
            ("su_27_n.dds", &bc7_bytes),
        ],
    );

    let p_skin = core.sniff_path(&skin_zip).unwrap();
    let r_skin = core
        .commit_import(
            &p_skin,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap();
    let skin_id = r_skin.import_report.imported[0].id().to_string();

    // Verify localized vehicle name from `units.csv` (ZhCn default, `\u{200B}` stripped)
    let snap_zh = core.snapshot();
    let skin_item_zh = snap_zh
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin_id)
        .unwrap();
    assert_eq!(skin_item_zh.vehicle_display_names, vec!["苏-27"]);
    let initial_folder = skin_item_zh.record.effective_deploy_folder().to_owned();
    assert_eq!(initial_folder, "Su27_Azure");
    assert!(wt_root.join("UserSkins").join("Su27_Azure").is_dir());

    // Switch language to EnUs -> vehicle_display_names switches to English!
    core.set_language(Language::EnUs).unwrap();
    let snap_en = core.snapshot();
    assert_eq!(snap_en.skins.items[0].vehicle_display_names, vec!["Su-27"]);
    core.set_language(Language::ZhCn).unwrap();

    // Inspect skin: DDS specs + `.tga`->`.dds` mismatch detected!
    let skin_details = core.inspect_skin(&skin_id).unwrap();
    assert_eq!(skin_details.dds_textures.len(), 2);
    assert!(
        skin_details
            .dds_textures
            .iter()
            .any(|d| d.file_name == "su_27_c.dds" && d.width == 4096 && d.format == "DXT5")
    );
    assert!(
        skin_details
            .dds_textures
            .iter()
            .any(|d| d.file_name == "su_27_n.dds" && d.width == 2048 && d.format == "BC7")
    );
    assert_eq!(skin_details.extension_mismatches.len(), 1);
    assert_eq!(
        skin_details.extension_mismatches[0].referenced,
        "su_27_c.tga"
    );
    assert_eq!(
        skin_details.extension_mismatches[0].actual_on_disk,
        "su_27_c.dds"
    );

    // One-click lossless fix -> re-inspect clears mismatch & preserves comment!
    let (fix_report, _) = core.fix_skin_texture_extensions(&skin_id).unwrap();
    assert_eq!(fix_report.fixed_entries, 1);
    let skin_details_fixed = core.inspect_skin(&skin_id).unwrap();
    assert!(skin_details_fixed.extension_mismatches.is_empty());
    let deployed_blk = fs::read_to_string(wt_root.join("UserSkins/Su27_Azure/su_27.blk")).unwrap();
    assert!(deployed_blk.contains("// preserve comment"));
    assert!(deployed_blk.contains("to:t=\"su_27_c.dds\""));

    // Rename skin display name (with Chinese + spaces) -> keeps UserSkins/Su27_Azure untouched!
    core.rename_mod(ModKind::Skin, &skin_id, "苏-27 蓝色侧卫")
        .unwrap();
    assert!(wt_root.join("UserSkins/Su27_Azure").is_dir());
    assert_eq!(
        core.snapshot().skins.items[0].record.display_name,
        "苏-27 蓝色侧卫"
    );
    assert_eq!(
        core.snapshot().skins.items[0]
            .record
            .effective_deploy_folder(),
        "Su27_Azure"
    );

    // Edit in-game deploy folder separately -> moves UserSkins/Su27_Azure -> UserSkins/Su-27 Blue Flanker!
    let (next_folder, _) = core
        .set_skin_deploy_folder(&skin_id, "Su-27 Blue Flanker")
        .unwrap();
    assert_eq!(next_folder, "Su-27 Blue Flanker");
    assert!(!wt_root.join("UserSkins/Su27_Azure").exists());
    assert!(wt_root.join("UserSkins/Su-27 Blue Flanker").is_dir());
    assert_eq!(
        core.snapshot().skins.items[0].record.display_name,
        "苏-27 蓝色侧卫"
    );
    assert_eq!(
        core.snapshot().skins.items[0]
            .record
            .effective_deploy_folder(),
        "Su-27 Blue Flanker"
    );

    // 2. Sound FMOD major-version staleness & mark_sound_verified
    let snd_zip = tmp.path().join("CrewVoice.zip");
    make_synthetic_zip(&snd_zip, &[("_crew_dialogs_ground_zh.bank", b"BANKDATA")]);
    let p_snd = core.sniff_path(&snd_zip).unwrap();
    let snd_id = core
        .commit_import(
            &p_snd,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();

    // Freshly imported against 2.41.0.18 -> NOT stale
    let snap_snd_ok = core.snapshot();
    assert_eq!(snap_snd_ok.sounds.stale_count, 0);
    assert!(!snap_snd_ok.sounds.items[0].is_version_stale);

    // Game updates to 2.43.0.10 -> refresh_environment flags sound as stale!
    fs::write(wt_root.join("content/pkg_main.ver"), "2.43.0.10\n").unwrap();
    let snap_snd_stale = core.refresh_environment();
    assert_eq!(snap_snd_stale.sounds.stale_count, 1);
    assert!(snap_snd_stale.sounds.items[0].is_version_stale);

    // Mark verified -> stale clears!
    core.mark_sound_verified(&snd_id).unwrap();
    let snap_snd_verified = core.snapshot();
    assert_eq!(snap_snd_verified.sounds.stale_count, 0);
    assert!(!snap_snd_verified.sounds.items[0].is_version_stale);

    // 3. Hangar + Mission `content/` overlap detection
    let hangar_zip = tmp.path().join("SharedHangar.zip");
    make_synthetic_zip(
        &hangar_zip,
        &[
            (
                "my_hangar.blk",
                b"hangarMission:t=\"my_hangar_m.blk\"\ncameraPlanes:p2=1,1000\n",
            ),
            ("my_hangar_m.blk", b"mission_settings{}\n"),
            ("content/pkg_local/shared_asset.blk", b"v:i=1\n"),
        ],
    );
    let mission_zip = tmp.path().join("SharedMission.zip");
    make_synthetic_zip(
        &mission_zip,
        &[
            (
                "UserMissions/test_drive.blk",
                b"mission_settings{ mission{ name:t=\"td\" } }\n",
            ),
            ("content/pkg_local/shared_asset.blk", b"v:i=2\n"),
        ],
    );
    let hangar_id = core
        .commit_import(
            &core.sniff_path(&hangar_zip).unwrap(),
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();
    let mission_id = core
        .commit_import(
            &core.sniff_path(&mission_zip).unwrap(),
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();

    let h_details = core.inspect_hangar(&hangar_id, Some(&ps.id)).unwrap();
    assert_eq!(h_details.content_overlaps.len(), 1);
    assert_eq!(h_details.content_overlaps[0].other_mod_id, mission_id);
    assert_eq!(
        h_details.content_overlaps[0].relative_path,
        "content/pkg_local/shared_asset.blk"
    );

    let m_details = core.inspect_mission(&mission_id, Some(&ps.id)).unwrap();
    assert_eq!(m_details.content_overlaps.len(), 1);
    assert_eq!(m_details.content_overlaps[0].other_mod_id, hangar_id);

    // 4. Contextual non-destructive Adopt for Sights, Sounds, Missions
    fs::create_dir_all(sights_root.join("germ_tiger_h1")).unwrap();
    fs::write(
        sights_root.join("germ_tiger_h1/tiger_manual.blk"),
        "thousandth:t=\"real\"\n",
    )
    .unwrap();
    let adopted_sights = core.adopt_existing_user_sights().unwrap();
    assert_eq!(adopted_sights.len(), 1);
    assert!(sights_root.join("germ_tiger_h1/tiger_manual.blk").is_file());
    // Re-running adopt is idempotent (skips already-adopted name)
    assert!(core.adopt_existing_user_sights().unwrap().is_empty());

    fs::create_dir_all(wt_root.join("sound/mod")).unwrap();
    fs::write(wt_root.join("sound/mod/manual_rwr.bank"), b"MANUAL_BANK").unwrap();
    let adopted_sounds = core.adopt_existing_sound_mods().unwrap();
    assert_eq!(adopted_sounds.len(), 1);
    assert!(wt_root.join("sound/mod/manual_rwr.bank").is_file());
    assert!(core.adopt_existing_sound_mods().unwrap().is_empty());

    fs::create_dir_all(wt_root.join("UserMissions")).unwrap();
    fs::write(
        wt_root.join("UserMissions/manual_poly.blk"),
        "mission_settings{ mission{ name:t=\"manual_poly\" } }\n",
    )
    .unwrap();
    let adopted_missions = core.adopt_existing_user_missions().unwrap();
    assert_eq!(adopted_missions.len(), 1);
    assert!(wt_root.join("UserMissions/manual_poly.blk").is_file());
    assert!(core.adopt_existing_user_missions().unwrap().is_empty());
}

#[test]
fn direct_csv_workspace_fuzzy_search_diff_apply_and_zero_game_pollution() {
    use wingman_core::{
        LocDiffApplyItem, LocDiffKind, LocQueryParams, LocQueryScope, MANUAL_SOURCE_ID,
    };

    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WarThunder");
    setup_simulated_wt_dir(&wt_root);
    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));

    // Populate realistic official lang/*.csv base files (never to be mutated!)
    let official_menu = "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
                         exp_reasons/kill;Target destroyed;摧毁目标\r\n\
                         exp_reasons/critical_hit;Critical hit;致命伤\r\n\
                         mainmenu/welcome;Welcome {player};欢迎 {player}\r\n";
    let official_units = "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
                          us_m1a2_abrams_shop;M1A2 Abrams;M1A2 艾布拉姆斯\r\n\
                          us_m1a2_abrams_0;M1A2 Abrams;M1A2 艾布拉姆斯\r\n";
    fs::write(wt_root.join("lang/menu.csv"), official_menu).unwrap();
    fs::write(wt_root.join("lang/units.csv"), official_units).unwrap();

    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));

    let ps_active = core.create_playset("直编配置").unwrap();
    let ps_other = core.create_playset("备用配置").unwrap();
    core.switch_playset(Some(ps_active.id.clone())).unwrap();

    // 1. Direct inline CSV edit auto-saves and deploys cleanly via Paradigm A localization.blk
    core.set_loc_entry(
        &ps_active.id,
        "menu.csv",
        "exp_reasons/kill",
        "Chinese",
        "一\u{200B}发\\t入魂".into(),
        "手动编辑",
    )
    .unwrap();

    let snap = core.snapshot();
    assert_eq!(snap.overview.loc_modified_entries, 1);
    assert_eq!(snap.overview.loc_modified_files, 1);
    assert_eq!(snap.localization.modified_entry_count, 1);
    assert_eq!(snap.localization.sources.len(), 1);
    assert_eq!(snap.localization.sources[0].id, MANUAL_SOURCE_ID);

    // Official lang/menu.csv MUST remain byte-for-byte untouched!
    assert_eq!(
        fs::read_to_string(wt_root.join("lang/menu.csv")).unwrap(),
        official_menu
    );
    // Deployed modular CSV under lang/wt_wingman/ MUST contain pure CSV with ZERO source metadata!
    let blk_text = fs::read_to_string(wt_root.join("lang/localization.blk")).unwrap();
    assert!(blk_text.contains("%lang/wt_wingman/"));
    let deployed_rel = snap.localization.mounted_blk_entries[0]
        .strip_prefix("%lang/")
        .unwrap();
    let deployed_csv = fs::read_to_string(wt_root.join("lang").join(deployed_rel)).unwrap();
    assert!(deployed_csv.contains("exp_reasons/kill"));
    assert!(deployed_csv.contains("一\u{200B}发\\t入魂"));
    assert!(!deployed_csv.contains("source_id"));
    assert!(!deployed_csv.contains("手动编辑"));

    // 2. Cross-file fuzzy search matches both custom text & keys
    let (rows, total) = core.query_loc_rows(
        Some(&ps_active.id),
        &LocQueryParams {
            scope: LocQueryScope::AllFiles,
            language: "Chinese".into(),
            query: "一魂".into(),
            modified_only: false,
            source_filter: None,
            limit: None,
        },
    );
    assert_eq!(total, 1);
    assert_eq!(rows[0].key, "exp_reasons/kill");

    // 3. Import a community pack via 3-way Diff Preview & Selective Apply
    let pack_zip = tmp.path().join("community_loc.zip");
    make_synthetic_zip(
        &pack_zip,
        &[
            (
                "menu.csv",
                "<ID|readonly|noverify>;<Chinese>\r\n\
                 exp_reasons/kill;社区击杀\r\n\
                 exp_reasons/critical_hit;社区致命伤\r\n"
                    .as_bytes(),
            ),
            (
                "units.csv",
                "<ID|readonly|noverify>;<Chinese>\r\n\
                 us_m1a2_abrams_shop;M1A2 历史名称\r\n"
                    .as_bytes(),
            ),
        ],
    );
    let preview = core
        .preview_loc_pack_diff(Some(&ps_active.id), &pack_zip, None, Some("Chinese"), false)
        .unwrap();
    assert_eq!(preview.plan.conflict_count, 1); // exp_reasons/kill conflicts with manual edit
    assert_eq!(preview.plan.clean_count, 2); // critical_hit + us_m1a2_abrams_shop
    assert_eq!(preview.plan.entries[0].kind, LocDiffKind::Conflict);

    // Apply ONLY the 2 clean overrides (keep manual edit on conflict!)
    let apply_items: Vec<LocDiffApplyItem> = preview
        .plan
        .entries
        .iter()
        .filter(|e| e.kind == LocDiffKind::CleanOverride)
        .map(|e| LocDiffApplyItem {
            target_csv: e.target_csv.clone(),
            key: e.key.clone(),
            language: e.language.clone(),
            value: e.incoming_value.clone(),
            base_value: e.base_value.clone(),
        })
        .collect();
    let (batch_source_id, applied, _) = core
        .apply_loc_pack_diff(
            &ps_active.id,
            &preview.plan.pack_name,
            preview.plan.paradigm,
            &apply_items,
        )
        .unwrap();
    assert_eq!(applied, 2);
    let snap2 = core.snapshot();
    assert_eq!(snap2.localization.modified_entry_count, 3);
    assert_eq!(snap2.localization.modified_file_count, 2);
    assert_eq!(snap2.localization.sources.len(), 2);

    // 4. Game running guard: active playset edit refused, inactive playset edit succeeds!
    proc_checker.set_running(&["aces.exe"]);
    let err = core
        .set_loc_entry(
            &ps_active.id,
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "运行中修改".into(),
            "手动编辑",
        )
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Mods(ModsError::GameRunning { .. })
    ));

    let inactive_res = core
        .set_loc_entry(
            &ps_other.id,
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "备用击杀".into(),
            "手动编辑",
        )
        .unwrap();
    assert!(inactive_res.is_none());
    proc_checker.set_running(&[]);

    // 5. Per-source batch revert removes ONLY the imported batch; manual edit survives!
    let (reverted_batch, _) = core
        .revert_loc_source(&ps_active.id, &batch_source_id)
        .unwrap();
    assert_eq!(reverted_batch, 2);
    assert_eq!(core.snapshot().localization.modified_entry_count, 1);

    // 6. Single-entry revert & global revert cleanly unmount localization.blk!
    core.revert_loc_entry(&ps_active.id, "menu.csv", "exp_reasons/kill", "Chinese")
        .unwrap();
    let snap_clean = core.snapshot();
    assert_eq!(snap_clean.localization.modified_entry_count, 0);
    assert!(snap_clean.localization.mounted_blk_entries.is_empty());
    assert!(
        !fs::read_to_string(wt_root.join("lang/localization.blk"))
            .unwrap()
            .contains("wt_wingman")
    );
}

#[test]
fn user_sights_override_persists_and_mixed_kind_replace_checks_selected_variant_kind() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    fs::create_dir_all(&wt_root).unwrap();
    fs::write(wt_root.join("config.blk"), "sound{\n  enable_mod:b=no\n}\n").unwrap();

    let custom_sights = tmp.path().join("Saves/77777777/production/UserSights");
    fs::create_dir_all(&custom_sights).unwrap();

    let data_paths = DataPaths::from_root(tmp.path().join("WT-Wingman-Data"));
    let proc_checker = ToggleProcessChecker::default();

    // 1. Set explicit UserSights override -> persists across WingmanCore reopen.
    {
        let mut core =
            WingmanCore::open_with_process_checker(data_paths.clone(), proc_checker.clone())
                .unwrap();
        core.set_game_dir(wt_root.clone()).unwrap();
        core.set_user_sights_dir(Some(custom_sights.clone()));
        assert_eq!(
            core.snapshot().overview.active_user_sights_dir.as_deref(),
            Some(custom_sights.as_path())
        );
    }

    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();
    assert_eq!(
        core.snapshot().overview.active_user_sights_dir.as_deref(),
        Some(custom_sights.as_path()),
        "user_sights_dir_override must persist across restarts"
    );

    // 2. Import and enable a Skin mod in the active playset.
    let ps = core.create_playset("Skins").unwrap();
    core.switch_playset(Some(ps.id)).unwrap();

    let skin_zip = tmp.path().join("f16_v1.zip");
    make_synthetic_zip(
        &skin_zip,
        &[
            (
                "f_16c.blk",
                b"name:t=\"user\"\nreplace_tex{\n  from:t=\"f_16c_c*\"\n  to:t=\"f_16c_c.dds\"\n}\n",
            ),
            ("f_16c_c.dds", b"DDS_V1"),
        ],
    );
    let sniff_v1 = core.sniff_path(&skin_zip).unwrap();
    let skin_id = core
        .commit_import(
            &sniff_v1,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_string();

    // 3. Build a mixed-kind bundle (Sound + Skin) where primary_kind is Sound, select ONLY the Skin
    // variant with `replace_existing_id = Some(skin_id)` while aces.exe is running -> MUST be blocked!
    let mixed_zip = tmp.path().join("mixed_skin_sound.zip");
    make_synthetic_zip(
        &mixed_zip,
        &[
            (
                "skin_folder/f_16c.blk",
                b"name:t=\"user\"\nreplace_tex{\n  from:t=\"f_16c_c*\"\n  to:t=\"f_16c_c.dds\"\n}\n",
            ),
            ("skin_folder/f_16c_c.dds", b"DDS_V2"),
            ("sound_folder/_crew_dialogs_ground_zh.bank", b"BANK_V2"),
        ],
    );
    let mixed_sniff = core.sniff_path(&mixed_zip).unwrap();
    let skin_variant_id = match &mixed_sniff.outcome {
        SniffOutcome::Ready { kind, variants, .. } => {
            assert_eq!(*kind, ModKind::Sound, "primary kind should be Sound");
            variants
                .iter()
                .find(|v| v.kind == ModKind::Skin)
                .expect("skin variant present")
                .id
                .clone()
        }
        other => panic!("expected Ready mixed bundle, got {other:?}"),
    };

    proc_checker.set_running(&["aces.exe"]);
    let err = core
        .commit_import(
            &mixed_sniff,
            vec![skin_variant_id],
            CommitImportOptions {
                replace_existing_id: Some(skin_id),
                ..Default::default()
            },
        )
        .expect_err("replacing an active Skin mod via a Sound-primary mixed bundle must be blocked when aces.exe is running");
    assert!(
        err.to_string().contains("aces.exe")
            || matches!(
                err,
                wingman_core::CoreError::Mods(wingman_mods::ModsError::GameRunning { .. })
            ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn coordinator_two_stage_scan_commit_and_empty_legacy_adopt_skips_save() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    setup_simulated_wt_dir(&wt_root);
    fs::create_dir_all(wt_root.join("UserSkins/MyLocalSkin")).unwrap();
    fs::create_dir_all(wt_root.join("sound/mod")).unwrap();
    fs::create_dir_all(wt_root.join("UserMissions")).unwrap();
    fs::create_dir_all(wt_root.join("lang/ThirdPartyLoc")).unwrap();

    fs::write(
        wt_root.join("UserSkins/MyLocalSkin/f_16c.blk"),
        "name:t=\"user\"\nreplace_tex{ from:t=\"f16*\" to:t=\"f16.dds\" }\n",
    )
    .unwrap();
    fs::write(wt_root.join("UserSkins/MyLocalSkin/f16.dds"), b"DDS_LOCAL").unwrap();
    fs::write(
        wt_root.join("sound/mod/_crew_dialogs_ground_zh.bank"),
        b"RIFF\x14\x00\x00\x00FEV CREW",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserMissions/local_drive.blk"),
        "mission_settings{ mission{ name:t=\"local_drive\" } }\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("UserMissions/usr_local_drive.csv"),
        "<ID|readonly|noverify>;<English>\nmissions/local_drive;Local Drive\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("lang/localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/ThirdPartyLoc/custom.csv\"\r\n}\r\n",
    )
    .unwrap();
    fs::write(
        wt_root.join("lang/ThirdPartyLoc/custom.csv"),
        "<ID|readonly|noverify>;<Chinese>\nk;v\n",
    )
    .unwrap();

    let empty_sights = tmp.path().join("EmptyUserSights");
    fs::create_dir_all(&empty_sights).unwrap();

    let data_root = tmp.path().join("WT-Wingman-Data");
    let data_paths = DataPaths::from_root(data_root.clone());
    let proc_checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(data_paths, proc_checker.clone()).unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(empty_sights));
    core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap();

    // Verify empty legacy adopt does NOT rewrite `library.json` when nothing was adopted.
    let lib_json = data_root.join("library.json");
    assert!(!lib_json.exists());
    assert!(core.adopt_existing_user_sights().unwrap().is_empty());
    assert!(
        !lib_json.exists(),
        "adopt_existing_user_sights must not write library.json when adopted is empty"
    );

    // Create an inactive playset to enable adopted mods into without disturbing <WT_ROOT>
    let ps = core.create_playset("Adopted Playset").unwrap();

    // Stage 1: read-only scan across all surfaces
    let scan = core.scan_local_surfaces(None).unwrap();
    let scanned_root = scan.game_dir.as_deref().unwrap_or(&wt_root);
    let selected: Vec<String> = scan
        .candidates
        .iter()
        .filter(|c| c.selected_by_default && c.source_path.starts_with(scanned_root))
        .map(|c| c.id.clone())
        .collect();
    assert_eq!(selected.len(), 5); // 2 Skins (player_private_skin + MyLocalSkin) + 1 Sound + 1 Mission + 1 Loc

    // Stage 2: commit & enable in inactive playset
    let commit = core
        .commit_adopt_candidates(selected, Some(ps.id.clone()))
        .unwrap();
    assert_eq!(commit.adopted.len(), 4); // 2 Skins + 1 Sound + 1 Mission
    assert_eq!(commit.loc_candidates.len(), 1);
    assert_eq!(
        commit.enabled_in_playset_id.as_deref(),
        Some(ps.id.as_str())
    );
    assert!(commit.reconcile_report.is_none()); // inactive playset -> no deploy

    let snap = core.snapshot_for_playset(Some(&ps.id));
    assert_eq!(snap.skins.items.len(), 2);
    assert!(snap.skins.items.iter().all(|s| s.enabled));
    assert_eq!(snap.sounds.items.len(), 1);
    assert!(snap.sounds.items[0].enabled);
    assert_eq!(snap.missions.items.len(), 1);
    assert!(snap.missions.items[0].enabled);
}

#[test]
fn set_deploy_strategy_reconciles_immediately_and_handles_running_game() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("War Thunder");
    let data_root = tmp.path().join("data");
    setup_simulated_wt_dir(&wt_root);

    let checker = ToggleProcessChecker::default();
    let mut core =
        WingmanCore::open_with_process_checker(DataPaths::from_root(data_root), checker.clone())
            .unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    let ps = core.create_playset("Default").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    // Import & enable a skin under default AutoHardlink strategy.
    let skin_zip = tmp.path().join("t90m_skin.zip");
    {
        let f = File::create(&skin_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opt = SimpleFileOptions::default();
        zw.start_file("Aemeath/ussr_t_90m_2020.blk", opt).unwrap();
        zw.write_all(b"name:t=\"user\"\nreplace_tex{\n  from:t=\"t_90m_body_c*\"\n  to:t=\"Body_c.dds\"\n}\n")
            .unwrap();
        zw.start_file("Aemeath/Body_c.dds", opt).unwrap();
        zw.write_all(b"DDS_BYTES").unwrap();
        zw.finish().unwrap();
    }

    let sniff = core.sniff_path(&skin_zip).unwrap();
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
    let initial_reconcile = commit
        .reconcile_report
        .expect("enabling skin in active playset should reconcile immediately");
    assert_eq!(initial_reconcile.deployed_paths.len(), 1);
    let deployed_dir = wt_root.join(&initial_reconcile.deployed_paths[0]);
    assert!(deployed_dir.is_dir());
    assert!(
        !wingman_sys::is_directory_junction(&deployed_dir),
        "AutoHardlink must deploy skin as a real physical directory (never a junction)"
    );
    assert!(deployed_dir.join("ussr_t_90m_2020.blk").is_file());

    // 1. Switch AutoHardlink -> AlwaysCopy: immediately converts hardlinked files to physical copy.
    let copy_report = core
        .set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap()
        .expect("switching to AlwaysCopy should reconcile immediately");
    assert!(!copy_report.deployed_paths.is_empty());
    assert!(deployed_dir.is_dir());
    assert!(!wingman_sys::is_directory_junction(&deployed_dir));
    assert!(deployed_dir.join("ussr_t_90m_2020.blk").is_file());

    // 2. No-op when selecting the already-active strategy.
    assert!(
        core.set_deploy_strategy(DeployStrategy::AlwaysCopy)
            .unwrap()
            .is_none()
    );

    // 3. Switch AlwaysCopy -> AutoHardlink: immediately upgrades same-volume copy back to file hardlinks.
    let link_report = core
        .set_deploy_strategy(DeployStrategy::AutoHardlink)
        .unwrap()
        .expect("switching back to AutoHardlink should reconcile immediately");
    assert!(!link_report.deployed_paths.is_empty());
    assert!(!wingman_sys::is_directory_junction(&deployed_dir));
    assert!(deployed_dir.join("ussr_t_90m_2020.blk").is_file());

    // 4. While War Thunder is running: strategy is still persisted, reconcile returns GameRunning.
    checker.set_running(&["aces.exe"]);
    let err = core
        .set_deploy_strategy(DeployStrategy::AlwaysCopy)
        .unwrap_err();
    assert!(
        matches!(err, CoreError::Mods(ModsError::GameRunning { .. })),
        "expected GameRunning error, got {err:?}"
    );
    assert_eq!(
        core.snapshot().settings.settings.deploy_strategy,
        DeployStrategy::AlwaysCopy
    );
}
