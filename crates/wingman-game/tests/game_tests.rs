use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use wingman_game::{
    CONFIG_BACKUP_FILENAME, ConfigBlkManager, ConfigPatchRequest, GameError, GamePaths,
    InstallSource, discover_from_candidates, extract_version_from_yup_bytes, parse_epic_manifest,
    parse_steam_app_manifest_installdir, parse_steam_library_folders, read_game_version,
    validate_game_root,
};
use wingman_sys::MockProcessChecker;

#[test]
fn parses_modern_and_legacy_steam_libraryfolders_vdf_and_acf() {
    let modern_vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
        "label"     ""
        "apps"
        {
            "236390"    "65432100000"
        }
    }
    "1"
    {
        "path"      "D:\\SteamLibrary"
    }
}
"#;
    let libs = parse_steam_library_folders(modern_vdf);
    assert_eq!(
        libs,
        vec![
            PathBuf::from(r"C:\Program Files (x86)\Steam"),
            PathBuf::from(r"D:\SteamLibrary"),
        ]
    );

    let legacy_vdf = r#"
"LibraryFolders"
{
    "TimeNextStatsReport" "1700000000"
    "1" "E:\\Games\\Steam"
    "2" "F:\\SteamLib"
}
"#;
    let legacy_libs = parse_steam_library_folders(legacy_vdf);
    assert_eq!(
        legacy_libs,
        vec![
            PathBuf::from(r"E:\Games\Steam"),
            PathBuf::from(r"F:\SteamLib"),
        ]
    );

    let acf = r#"
"AppState"
{
    "appid"      "236390"
    "name"       "War Thunder"
    "installdir" "War Thunder"
}
"#;
    assert_eq!(
        parse_steam_app_manifest_installdir(acf).as_deref(),
        Some("War Thunder")
    );
}

#[test]
fn parses_epic_manifest_json() {
    let wt_manifest = r#"{
        "DisplayName": "War Thunder",
        "AppName": "WarThunderApp",
        "InstallLocation": "D:\\Epic Games\\WarThunder",
        "LaunchExecutable": "launcher.exe"
    }"#;
    assert_eq!(
        parse_epic_manifest(wt_manifest),
        Some(PathBuf::from(r"D:\Epic Games\WarThunder"))
    );

    let other_manifest = r#"{
        "DisplayName": "Unreal Engine",
        "AppName": "UE_5.4",
        "InstallLocation": "C:\\Program Files\\Epic Games\\UE_5.4"
    }"#;
    assert_eq!(parse_epic_manifest(other_manifest), None);
}

#[test]
fn reads_version_from_pkg_main_ver_and_yup() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("content")).unwrap();
    fs::write(dir.path().join("content/pkg_main.ver"), "2.43.0.45\n").unwrap();
    assert_eq!(read_game_version(dir.path()).as_deref(), Some("2.43.0.45"));

    // Falls back to warthunder.yup when pkg_main.ver is absent.
    fs::remove_file(dir.path().join("content/pkg_main.ver")).unwrap();
    let yup_bencoded = b"d4:info7:version9:2.45.1.124:name11:warthundere";
    fs::write(dir.path().join("warthunder.yup"), yup_bencoded).unwrap();
    assert_eq!(read_game_version(dir.path()).as_deref(), Some("2.45.1.12"));

    assert_eq!(
        extract_version_from_yup_bytes(b"\x00\x01binary2.59.0.73\x00tail").as_deref(),
        Some("2.59.0.73")
    );
}

#[test]
fn validates_and_deduplicates_multi_source_installations() {
    let root = TempDir::new().unwrap();
    let steam_wt = root.path().join("SteamWT");
    let gaijin_wt = root.path().join("GaijinWT");
    let invalid_dir = root.path().join("NotWT");

    fs::create_dir_all(steam_wt.join("content")).unwrap();
    fs::write(steam_wt.join("config.blk"), "sound{}\n").unwrap();
    fs::write(steam_wt.join("content/pkg_main.ver"), "2.43.0.45").unwrap();

    fs::create_dir_all(gaijin_wt.join("win64")).unwrap();
    fs::write(gaijin_wt.join("win64/aces.exe"), b"stub").unwrap();

    fs::create_dir_all(invalid_dir.join("content")).unwrap();

    assert!(validate_game_root(&steam_wt).is_ok());
    assert!(validate_game_root(&gaijin_wt).is_ok());
    assert!(matches!(
        validate_game_root(&invalid_dir),
        Err(GameError::InvalidGameRoot { .. })
    ));

    // Duplicate same directory under Gaijin then Steam -> deduplicated, Steam priority wins.
    let found = discover_from_candidates(&[
        (invalid_dir.clone(), InstallSource::Manual),
        (steam_wt.clone(), InstallSource::Gaijin),
        (steam_wt.join("."), InstallSource::Steam),
        (gaijin_wt.clone(), InstallSource::Gaijin),
    ]);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].source, InstallSource::Steam);
    assert_eq!(found[0].version.as_deref(), Some("2.43.0.45"));
    assert!(found[0].has_config_blk);
    assert!(found[0].has_content_dir);

    assert_eq!(found[1].source, InstallSource::Gaijin);
    assert!(found[1].has_aces_exe);
}

