use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tempfile::TempDir;
use wingman_core::{CommitImportOptions, DataPaths, ModKind, ThemeMode, WingmanCore};
use wingman_sys::{ProcessChecker, RunningProcess};
use zip::write::SimpleFileOptions;

#[derive(Debug, Clone)]
struct ToggleableProcessChecker {
    running: Arc<AtomicBool>,
}

impl ToggleableProcessChecker {
    fn new(initial: bool) -> Self {
        Self {
            running: Arc::new(AtomicBool::new(initial)),
        }
    }

    fn set_running(&self, value: bool) {
        self.running.store(value, Ordering::SeqCst);
    }
}

impl ProcessChecker for ToggleableProcessChecker {
    fn running_processes_matching(&self, _names: &[&str]) -> Vec<RunningProcess> {
        self.running_war_thunder_processes()
    }

    fn running_war_thunder_processes(&self) -> Vec<RunningProcess> {
        if self.running.load(Ordering::SeqCst) {
            vec![RunningProcess {
                pid: 4242,
                name: "aces.exe".to_owned(),
            }]
        } else {
            Vec::new()
        }
    }
}

fn create_fake_wt_root(dir: &Path) {
    fs::create_dir_all(dir.join("win64")).unwrap();
    fs::create_dir_all(dir.join("lang")).unwrap();
    fs::create_dir_all(dir.join("UserSkins")).unwrap();
    fs::create_dir_all(dir.join("sound").join("mod")).unwrap();
    fs::write(dir.join("win64").join("aces.exe"), b"fake").unwrap();
    fs::write(dir.join("config.blk"), "graphics {\n}\n").unwrap();
    fs::write(
        dir.join("lang").join("units.csv"),
        "\"<ID|readonly|noverify>\";\"English\";\"Chinese\"\r\n\
         \"f_16c_shop\";\"F-16C\";\"F-16C 战隼\"\r\n\
         \"mig_29_shop\";\"MiG-29\";\"米格-29\"\r\n",
    )
    .unwrap();
}

fn make_uncompressed_rgba_dds(width: u32, height: u32) -> Vec<u8> {
    let mut buf = vec![0u8; 128];
    buf[0..4].copy_from_slice(b"DDS ");
    buf[4..8].copy_from_slice(&124u32.to_le_bytes()); // dwSize
    buf[8..12].copy_from_slice(&0x1007u32.to_le_bytes()); // dwFlags
    buf[12..16].copy_from_slice(&height.to_le_bytes()); // dwHeight
    buf[16..20].copy_from_slice(&width.to_le_bytes()); // dwWidth
    buf[76..80].copy_from_slice(&32u32.to_le_bytes()); // ddspf.dwSize
    buf[80..84].copy_from_slice(&0x41u32.to_le_bytes()); // DDPF_RGB | DDPF_ALPHAPIXELS
    buf[88..92].copy_from_slice(&32u32.to_le_bytes()); // dwRGBBitCount
    buf
}

