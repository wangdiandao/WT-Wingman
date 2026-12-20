use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;
use wingman_config::LocParadigm;
use wingman_loc::{
    CsvTable, DetectedEncoding, LineEnding, LocError, LocalizationBlk, deploy_modular_overlays,
    diff_csv_tables, extract_modular_overlay, extract_pack_json_overlay, import_csv_as_overlay,
    inspect_loc_directory, is_mission_or_testdrive_csv, undeploy_modular_overlays,
};

const SAMPLES_ROOT: &str = r"C:\Users\Lenovo\.gemini\antigravity\brain\4d613b45-2b46-4dbe-be17-8053a3808021\scratch\samples";

fn samples_dir() -> Option<PathBuf> {
    let p = PathBuf::from(SAMPLES_ROOT);
    p.is_dir().then_some(p)
}

/// Extracts a zip archive (handling GBK/UTF-8 filenames cleanly on Windows via Python `zipfile`)
/// into `dest`. If `extract_nested_zip` is true, also unpacks any `.zip` found at top level.
fn extract_zip_for_test(zip_path: &Path, dest: &Path, extract_nested_zip: bool) -> bool {
    let script = r#"
import sys, zipfile, pathlib

zip_path = pathlib.Path(sys.argv[1])
dest = pathlib.Path(sys.argv[2])
nested = sys.argv[3] == "1"

def unpack(zp, out_dir):
    with zipfile.ZipFile(zp) as z:
        for info in z.infolist():
            name = info.filename
            if not (info.flag_bits & 0x800):
                try:
                    name = name.encode("cp437").decode("gb18030")
                except Exception:
                    pass
            target = out_dir / name
            if info.is_dir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(z.read(info.filename))

unpack(zip_path, dest)
if nested:
    for inner in list(dest.glob("*.zip")):
        inner_dir = dest / "_nested"
        inner_dir.mkdir(parents=True, exist_ok=True)
        unpack(inner, inner_dir)
"#;

    let status = Command::new("python")
        .arg("-c")
        .arg(script)
        .arg(zip_path)
        .arg(dest)
        .arg(if extract_nested_zip { "1" } else { "0" })
        .status();

    matches!(status, Ok(s) if s.success())
}

#[test]
fn real_sample_7701_paradigm_a_modular_blk_newzh() {
    let Some(root) = samples_dir() else {
        eprintln!("skipping real_sample_7701: samples dir not present");
        return;
    };
    let zip = root.join("loc_ui/7701/现实名称新改进汉化2.59.0.73.zip");
    if !zip.is_file() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    assert!(extract_zip_for_test(&zip, tmp.path(), false));

    let detected = inspect_loc_directory(tmp.path()).unwrap();
    assert_eq!(detected.paradigm, LocParadigm::ModularBlkOverlay);
    assert_eq!(detected.modular_csv_files.len(), 14);

    let overlay =
        extract_modular_overlay("loc-7701", "现实名称新改进汉化", &detected, false).unwrap();
    assert_eq!(overlay.modular_files.len(), 14);
    assert!(
        overlay.entry_count() > 5_000,
        "expected >5000 entries, got {}",
        overlay.entry_count()
    );

    // Verify fullwidth header `<ID｜readonly｜noverify>` file (`NewZh_units.csv`) parsed cleanly!
    let units_patches = overlay.patches.get("units.csv").expect("units.csv patches");
    assert_eq!(
        units_patches
            .get("ships/uss_cv_immortal_0")
            .and_then(|m| m.get("Chinese"))
            .map(String::as_str),
        Some("航空母舰")
    );

    // Verify literal `\t` in NewZh_extra.csv is preserved verbatim!
    let extra_file = overlay
        .modular_files
        .iter()
        .find(|f| f.relative_path.ends_with("NewZh_extra.csv"))
        .expect("NewZh_extra.csv");
    let custom_info = extra_file
        .entries
        .get("mainmenu/custom_lang_info")
        .and_then(|m| m.get("Chinese"))
        .expect("mainmenu/custom_lang_info")
        .clone();
    assert!(
        custom_info.contains("\\t"),
        "expected literal \\t preserved, got {custom_info:?}"
    );

    // Deploy via native localization.blk mounting into a simulated <WT_ROOT>/lang/
    let sim_lang = TempDir::new().unwrap();
    fs::write(
        sim_lang.path().join("localization.blk"),
        "locTable{\r\n  file:t=\"%lang/units.csv\"\r\n  file:t=\"%lang/menu.csv\"\r\n}\r\n",
    )
    .unwrap();
    let report = deploy_modular_overlays(sim_lang.path(), &[overlay], &[]).unwrap();
    assert_eq!(report.mounted_blk_entries.len(), 14);

    let blk = LocalizationBlk::parse_file(&sim_lang.path().join("localization.blk")).unwrap();
    assert_eq!(blk.official_entries(), vec!["units.csv", "menu.csv"]);
    assert_eq!(blk.custom_overlay_entries().len(), 14);

    // Re-read deployed NewZh_extra.csv and confirm `\t` survived round-trip write!
    let deployed_extra =
        CsvTable::parse_file(&sim_lang.path().join("wt_wingman/loc-7701/NewZh_extra.csv")).unwrap();
    let idx = deployed_extra.key_index();
    let deployed_val = deployed_extra.rows[idx["mainmenu/custom_lang_info"]]
        .get(1)
        .unwrap();
    assert_eq!(deployed_val, custom_info);

    // Undeploy restores clean localization.blk
    undeploy_modular_overlays(sim_lang.path(), &report.mounted_blk_entries).unwrap();
    let blk_clean = LocalizationBlk::parse_file(&sim_lang.path().join("localization.blk")).unwrap();
    assert!(blk_clean.custom_overlay_entries().is_empty());
}