#[test]
fn game_paths_enforces_strict_surface_whitelist() {
    let root = PathBuf::from(r"D:\Games\War Thunder");
    let paths = GamePaths::new(root.clone());

    assert!(paths.is_within_allowed_surface(&paths.config_blk()));
    assert!(paths.is_within_allowed_surface(&paths.config_blk_backup()));
    assert!(paths.is_within_allowed_surface(&paths.user_skins_dir().join("my_skin/skin.blk")));
    assert!(paths.is_within_allowed_surface(&paths.sound_mod_dir().join("masterbank.bank")));
    assert!(paths.is_within_allowed_surface(&paths.user_sights_dir().join("all_tanks/s.blk")));
    assert!(paths.is_within_allowed_surface(&paths.user_missions_dir().join("m1/mission.blk")));
    assert!(paths.is_within_allowed_surface(&paths.lang_dir().join("menu.csv")));
    assert!(paths.is_within_allowed_surface(&root.join("island_block_v2.blk")));
    assert!(paths.is_within_allowed_surface(&root.join("testsite_hangar_mission.blk")));
    assert!(
        paths.is_within_allowed_surface(
            &paths
                .content_pkg_local_dir()
                .join("levels/asdasdasdd22.bin")
        )
    );

    // Disallowed game engine paths, surface root dirs themselves, & traversal attempts.
    assert!(!paths.is_within_allowed_surface(&paths.user_skins_dir()));
    assert!(!paths.is_within_allowed_surface(&paths.user_sights_dir()));
    assert!(!paths.is_within_allowed_surface(&paths.user_missions_dir()));
    assert!(!paths.is_within_allowed_surface(&paths.lang_dir()));
    assert!(!paths.is_within_allowed_surface(&paths.sound_mod_dir()));
    assert!(!paths.is_within_allowed_surface(&paths.content_pkg_local_dir()));
    assert!(!paths.is_within_allowed_surface(&paths.user_skins_dir().join(".")));
    assert!(!paths.is_within_allowed_surface(&paths.sound_mod_dir().join(".")));
    assert!(!paths.is_within_allowed_surface(&root.join("win64/aces.exe")));
    assert!(!paths.is_within_allowed_surface(&root.join("content/pkg_main.ver")));
    assert!(!paths.is_within_allowed_surface(&root.join("content/pkg_main/levels/a.bin")));
    assert!(!paths.is_within_allowed_surface(&root.join("sound/masterbank.bank")));
    assert!(!paths.is_within_allowed_surface(&root.join("READ ME!.txt")));
    assert!(!paths.is_within_allowed_surface(&root.join("UserSkins/../win64/aces.exe")));
    assert!(!paths.is_within_allowed_surface(&PathBuf::from(r"C:\Windows\System32\cmd.exe")));
}

