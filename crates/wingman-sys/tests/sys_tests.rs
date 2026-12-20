use std::fs;
use std::path::Path;

use tempfile::TempDir;
use wingman_sys::{
    DataDirSource, DeployedLinkMethod, LinkStrategy, MockProcessChecker, ProcessChecker,
    SystemProcessChecker, atomic_write, atomic_write_str, create_directory_junction,
    deploy_directory, deploy_file, extract_cli_data_dir, fast_copy, is_directory_junction,
    is_read_only, is_same_volume, remove_directory_junction, resolve_app_paths_with,
    strip_verbatim_prefix, verified_copy,
};

#[test]
fn atomic_write_creates_and_replaces_without_leftover_temps() {
    let dir = TempDir::new().expect("tempdir");
    let target = dir.path().join("sub").join("config.blk");

    atomic_write_str(&target, "first=1\n").expect("first write");
    assert_eq!(fs::read_to_string(&target).unwrap(), "first=1\n");

    atomic_write(&target, b"second=2\n").expect("second write");
    assert_eq!(fs::read_to_string(&target).unwrap(), "second=2\n");

    let entries: Vec<_> = fs::read_dir(target.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["config.blk"]);
}

#[test]
fn verified_copy_and_same_volume_hardlink_work() {
    let dir = TempDir::new().expect("tempdir");
    let src = dir.path().join("src.bank");
    let payload: Vec<u8> = (0..131_072).map(|i| (i % 251) as u8).collect();
    fs::write(&src, &payload).unwrap();

    let copied = dir.path().join("copied.bank");
    let n = verified_copy(&src, &copied).expect("verified copy");
    assert_eq!(n, payload.len() as u64);
    assert_eq!(fs::read(&copied).unwrap(), payload);

    assert!(is_same_volume(&src, &dir.path().join("future/sub/file.bank")).unwrap());

    let linked = dir.path().join("linked.bank");
    let method = deploy_file(&src, &linked, LinkStrategy::AutoHardlink).expect("deploy hardlink");
    assert!(matches!(
        method,
        DeployedLinkMethod::Hardlink | DeployedLinkMethod::VerifiedCopy
    ));
    assert_eq!(fs::read(&linked).unwrap(), payload);

    let always_copy = dir.path().join("always_copy.bank");
    let method2 = deploy_file(&src, &always_copy, LinkStrategy::AlwaysCopy).expect("always copy");
    assert_eq!(method2, DeployedLinkMethod::VerifiedCopy);
    assert_eq!(fs::read(&always_copy).unwrap(), payload);
}

#[test]
fn directory_junction_create_detect_and_safe_remove() {
    let dir = TempDir::new().expect("tempdir");
    let target = dir.path().join("library_skin");
    fs::create_dir_all(&target).unwrap();
    let tex = target.join("body.dds");
    fs::write(&tex, b"DDS_PAYLOAD").unwrap();

    let link = dir.path().join("game_userskins").join("my_skin");
    create_directory_junction(&target, &link).expect("create junction");
    assert!(is_directory_junction(&link));
    assert_eq!(fs::read(link.join("body.dds")).unwrap(), b"DDS_PAYLOAD");

    // Removing the junction MUST preserve the original target directory and files!
    remove_directory_junction(&link).expect("remove junction");
    assert!(!link.exists());
    assert!(tex.is_file());
    assert_eq!(fs::read(&tex).unwrap(), b"DDS_PAYLOAD");

    // Refuses to remove a normal directory as a junction.
    assert!(remove_directory_junction(&target).is_err());

    // deploy_directory with AutoHardlink vs AlwaysCopy
    let deployed = dir.path().join("deployed_dir");
    let method = deploy_directory(&target, &deployed, LinkStrategy::AutoHardlink).unwrap();
    assert_eq!(method, DeployedLinkMethod::DirectoryJunction);
    assert!(is_directory_junction(&deployed));
    remove_directory_junction(&deployed).unwrap();

    let copied_dir = dir.path().join("copied_dir");
    let method_copy = deploy_directory(&target, &copied_dir, LinkStrategy::AlwaysCopy).unwrap();
    assert_eq!(method_copy, DeployedLinkMethod::VerifiedCopy);
    assert!(!is_directory_junction(&copied_dir));
    assert_eq!(
        fs::read(copied_dir.join("body.dds")).unwrap(),
        b"DDS_PAYLOAD"
    );
}

#[test]
fn read_only_detection_works() {
    let dir = TempDir::new().expect("tempdir");
    let file = dir.path().join("config.blk");
    fs::write(&file, b"sound{}").unwrap();
    assert!(!is_read_only(&file).unwrap());

    let mut perms = fs::metadata(&file).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&file, perms).unwrap();
    assert!(is_read_only(&file).unwrap());

    // Clean up readonly flag so TempDir cleanup succeeds on Windows.
    let mut perms = fs::metadata(&file).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&file, perms).unwrap();
}