#[test]
fn real_sample_8730_paradigm_a_modular_blk_cnmod() {
    let Some(root) = samples_dir() else {
        return;
    };
    let zip = root.join("loc_ui/8730/2026.11.17.zip");
    if !zip.is_file() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    assert!(extract_zip_for_test(&zip, tmp.path(), false));

    let detected = inspect_loc_directory(tmp.path()).unwrap();
    assert_eq!(detected.paradigm, LocParadigm::ModularBlkOverlay);
    assert_eq!(detected.modular_csv_files.len(), 13);
    // `cnmod_armour_class.csv` exists inside cnmod/ even though not listed in localization.blk
    assert_eq!(detected.unreferenced_modular_csvs.len(), 1);

    let overlay = extract_modular_overlay("loc-8730", "cnmod", &detected, false).unwrap();

    // Verify literal `\t` preserved in cnmod_units.csv
    let units = overlay.patches.get("units.csv").expect("units.csv");
    assert_eq!(
        units
            .get("ships/uss_cv_immortal_0")
            .and_then(|m| m.get("Chinese"))
            .map(String::as_str),
        Some("航\\t空\\t母\\t舰")
    );

    // Verify quoted multiline entry in cnmod_extra.csv preserved with embedded newline and `\t`!
    let extra = overlay
        .modular_files
        .iter()
        .find(|f| f.relative_path.ends_with("cnmod_extra.csv"))
        .expect("cnmod_extra.csv");
    let hint = extra
        .entries
        .get("guiHints/customLang")
        .and_then(|m| m.get("Chinese"))
        .expect("guiHints/customLang");
    assert!(hint.contains('\n'), "expected multiline value preserved");
    assert!(hint.contains("\\t"), "expected literal \\t preserved");
    assert!(hint.contains("<color=@goodTextColor>"));
}