fn write_skin_zip(zip_path: &Path, folder_name: &str, vehicle_id: &str, dds_dim: (u32, u32)) {
    let file = fs::File::create(zip_path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    let blk = format!(
        "name:t=\"user\"\n\
         replace_tex{{\n\
           from:t=\"{vehicle_id}_c*\"\n\
           to:t=\"{vehicle_id}_c.dds\"\n\
         }}\n"
    );
    zip.start_file(format!("{folder_name}/{vehicle_id}.blk"), opts)
        .unwrap();
    zip.write_all(blk.as_bytes()).unwrap();

    zip.start_file(format!("{folder_name}/{vehicle_id}_c.dds"), opts)
        .unwrap();
    zip.write_all(&make_uncompressed_rgba_dds(dds_dim.0, dds_dim.1))
        .unwrap();
    zip.finish().unwrap();
}

fn write_sound_zip(zip_path: &Path, bank_name: &str) {
    let file = fs::File::create(zip_path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    zip.start_file(format!("sound/mod/{bank_name}"), opts)
        .unwrap();
    zip.write_all(b"RIFFfakebankdata").unwrap();
    zip.finish().unwrap();
}

fn write_loc_pack_zip(zip_path: &Path) {
    let file = fs::File::create(zip_path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    let csv = "\"<ID|readonly|noverify>\";\"English\";\"Chinese\"\r\n\
               \"f_16c_shop\";\"F-16C Viper\";\"F-16C 毒蛇\"\r\n\
               \"mig_29_shop\";\"MiG-29 Fulcrum\";\"米格-29 支点\"\r\n";
    zip.start_file("units.csv", opts).unwrap();
    zip.write_all(csv.as_bytes()).unwrap();
    zip.finish().unwrap();
}

#[test]
fn staged_sniff_commit_batch_reuses_staging_and_persists_dds_summary() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("wt");
    let data_root = tmp.path().join("data");
    create_fake_wt_root(&wt_root);

    // Seed an orphan folder inside `<backup_dir>/.staging/` before opening WingmanCore.
    let orphan_staging = data_root.join(".staging").join("orphaned_crash_extract");
    fs::create_dir_all(&orphan_staging).unwrap();
    fs::write(orphan_staging.join("leftover.txt"), b"orphan").unwrap();
    // Sibling sentinel outside `.staging/` must NEVER be touched.
    let sibling_sentinel = data_root.join("keep_me.txt");
    fs::write(&sibling_sentinel, b"safe").unwrap();

    let mut core = WingmanCore::open_with_process_checker(
        DataPaths::from_root(data_root.clone()),
        ToggleableProcessChecker::new(false),
    )
    .unwrap();
    assert!(
        !orphan_staging.exists(),
        "orphaned .staging entry must be cleaned on startup"
    );
    assert!(
        sibling_sentinel.is_file(),
        "files outside .staging must never be touched"
    );

    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    let ps = core.create_playset("Combat").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    // 1. Single staged sniff -> delete original zip -> commit_import MUST succeed from staging!
    let skin1_zip = tmp.path().join("skin_alpha.zip");
    write_skin_zip(&skin1_zip, "alpha_camo", "f_16c", (4096, 4096));
    let plan1 = core.sniff_path_staged(&skin1_zip).unwrap();
    fs::remove_file(&skin1_zip).unwrap(); // Proves commit_import does zero re-extraction!

    let report1 = core
        .commit_import(
            &plan1,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report1.import_report.imported.len(), 1);
    assert!(report1.reconcile_report.is_some());

    let skin1_id = report1.import_report.imported[0].id().to_owned();
    let rec1 = core.store().library.get_skin(&skin1_id).unwrap();
    assert_eq!(
        rec1.dds_summary.as_deref(),
        Some("4K · RGBA32"),
        "dds_summary must be persisted onto SkinRecord on staged import"
    );

    // 2. Batch staged sniff -> delete source zips -> commit_imports_batch in ONE batch!
    let skin2_zip = tmp.path().join("skin_beta.zip");
    let sound_zip = tmp.path().join("sound_pack.zip");
    write_skin_zip(&skin2_zip, "beta_camo", "mig_29", (2048, 2048));
    write_sound_zip(&sound_zip, "aircraft_engines.bank");

    let plan2 = core.sniff_path_staged(&skin2_zip).unwrap();
    let plan3 = core.sniff_path_staged(&sound_zip).unwrap();
    fs::remove_file(&skin2_zip).unwrap();
    fs::remove_file(&sound_zip).unwrap();

    let rev_before_batch = core.snapshot().revision;
    let batch_reports = core
        .commit_imports_batch(vec![
            (
                plan2,
                vec![],
                CommitImportOptions {
                    enable_in_active_playset: true,
                    ..Default::default()
                },
            ),
            (
                plan3,
                vec![],
                CommitImportOptions {
                    enable_in_active_playset: true,
                    ..Default::default()
                },
            ),
        ])
        .unwrap();

    assert_eq!(batch_reports.len(), 2);
    assert_eq!(
        core.snapshot().revision,
        rev_before_batch + 1,
        "commit_imports_batch must execute ONE snapshot rebuild for the whole batch"
    );
    let snap = core.snapshot();
    assert_eq!(snap.skins.total_count, 2);
    assert_eq!(snap.skins.enabled_count, 2);
    assert_eq!(snap.sounds.total_count, 1);
    assert_eq!(snap.sounds.enabled_count, 1);
    assert!(
        wt_root
            .join("sound")
            .join("mod")
            .join("aircraft_engines.bank")
            .exists()
    );

    // 3. Staged sniff followed by discard_staged_import removes staging entry immediately.
    let cancel_zip = tmp.path().join("skin_cancel.zip");
    write_skin_zip(&cancel_zip, "cancel_camo", "f_16c", (1024, 1024));
    let _plan_cancel = core.sniff_path_staged(&cancel_zip).unwrap();
    let staging_dir = data_root.join(".staging");
    let staged_count_before = fs::read_dir(&staging_dir).unwrap().count();
    assert!(staged_count_before >= 1);

    core.discard_staged_import(&cancel_zip);
    let staged_count_after = fs::read_dir(&staging_dir).map(|it| it.count()).unwrap_or(0);
    assert_eq!(
        staged_count_after, 0,
        "discard_staged_import must immediately delete staging tempdir"
    );
}

#[test]
fn refresh_running_processes_does_not_reload_catalog_and_reuses_untouched_slices() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("wt");
    let data_root = tmp.path().join("data");
    create_fake_wt_root(&wt_root);

    let checker = ToggleableProcessChecker::new(false);
    let mut core =
        WingmanCore::open_with_process_checker(DataPaths::from_root(data_root), checker.clone())
            .unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));

    let snap_before = core.snapshot();
    assert!(!snap_before.overview.game_running);
    assert_eq!(
        snap_before
            .overview
            .vehicle_names
            .get("f_16c")
            .map(String::as_str),
        Some("F-16C 战隼")
    );

    // Mutate `<WT_ROOT>/lang/units.csv` on disk to prove `refresh_running_processes` does NOT
    // re-parse `lang/*.csv`.
    fs::write(
        wt_root.join("lang").join("units.csv"),
        "\"<ID|readonly|noverify>\";\"English\";\"Chinese\"\r\n\
         \"f_16c_shop\";\"CHANGED\";\"已修改\"\r\n",
    )
    .unwrap();

    checker.set_running(true);
    let snap_after = core.refresh_running_processes();

    assert!(snap_after.overview.game_running);
    assert_eq!(snap_after.overview.running_processes, vec!["aces.exe"]);
    // Cached vehicle names and untouched slices MUST be preserved by Arc pointer identity!
    assert!(Arc::ptr_eq(
        &snap_before.overview.vehicle_names,
        &snap_after.overview.vehicle_names
    ));
    assert_eq!(
        snap_after
            .overview
            .vehicle_names
            .get("f_16c")
            .map(String::as_str),
        Some("F-16C 战隼")
    );
    assert!(Arc::ptr_eq(&snap_before.skins, &snap_after.skins));
    assert!(Arc::ptr_eq(&snap_before.sounds, &snap_after.sounds));
    assert!(Arc::ptr_eq(&snap_before.sights, &snap_after.sights));
    assert!(Arc::ptr_eq(
        &snap_before.localization,
        &snap_after.localization
    ));
    assert!(Arc::ptr_eq(&snap_before.hangars, &snap_after.hangars));
    assert!(Arc::ptr_eq(&snap_before.missions, &snap_after.missions));
    assert!(Arc::ptr_eq(&snap_before.settings, &snap_after.settings));
}

