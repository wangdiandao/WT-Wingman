use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tempfile::TempDir;
use wingman_core::{
    CommitImportOptions, CoreError, DataPaths, DeployStrategy, Language, ModKind, SniffOutcome,
    WingmanCore,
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

    // Verify physical deployed files
    assert!(wt_root.join("UserSkins").join(&skin_id).is_dir());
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

    assert!(!wt_root.join("UserSkins").join(&skin_id).exists());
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
    assert!(wt_root.join("UserSkins").join(&skin_id).is_dir());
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
    assert!(!wt_root.join("UserSkins").join(&skin_id).exists());
    assert!(!wt_root.join("sound/mod/aircraft_gui.bank").exists());
    assert!(!modern_sights.join("all_tanks/sight.blk").exists());

    // Remove mod from library cleanly
    core.remove_mod_from_library(ModKind::Skin, &skin_id)
        .unwrap();
    assert_eq!(core.snapshot().skins.total_count, 0);
}