#[test]
fn real_sample_8640_paradigm_c_multi_variant_bom_zwsp() {
    let Some(root) = samples_dir() else {
        return;
    };
    let zip = root.join("loc_ui/8640/KACh.zip");
    if !zip.is_file() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    assert!(extract_zip_for_test(&zip, tmp.path(), false));

    let detected = inspect_loc_directory(tmp.path()).unwrap();
    assert_eq!(detected.paradigm, LocParadigm::MultiVariantCsv);
    assert_eq!(detected.csv_candidates.len(), 2);

    // Both variants must be inferred as targeting `units.csv` and grouped together!
    let variants = detected
        .multi_variant_groups
        .get("units.csv")
        .expect("units.csv multi-variant group");
    assert_eq!(variants.len(), 2);

    for cand in variants {
        assert_eq!(cand.languages, vec!["Chinese", "TChinese"]);
        let table = CsvTable::parse_file(&cand.path).unwrap();
        assert_eq!(table.encoding, DetectedEncoding::Utf8Bom);

        // Verify zero-width spaces (\u{200B}) are preserved verbatim across cells (e.g. TChinese)!
        let has_zwsp = table
            .rows
            .iter()
            .any(|r| r.cells.iter().any(|v| v.contains('\u{200B}')));
        assert!(
            has_zwsp,
            "expected \\u{{200B}} preserved in {}",
            cand.file_name
        );

        // Verify exact row & round-trip serialization preserves BOM and \u{200B}
        let idx = table.key_index();
        assert_eq!(
            table.rows[idx["us_mim_72_chaparral_shop"]].get(2),
            Some("M48A2 檞\u{200B}樹\u{200B}")
        );
        let serialized = table.to_bytes();
        assert!(serialized.starts_with(&[0xEF, 0xBB, 0xBF]));
        let reparsed = CsvTable::parse_bytes(&serialized).unwrap();
        assert_eq!(
            reparsed.rows[reparsed.key_index()["us_mim_72_chaparral_shop"]].get(2),
            Some("M48A2 檞\u{200B}樹\u{200B}")
        );

        // Import variant into overlay: divider row `美空;;;` must NOT appear as a key!
        let ov = import_csv_as_overlay(
            "loc-8640",
            &cand.file_name,
            LocParadigm::MultiVariantCsv,
            &cand.inferred_target,
            &table,
            None,
            None,
        );
        let units_map = ov.patches.get("units.csv").unwrap();
        assert!(!units_map.contains_key("美空"));
        assert!(units_map.contains_key("p-26a_34_m2_shop"));
    }
}

#[test]
fn real_sample_9444_paradigm_b_full_menu_csv_zwsp_and_diff() {
    let Some(root) = samples_dir() else {
        return;
    };
    let zip = root.join("loc_ui/9444/自定义文本.zip");
    if !zip.is_file() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    assert!(extract_zip_for_test(&zip, tmp.path(), false));

    let detected = inspect_loc_directory(tmp.path()).unwrap();
    assert_eq!(detected.paradigm, LocParadigm::FullCsvReplacement);
    assert_eq!(detected.csv_candidates.len(), 1);
    assert_eq!(detected.csv_candidates[0].file_name, "menu.csv");

    let table = CsvTable::parse_file(&detected.csv_candidates[0].path).unwrap();
    let zh_col = table.find_column("Chinese").expect("Chinese column");
    let idx = table.key_index();

    // Verify \u{200B} preserved in Chinese cells
    let demo_zh = table.rows[idx["demo"]].get(zh_col).unwrap();
    assert_eq!(demo_zh, "体\u{200B}验\u{200B}版");

    // Diff against an identical base except 1 modified row -> extracts ONLY 1 changed key!
    let mut synthetic_base = table.clone();
    synthetic_base.rows[idx["demo"]].set(zh_col, "官方体验版".to_string());
    let diff = diff_csv_tables(&synthetic_base, &table, Some(&["Chinese".into()]));
    assert_eq!(diff.modified_key_count, 1);
    assert_eq!(
        diff.changed_entries["demo"]["Chinese"],
        "体\u{200B}验\u{200B}版"
    );
}