#[test]
fn preview_loc_pack_diff_mut_reuses_staged_cache_on_language_switch() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("wt");
    let data_root = tmp.path().join("data");
    create_fake_wt_root(&wt_root);

    let mut core = WingmanCore::open_with_process_checker(
        DataPaths::from_root(data_root.clone()),
        ToggleableProcessChecker::new(false),
    )
    .unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    let ps = core.create_playset("LocTest").unwrap();

    let loc_zip = tmp.path().join("custom_loc_pack.zip");
    write_loc_pack_zip(&loc_zip);

    // First call stages & caches the parsed `ExtractedLocPackForDiff`.
    let preview_zh = core
        .preview_loc_pack_diff_mut(Some(&ps.id), &loc_zip, None, Some("Chinese"), false)
        .unwrap();
    assert_eq!(preview_zh.plan.clean_count, 2);
    assert!(
        preview_zh
            .plan
            .entries
            .iter()
            .all(|e| e.language == "Chinese")
    );

    // Delete the original archive on disk: switching language_filter MUST succeed purely in memory!
    fs::remove_file(&loc_zip).unwrap();

    let preview_en = core
        .preview_loc_pack_diff_mut(
            Some(&ps.id),
            &loc_zip,
            Some(&preview_zh.selected_variant_id),
            Some("English"),
            false,
        )
        .unwrap();
    assert_eq!(preview_en.plan.clean_count, 2);
    assert!(
        preview_en
            .plan
            .entries
            .iter()
            .all(|e| e.language == "English")
    );

    let preview_all = core
        .preview_loc_pack_diff_mut(
            Some(&ps.id),
            &loc_zip,
            Some(&preview_zh.selected_variant_id),
            None,
            false,
        )
        .unwrap();
    assert_eq!(preview_all.plan.clean_count, 4);

    // Closing Diff Review discards the staged extraction.
    core.discard_staged_import(&loc_zip);
    let staging_dir: PathBuf = data_root.join(".staging");
    let remaining = fs::read_dir(&staging_dir).map(|it| it.count()).unwrap_or(0);
    assert_eq!(remaining, 0);
}