#[test]
fn config_blk_manager_enforces_process_guard_readonly_and_backup() {
    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("config.blk");
    let original = concat!(
        "// Original player config\n",
        "sound{\n",
        "  speakerMode:t=\"auto\"\n",
        "  enable_mod:b=no\n",
        "}\n",
    );
    fs::write(&config_path, original).unwrap();

    // 1. Refuses modification when aces.exe is running.
    let running_mgr = ConfigBlkManager::with_process_checker(
        dir.path(),
        MockProcessChecker::with_names(["aces.exe"]),
    );
    let err = running_mgr
        .set_sound_mod_enabled(true)
        .expect_err("must block while aces.exe running");
    assert!(matches!(err, GameError::GameRunning { .. }));
    assert!(!dir.path().join(CONFIG_BACKUP_FILENAME).exists());

    // 2. Refuses modification when config.blk is read-only and NEVER silently clears read-only.
    let mut perms = fs::metadata(&config_path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&config_path, perms).unwrap();

    let idle_mgr = ConfigBlkManager::with_process_checker(dir.path(), MockProcessChecker::idle());
    let status = idle_mgr.inspect().unwrap();
    assert!(status.exists);
    assert!(status.is_read_only);
    assert_eq!(status.switches.enable_sound_mod, Some(false));

    let ro_err = idle_mgr
        .set_sound_mod_enabled(true)
        .expect_err("must refuse read-only config.blk");
    assert!(matches!(ro_err, GameError::ConfigReadOnly(_)));
    assert!(
        fs::metadata(&config_path).unwrap().permissions().readonly(),
        "read-only attribute must remain intact"
    );

    // Clear read-only attribute explicitly for writable patch test.
    let mut perms = fs::metadata(&config_path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&config_path, perms).unwrap();

    // 3. Patches cleanly, writes backup, preserves comments.
    let outcome = idle_mgr
        .apply_patch(&ConfigPatchRequest {
            enable_sound_mod: Some(true),
            test_localization: Some(true),
            hangar_blk: Some(Some("island_block_v2.blk".into())),
        })
        .expect("patch config.blk");
    assert!(outcome.changed);
    assert!(outcome.backup_created);
    assert_eq!(outcome.switches.enable_sound_mod, Some(true));
    assert_eq!(outcome.switches.test_localization, Some(true));
    assert_eq!(
        outcome.switches.hangar_blk.as_deref(),
        Some("island_block_v2.blk")
    );

    let inspected = idle_mgr.inspect().unwrap();
    assert_eq!(inspected.hangar_blk.as_deref(), Some("island_block_v2.blk"));

    let backup_text = fs::read_to_string(&outcome.backup_path).unwrap();
    assert_eq!(backup_text, original);

    let patched_text = fs::read_to_string(&config_path).unwrap();
    assert!(patched_text.contains("// Original player config\n"));
    assert!(patched_text.contains("enable_mod:b=yes"));
    assert!(patched_text.contains("testLocalization:b=yes"));
    assert!(patched_text.contains("hangarBlk:t=\"island_block_v2.blk\""));

    // 4. Re-applying identical switches is a no-op.
    let noop = idle_mgr
        .apply_patch(&ConfigPatchRequest {
            enable_sound_mod: Some(true),
            test_localization: Some(true),
            hangar_blk: Some(Some("island_block_v2.blk".into())),
        })
        .expect("idempotent patch");
    assert!(!noop.changed);
    assert!(!noop.backup_created);

    // 5. Update and remove hangarBlk via set_hangar_blk helper cleanly.
    let updated_hangar = idle_mgr
        .set_hangar_blk(Some("testsite_hangar.blk"))
        .expect("update hangar");
    assert!(updated_hangar.changed);
    assert_eq!(
        updated_hangar.switches.hangar_blk.as_deref(),
        Some("testsite_hangar.blk")
    );

    let removed_hangar = idle_mgr.set_hangar_blk(None).expect("remove hangar");
    assert!(removed_hangar.changed);
    assert_eq!(removed_hangar.switches.hangar_blk, None);
    assert_eq!(idle_mgr.inspect().unwrap().hangar_blk, None);

    // 6. Restores cleanly from backup (note: latest backup was before removing hangarBlk; write
    //    original back to test restore_from_backup deterministically).
    fs::write(&outcome.backup_path, original).unwrap();
    idle_mgr.restore_from_backup().expect("restore backup");
    assert_eq!(fs::read_to_string(&config_path).unwrap(), original);
}

#[test]
fn discover_installations_and_user_sights_smoke() {
    let dir = TempDir::new().unwrap();
    let saves = dir.path().join("Saves");
    for uid in ["99999999", "12345678", "55555555"] {
        fs::create_dir_all(saves.join(uid).join("production").join("UserSights")).unwrap();
    }
    fs::create_dir_all(
        saves
            .join("not_a_uid")
            .join("production")
            .join("UserSights"),
    )
    .unwrap();
    let game_root = dir.path().join("WarThunder");
    fs::create_dir_all(game_root.join("UserSights")).unwrap();

    let sights = wingman_game::discover_user_sights_in(&[saves], Some(&game_root));
    assert_eq!(sights.len(), 4);
    let uids: Vec<Option<&str>> = sights.iter().map(|s| s.account_uid.as_deref()).collect();
    assert_eq!(
        uids,
        vec![Some("12345678"), Some("55555555"), Some("99999999"), None]
    );
    assert!(sights[3].is_legacy_game_dir);

    // Smoke test live discovery does not panic regardless of whether WT is installed.
    let _found = wingman_game::discover_installations();
}

#[cfg(windows)]
#[test]
fn reads_pe_version_from_windows_executable_copy() {
    let notepad = std::path::Path::new(r"C:\Windows\System32\notepad.exe");
    if !notepad.is_file() {
        return;
    }
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("win64")).unwrap();
    fs::copy(notepad, dir.path().join("win64/aces.exe")).unwrap();
    let ver = read_game_version(dir.path()).expect("PE version from copied Windows binary");
    assert!(ver.split('.').count() == 4, "unexpected PE version: {ver}");
}