#[test]
fn process_checker_mock_and_system_smoke() {
    let idle = MockProcessChecker::idle();
    assert!(!idle.is_war_thunder_running());
    assert!(idle.running_war_thunder_processes().is_empty());

    let running = MockProcessChecker::with_names(["explorer.exe", "ACES.EXE", "aces-be.exe"]);
    assert!(running.is_war_thunder_running());
    let wt = running.running_war_thunder_processes();
    assert_eq!(wt.len(), 2);

    let min_cpu = MockProcessChecker::with_names(["aces-min-cpu.exe"]);
    assert!(min_cpu.is_war_thunder_running());

    // SystemProcessChecker smoke test: querying a nonexistent executable returns empty.
    let sys = SystemProcessChecker;
    assert!(
        sys.running_processes_matching(&["definitely_not_a_real_wt_binary_12345.exe"])
            .is_empty()
    );
}

#[test]
fn app_paths_resolution_and_cli_parsing() {
    assert_eq!(
        extract_cli_data_dir(["wt-wingman", "--data-dir", r"D:\WTData"]),
        Some(Path::new(r"D:\WTData").to_path_buf())
    );
    assert_eq!(
        extract_cli_data_dir(["wt-wingman", r"--data-dir=D:\WTData2"]),
        Some(Path::new(r"D:\WTData2").to_path_buf())
    );
    assert_eq!(extract_cli_data_dir(["wt-wingman"]), None);

    let root = TempDir::new().expect("tempdir");
    let exe_dir = root.path().join("install");
    let env_dir = root.path().join("env_data");
    let cli_dir = root.path().join("cli_data");
    let fallback_dir = root.path().join("fallback_data");
    fs::create_dir_all(&exe_dir).unwrap();

    // Default uses <exe_dir>/data when writable.
    let default_paths =
        resolve_app_paths_with(None, None, Some(&exe_dir), Some(&fallback_dir)).unwrap();
    assert_eq!(default_paths.source, DataDirSource::ExeDir);
    assert_eq!(default_paths.data_dir, exe_dir.join("data"));
    assert_eq!(
        default_paths.library_dir,
        exe_dir.join("data").join("library")
    );
    assert_eq!(
        default_paths.backups_dir,
        exe_dir.join("data").join("backups")
    );

    // Env overrides exe_dir.
    let env_paths =
        resolve_app_paths_with(None, Some(&env_dir), Some(&exe_dir), Some(&fallback_dir)).unwrap();
    assert_eq!(env_paths.source, DataDirSource::EnvVar);
    assert_eq!(env_paths.data_dir, env_dir);

    // CLI overrides env.
    let cli_paths = resolve_app_paths_with(
        Some(&cli_dir),
        Some(&env_dir),
        Some(&exe_dir),
        Some(&fallback_dir),
    )
    .unwrap();
    assert_eq!(cli_paths.source, DataDirSource::CliArg);
    assert_eq!(cli_paths.data_dir, cli_dir);

    // Fallback used when exe_dir is absent (or blocked by a file where `data` would be).
    let blocked_exe = root.path().join("blocked_exe");
    fs::create_dir_all(&blocked_exe).unwrap();
    fs::write(blocked_exe.join("data"), b"not a dir").unwrap();
    let fb_paths =
        resolve_app_paths_with(None, None, Some(&blocked_exe), Some(&fallback_dir)).unwrap();
    assert_eq!(fb_paths.source, DataDirSource::UserLocalFallback);
    assert_eq!(fb_paths.data_dir, fallback_dir);
    fb_paths.ensure_dirs().unwrap();
    assert!(fb_paths.library_dir.is_dir());
    assert!(fb_paths.backups_dir.is_dir());
}

#[test]
fn fast_copy_preserves_existing_hardlink_source() {
    let dir = TempDir::new().expect("tempdir");
    let lib_a = dir.path().join("lib_a.bank");
    let lib_b = dir.path().join("lib_b.bank");
    fs::write(&lib_a, b"ORIGINAL_A_DATA").unwrap();
    fs::write(&lib_b, b"REPLACEMENT_B_LONGER_DATA").unwrap();

    let dst = dir.path().join("game/sound/mod/crew.bank");
    deploy_file(&lib_a, &dst, LinkStrategy::AutoHardlink).unwrap();
    assert_eq!(fs::read(&dst).unwrap(), b"ORIGINAL_A_DATA");

    // fast_copy onto an existing hardlink must unlink dst first so lib_a is never overwritten!
    let n = fast_copy(&lib_b, &dst).unwrap();
    assert_eq!(n, b"REPLACEMENT_B_LONGER_DATA".len() as u64);
    assert_eq!(fs::read(&dst).unwrap(), b"REPLACEMENT_B_LONGER_DATA");
    assert_eq!(
        fs::read(&lib_a).unwrap(),
        b"ORIGINAL_A_DATA",
        "immutable library source must never be modified through a hardlink"
    );
}

#[test]
fn strips_verbatim_prefix_cleanly() {
    let normal = Path::new(r"C:\Games\War Thunder");
    assert_eq!(strip_verbatim_prefix(normal), normal);
    #[cfg(windows)]
    {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Games\War Thunder")),
            Path::new(r"C:\Games\War Thunder")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\wt")),
            Path::new(r"\\server\share\wt")
        );
    }
}