#[test]
fn incremental_domain_snapshots_reuse_arc_ptr_eq_on_untouched_slices() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("wt");
    let data_root = tmp.path().join("data");
    create_fake_wt_root(&wt_root);

    let mut core = WingmanCore::open_with_process_checker(
        DataPaths::from_root(data_root),
        ToggleableProcessChecker::new(false),
    )
    .unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    let ps = core.create_playset("Main").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    let skin_zip = tmp.path().join("skin_ptr.zip");
    write_skin_zip(&skin_zip, "ptr_camo", "f_16c", (2048, 2048));
    let plan = core.sniff_path_staged(&skin_zip).unwrap();
    let committed = core
        .commit_import(&plan, vec![], CommitImportOptions::default())
        .unwrap();
    let skin_id = committed.import_report.imported[0].id().to_owned();

    // 1. Starring a skin ONLY rebuilds `skins`, reusing all 7 other slices by `Arc::ptr_eq`.
    let snap0 = core.snapshot();
    core.set_mod_favorite(ModKind::Skin, &skin_id, true)
        .unwrap();
    let snap1 = core.snapshot();
    assert!(!Arc::ptr_eq(&snap0.skins, &snap1.skins));
    assert!(Arc::ptr_eq(&snap0.overview, &snap1.overview));
    assert!(Arc::ptr_eq(&snap0.sounds, &snap1.sounds));
    assert!(Arc::ptr_eq(&snap0.sights, &snap1.sights));
    assert!(Arc::ptr_eq(&snap0.localization, &snap1.localization));
    assert!(Arc::ptr_eq(&snap0.hangars, &snap1.hangars));
    assert!(Arc::ptr_eq(&snap0.missions, &snap1.missions));
    assert!(Arc::ptr_eq(&snap0.settings, &snap1.settings));

    // 2. Changing theme mode ONLY rebuilds `settings`.
    core.set_theme_mode(ThemeMode::Dark).unwrap();
    let snap2 = core.snapshot();
    assert!(!Arc::ptr_eq(&snap1.settings, &snap2.settings));
    assert!(Arc::ptr_eq(&snap1.overview, &snap2.overview));
    assert!(Arc::ptr_eq(&snap1.skins, &snap2.skins));
    assert!(Arc::ptr_eq(&snap1.sounds, &snap2.sounds));
    assert!(Arc::ptr_eq(&snap1.sights, &snap2.sights));
    assert!(Arc::ptr_eq(&snap1.localization, &snap2.localization));
    assert!(Arc::ptr_eq(&snap1.hangars, &snap2.hangars));
    assert!(Arc::ptr_eq(&snap1.missions, &snap2.missions));

    // 3. Toggling a skin in the active playset ONLY rebuilds `skins` and `overview`.
    core.toggle_mod_in_playset(&ps.id, ModKind::Skin, &skin_id, true)
        .unwrap();
    let snap3 = core.snapshot();
    assert!(!Arc::ptr_eq(&snap2.skins, &snap3.skins));
    assert!(!Arc::ptr_eq(&snap2.overview, &snap3.overview));
    assert!(Arc::ptr_eq(&snap2.sounds, &snap3.sounds));
    assert!(Arc::ptr_eq(&snap2.sights, &snap3.sights));
    assert!(Arc::ptr_eq(&snap2.localization, &snap3.localization));
    assert!(Arc::ptr_eq(&snap2.hangars, &snap3.hangars));
    assert!(Arc::ptr_eq(&snap2.missions, &snap3.missions));
    assert!(Arc::ptr_eq(&snap2.settings, &snap3.settings));
}