#[test]
fn real_sample_9603_paradigm_d_pack_json_bundle() {
    let Some(root) = samples_dir() else {
        return;
    };
    let zip = root.join("loc_ui/9603/莉莉丝文本包v1.0.zip");
    if !zip.is_file() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    assert!(extract_zip_for_test(&zip, tmp.path(), true));

    let nested_dir = tmp.path().join("_nested");
    let detected = inspect_loc_directory(&nested_dir).unwrap();
    assert_eq!(detected.paradigm, LocParadigm::PackJsonBundle);

    let pj = detected.pack_json.as_ref().expect("pack.json metadata");
    assert_eq!(pj.name.as_deref(), Some("莉莉丝"));
    assert_eq!(pj.kind.as_deref(), Some("patch"));
    assert_eq!(pj.author.as_deref(), Some("晓倾赴约"));
    assert!(detected.csv_candidates.len() >= 50);

    // Check quoted-style benchmark.csv preserves \u{200B}
    let bench = detected
        .csv_candidates
        .iter()
        .find(|c| c.file_name == "benchmark.csv")
        .expect("benchmark.csv");
    let bench_table = CsvTable::parse_file(&bench.path).unwrap();
    assert!(bench_table.quote_all);
    let zh_col = bench_table.find_column("Chinese").unwrap();
    let idx = bench_table.key_index();
    assert_eq!(
        bench_table.rows[idx["benchmark/total"]].get(zh_col),
        Some("评\u{200B}分")
    );

    // Extract overlay using only Chinese column (quick smoke test on subset by passing a temp dir with pack.json + benchmark.csv)
    let mini = TempDir::new().unwrap();
    fs::copy(nested_dir.join("pack.json"), mini.path().join("pack.json")).unwrap();
    fs::copy(&bench.path, mini.path().join("benchmark.csv")).unwrap();
    let mini_detected = inspect_loc_directory(mini.path()).unwrap();
    let overlay = extract_pack_json_overlay(
        "loc-9603",
        "fallback",
        &mini_detected,
        None,
        Some(&["Chinese".into()]),
    )
    .unwrap();
    assert_eq!(overlay.name, "莉莉丝");
    let rec = overlay.to_mod_record(mini.path().to_path_buf(), 12_175, 1_700_000_000);
    assert_eq!(rec.pack_json_name.as_deref(), Some("莉莉丝"));
    assert_eq!(rec.pack_json_kind.as_deref(), Some("patch"));
}

#[test]
fn real_samples_7190_and_677_mission_testdrive_csvs_filtered_out() {
    let Some(root) = samples_dir() else {
        return;
    };

    // #7190: UserMissions/usr_NazisDownfall.csv has standalone `\r` line endings!
    let zip_7190 = root.join("mission/7190/NazisDownfall.zip");
    if zip_7190.is_file() {
        let tmp = TempDir::new().unwrap();
        assert!(extract_zip_for_test(&zip_7190, tmp.path(), false));

        let csv_path = tmp.path().join("UserMissions/usr_NazisDownfall.csv");
        let table = CsvTable::parse_file(&csv_path).unwrap();
        assert_eq!(table.line_ending, LineEnding::Cr);
        assert!(table.rows.len() >= 7);
        assert!(is_mission_or_testdrive_csv("usr_NazisDownfall.csv", &table));

        assert!(matches!(
            inspect_loc_directory(tmp.path()),
            Err(LocError::OnlyMissionCsvsFound { count: 1 })
        ));
    }

    // #677: TankPolygon/usr_TankPolygon_Base.csv has GB18030 encoding + campaigns/chapters keys!
    let zip_677 = root.join("testdrive/677/TankPolygon+Update+Pack+2.1.2.zip");
    if zip_677.is_file() {
        let tmp = TempDir::new().unwrap();
        assert!(extract_zip_for_test(&zip_677, tmp.path(), false));

        let csv_path = tmp.path().join("TankPolygon/usr_TankPolygon_Base.csv");
        let table = CsvTable::parse_file(&csv_path).unwrap();
        assert_eq!(table.encoding, DetectedEncoding::Gb18030);
        assert!(is_mission_or_testdrive_csv(
            "usr_TankPolygon_Base.csv",
            &table
        ));

        assert!(matches!(
            inspect_loc_directory(tmp.path()),
            Err(LocError::OnlyMissionCsvsFound { count: 1 })
        ));
    }
}