#[test]
fn builds_launch_commands_for_all_install_sources_and_validates_targets() {
    use wingman_game::{
        DetectedInstallation, EPIC_LAUNCH_URI, LaunchTarget, STEAM_LAUNCH_URI,
        build_launch_command, launch_target,
    };

    let dir = TempDir::new().unwrap();

    // 1. Steam -> steam://rungameid/236390
    let steam_install = DetectedInstallation {
        root: dir.path().join("SteamWT"),
        source: InstallSource::Steam,
        version: Some("2.59.0.73".into()),
        has_config_blk: true,
        has_aces_exe: true,
        has_content_dir: true,
    };
    assert_eq!(
        build_launch_command(&steam_install),
        LaunchTarget::Uri {
            uri: STEAM_LAUNCH_URI.to_owned(),
        }
    );

    // 2. Epic without launcher.exe -> Epic launcher URI; with launcher.exe -> executable
    let epic_root = dir.path().join("EpicWT");
    fs::create_dir_all(&epic_root).unwrap();
    let epic_install = DetectedInstallation {
        root: epic_root.clone(),
        source: InstallSource::Epic,
        version: None,
        has_config_blk: true,
        has_aces_exe: true,
        has_content_dir: true,
    };
    assert_eq!(
        build_launch_command(&epic_install),
        LaunchTarget::Uri {
            uri: EPIC_LAUNCH_URI.to_owned(),
        }
    );
    fs::write(epic_root.join("launcher.exe"), b"MZ").unwrap();
    assert_eq!(
        build_launch_command(&epic_install),
        LaunchTarget::Executable {
            program: epic_root.join("launcher.exe"),
            args: Vec::new(),
            working_dir: epic_root,
        }
    );

    // 3. Standalone (Gaijin) -> launcher.exe, fallback win64/aces.exe, fallback root aces.exe
    let gaijin_root = dir.path().join("GaijinWT");
    fs::create_dir_all(gaijin_root.join("win64")).unwrap();
    let gaijin_install = DetectedInstallation {
        root: gaijin_root.clone(),
        source: InstallSource::Gaijin,
        version: None,
        has_config_blk: true,
        has_aces_exe: true,
        has_content_dir: true,
    };
    // Neither exists yet -> falls back to <WT_ROOT>/win64/aces.exe
    assert_eq!(
        build_launch_command(&gaijin_install),
        LaunchTarget::Executable {
            program: gaijin_root.join("win64").join("aces.exe"),
            args: Vec::new(),
            working_dir: gaijin_root.clone(),
        }
    );
    // Only root aces.exe exists -> picks root aces.exe
    fs::write(gaijin_root.join("aces.exe"), b"MZ").unwrap();
    assert_eq!(
        build_launch_command(&gaijin_install),
        LaunchTarget::Executable {
            program: gaijin_root.join("aces.exe"),
            args: Vec::new(),
            working_dir: gaijin_root.clone(),
        }
    );
    // win64/aces.exe takes precedence over root aces.exe
    fs::write(gaijin_root.join("win64").join("aces.exe"), b"MZ").unwrap();
    assert_eq!(
        build_launch_command(&gaijin_install),
        LaunchTarget::Executable {
            program: gaijin_root.join("win64").join("aces.exe"),
            args: Vec::new(),
            working_dir: gaijin_root.clone(),
        }
    );
    // launcher.exe takes highest precedence for Gaijin & Manual
    fs::write(gaijin_root.join("launcher.exe"), b"MZ").unwrap();
    assert_eq!(
        build_launch_command(&gaijin_install),
        LaunchTarget::Executable {
            program: gaijin_root.join("launcher.exe"),
            args: Vec::new(),
            working_dir: gaijin_root.clone(),
        }
    );
    let manual_install = DetectedInstallation {
        source: InstallSource::Manual,
        ..gaijin_install
    };
    assert_eq!(
        build_launch_command(&manual_install),
        LaunchTarget::Executable {
            program: gaijin_root.join("launcher.exe"),
            args: Vec::new(),
            working_dir: gaijin_root,
        }
    );

    // 4. launch_target rejects missing executable and unsupported URI schemes
    let missing_exe = LaunchTarget::Executable {
        program: dir.path().join("does_not_exist.exe"),
        args: Vec::new(),
        working_dir: dir.path().to_path_buf(),
    };
    assert!(matches!(
        launch_target(&missing_exe),
        Err(GameError::LaunchFailed { .. })
    ));

    let bad_uri = LaunchTarget::Uri {
        uri: "javascript:alert(1)".to_owned(),
    };
    assert!(matches!(
        launch_target(&bad_uri),
        Err(GameError::LaunchFailed { .. })
    ));
}
