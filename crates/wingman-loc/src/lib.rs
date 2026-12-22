//! Headless War Thunder localization CSV parser/writer, paradigm detector, declarative overlay
//! model, native `localization.blk` mounter, and deterministic Rebase compiler.
//!
//! Zero UI dependencies. Preserves War Thunder Chinese localization special characters
//! (`\t`, literal `\\t`, and zero-width space `\u{200B}`) verbatim across every parse,
//! diff, compile, and serialize operation.

pub mod blk;
pub mod compiler;
pub mod csv;
pub mod detect;
pub mod error;
pub mod export;
pub mod overlay;
pub mod validate;
pub mod workspace;

pub use blk::{
    LocBlkDiagnostics, LocalizationBlk, OFFICIAL_LANG_CSV_FILES, is_official_lang_csv_name,
    mount_overlay_entries, normalize_blk_lang_entry, strip_lang_prefix, unmount_overlay_entries,
    validate_lang_relative_entry,
};
pub use compiler::{
    CompileReport, KeyDiagnostic, ModularDeployReport, OverlayConflict, WINGMAN_MODULAR_DIR,
    build_overlay_csv_table, compile_overlays_onto_table, compile_overlays_to_dir,
    deploy_modular_overlays, deploy_workspace_modular, rebase_overlays_against_base,
    undeploy_modular_overlays,
};
pub use csv::{CsvRow, CsvTable, DetectedEncoding, LineEnding, is_id_header, strip_angle_brackets};
pub use detect::{
    CsvClassification, DetectedLocPack, LocCsvCandidate, PackJsonMetadata, classify_csv,
    infer_target_csv_domain, inspect_loc_directory, is_mission_or_testdrive_csv,
};
pub use error::LocError;
pub use export::{LocExportReport, export_workspace_as_paradigm_a_dir};
pub use overlay::{
    CsvDiffResult, LocOverlay, ModularCsvFile, OVERLAY_SCHEMA_VERSION, diff_csv_tables,
    extract_modular_overlay, extract_pack_json_overlay, extract_table_entries,
    import_csv_as_overlay,
};
pub use validate::{
    LocValidationIssue, LocValidationKind, LocValidationSeverity, extract_color_tags,
    validate_loc_entry,
};
pub use workspace::{
    LocBaseCatalog, LocBaseFile, LocBaseFingerprint, LocDiffApplyItem, LocDiffEntry,
    LocDiffFileStat, LocDiffKind, LocDiffPlan, LocOverrideEntry, LocQueryParams, LocQueryScope,
    LocRowHandle, LocRowRef, LocRowView, LocSourceKind, LocSourceRecord, LocSourceSummary,
    LocWorkspace, MANUAL_SOURCE_ID, WORKSPACE_SCHEMA_VERSION, apply_diff_items_to_workspace,
    compute_pack_diff, detect_missing_placeholders, extract_detected_pack_patches,
    fuzzy_match_score, has_special_loc_chars, is_base_stale, is_kill_message_key,
    make_diff_entry_id, materialize_row_handle, query_workspace_handles, query_workspace_rows,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;
    use wingman_config::LocParadigm;

    #[test]
    fn csv_preserves_tabs_literal_backslash_t_and_zwsp_verbatim() {
        let raw = "<ID|readonly|noverify>;<Chinese>;<English>\r\n\
                   mainmenu/custom;新\\t改\\t进\t汉化;Custom\r\n\
                   mainmenu/exit;退\u{200B}出\u{200B}游\u{200B}戏;Exit\r\n\
                   gui/multiline;\"第一行;含分号\"\"引号\"\"\n第二\u{200B}行\\t保留\";\"Line 1\nLine 2\"\r\n";

        let table = CsvTable::parse_bytes(raw.as_bytes()).unwrap();
        assert_eq!(table.encoding, DetectedEncoding::Utf8);
        assert_eq!(table.line_ending, LineEnding::Crlf);
        assert_eq!(table.rows.len(), 3);

        assert_eq!(table.rows[0].get(1), Some("新\\t改\\t进\t汉化"));
        assert_eq!(
            table.rows[1].get(1),
            Some("退\u{200B}出\u{200B}游\u{200B}戏")
        );
        assert_eq!(
            table.rows[2].get(1),
            Some("第一行;含分号\"引号\"\n第二\u{200B}行\\t保留")
        );

        // Round-trip write and re-parse preserves every byte of those characters!
        let serialized = table.to_bytes();
        let reparsed = CsvTable::parse_bytes(&serialized).unwrap();
        assert_eq!(reparsed, table);
    }

    #[test]
    fn csv_handles_bom_gb18030_standalone_cr_and_fullwidth_header() {
        // UTF-8 BOM + fullwidth pipe header
        let mut bom_bytes = vec![0xEF, 0xBB, 0xBF];
        bom_bytes.extend_from_slice(
            "<ID｜readonly｜noverify>;<Chinese>;<TChinese>;<max_chars>\r\n\
             美空;;;\r\n\
             p-26a_shop;玩具\u{200B}枪;玩具\u{200B}槍;\r\n"
                .as_bytes(),
        );
        let bom_table = CsvTable::parse_bytes(&bom_bytes).unwrap();
        assert_eq!(bom_table.encoding, DetectedEncoding::Utf8Bom);
        assert_eq!(bom_table.find_column("Chinese"), Some(1));
        assert_eq!(bom_table.find_column("TChinese"), Some(2));
        assert!(bom_table.rows[0].is_blank_or_divider(&[1, 2]));
        assert_eq!(bom_table.rows[1].get(1), Some("玩具\u{200B}枪"));
        assert!(bom_table.to_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));

        // Standalone \r (#7190 style) with trailing spaces after closing quote
        let cr_csv = "<ID|readonly|noverify>;<Chinese>;<Comments>\r\
                      \"missions/Test\";\"测试任务\"; \r\
                      \"missions/Test/obj\";\"完成目标\"; \r";
        let cr_table = CsvTable::parse_bytes(cr_csv.as_bytes()).unwrap();
        assert_eq!(cr_table.line_ending, LineEnding::Cr);
        assert_eq!(cr_table.rows.len(), 2);
        assert_eq!(cr_table.rows[0].key(), "missions/Test");
        assert_eq!(cr_table.rows[0].get(1), Some("测试任务"));
        assert!(is_mission_or_testdrive_csv("usr_Test.csv", &cr_table));

        // GB18030 fallback (#677 style)
        let (gb_bytes, _, _) =
            encoding_rs::GB18030.encode("<ID|readonly|noverify>;<Chinese>\r\nkey_gb;测试中文\r\n");
        let gb_table = CsvTable::parse_bytes(&gb_bytes).unwrap();
        assert_eq!(gb_table.encoding, DetectedEncoding::Gb18030);
        assert_eq!(gb_table.rows[0].get(1), Some("测试中文"));
    }

    #[test]
    fn blk_mount_and_unmount_preserves_official_entries_and_formatting() {
        let original = "english_us:t=\"English\"\r\n\
                        \r\n\
                        locTable{\r\n\
                          file:t=\"%lang/menu.csv\"\r\n\
                          file:t=\"%lang/units.csv\"\r\n\
                        }\r\n\
                        \r\n\
                        locTableFull{\r\n\
                          file:t=\"%lang/units.csv\"\r\n\
                        }\r\n";

        let blk = LocalizationBlk::parse(original).unwrap();
        assert_eq!(blk.official_entries(), vec!["menu.csv", "units.csv"]);
        assert!(blk.custom_overlay_entries().is_empty());

        // UTF-8 BOM + multibyte comments must never trigger UTF-8 char-boundary panics
        let with_bom = format!("\u{feff}// 中文注释\r\n{original}");
        let blk_bom = LocalizationBlk::parse(&with_bom).unwrap();
        assert_eq!(blk_bom.official_entries(), vec!["menu.csv", "units.csv"]);

        let mounted = mount_overlay_entries(
            original,
            &[],
            &[
                "wt_wingman/newzh/NewZh_units.csv".into(),
                "wt_wingman/custom/custom_menu.csv".into(),
            ],
        )
        .unwrap();

        let parsed_mounted = LocalizationBlk::parse(&mounted).unwrap();
        assert_eq!(
            parsed_mounted.official_entries(),
            vec!["menu.csv", "units.csv"]
        );
        assert_eq!(
            parsed_mounted.custom_overlay_entries(),
            vec![
                "wt_wingman/newzh/NewZh_units.csv",
                "wt_wingman/custom/custom_menu.csv"
            ]
        );
        // locTableFull untouched
        assert_eq!(parsed_mounted.loc_table_full, vec!["%lang/units.csv"]);

        // Re-mounting replaces previous managed entries cleanly
        let remounted = mount_overlay_entries(
            &mounted,
            &[
                "%lang/wt_wingman/newzh/NewZh_units.csv".into(),
                "%lang/wt_wingman/custom/custom_menu.csv".into(),
            ],
            &["wt_wingman/other/other_units.csv".into()],
        )
        .unwrap();
        let parsed_remounted = LocalizationBlk::parse(&remounted).unwrap();
        assert_eq!(
            parsed_remounted.custom_overlay_entries(),
            vec!["wt_wingman/other/other_units.csv"]
        );

        // Unmounting restores exact clean state
        let unmounted = unmount_overlay_entries(
            &remounted,
            &["%lang/wt_wingman/other/other_units.csv".into()],
        )
        .unwrap();
        assert_eq!(unmounted, original);
    }

    #[test]
    fn diff_compile_and_rebase_with_conflicts_and_orphans() {
        let base_v1 = CsvTable::parse_bytes(
            "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
             kill/air;Aircraft destroyed;击\u{200B}落敌机\r\n\
             kill/ground;Target destroyed;摧毁目标\r\n\
             old/deprecated;Old;旧词条\r\n"
                .as_bytes(),
        )
        .unwrap();

        let modified = CsvTable::parse_bytes(
            "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
             kill/air;Aircraft destroyed;击\\t落\\t敌\\t机！\r\n\
             kill/ground;Target destroyed;摧毁目标\r\n\
             old/deprecated;Old;旧词条改\r\n"
                .as_bytes(),
        )
        .unwrap();

        // Paradigm B diff extracts ONLY the 2 changed keys (skipping unchanged kill/ground)
        let diff = diff_csv_tables(&base_v1, &modified, Some(&["Chinese".into()]));
        assert_eq!(diff.modified_key_count, 2);
        assert_eq!(diff.unchanged_key_count, 1);
        assert!(diff.changed_entries.contains_key("kill/air"));
        assert!(diff.changed_entries.contains_key("old/deprecated"));
        assert!(!diff.changed_entries.contains_key("kill/ground"));

        let ov1 = import_csv_as_overlay(
            "ov-community",
            "Community",
            LocParadigm::FullCsvReplacement,
            "menu.csv",
            &modified,
            Some(&base_v1),
            Some(&["Chinese".into()]),
        );

        let mut ov2 = LocOverlay::new("ov-killpreset", "Kill Preset", LocParadigm::CustomOverlay);
        ov2.set_entry(
            "menu.csv",
            "kill/air",
            "Chinese",
            "空\u{200B}中\u{200B}击\u{200B}杀",
        );

        // Now simulate a major WT update: `old/deprecated` removed, `new/vehicle` added!
        let dir = TempDir::new().unwrap();
        let base_v2_dir = dir.path().join("base_v2");
        let out_dir = dir.path().join("lang_out");
        fs::create_dir_all(&base_v2_dir).unwrap();
        fs::write(
            base_v2_dir.join("menu.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
             kill/air;Aircraft destroyed;击\u{200B}落敌机\r\n\
             kill/ground;Target destroyed;摧毁目标\r\n\
             new/vehicle;Su-30SM;苏-30SM\r\n",
        )
        .unwrap();

        let report =
            rebase_overlays_against_base(&base_v2_dir, &out_dir, &[ov1.clone(), ov2.clone()])
                .unwrap();

        // ov2 won conflict on kill/air over ov1; old/deprecated flagged as orphan; new/vehicle preserved!
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].loser_overlay_id, "ov-community");
        assert_eq!(report.conflicts[0].winner_overlay_id, "ov-killpreset");
        assert_eq!(report.orphan_keys.len(), 1);
        assert_eq!(report.orphan_keys[0].key, "old/deprecated");

        let rebased = CsvTable::parse_file(&out_dir.join("menu.csv")).unwrap();
        let idx = rebased.key_index();
        assert_eq!(
            rebased.rows[idx["kill/air"]].get(2),
            Some("空\u{200B}中\u{200B}击\u{200B}杀")
        );
        assert_eq!(rebased.rows[idx["new/vehicle"]].get(2), Some("苏-30SM"));
        assert!(!idx.contains_key("old/deprecated"));

        // Also test native localization.blk modular deployment
        let lang_dir = dir.path().join("wt_lang");
        fs::create_dir_all(&lang_dir).unwrap();
        fs::write(
            lang_dir.join("localization.blk"),
            "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n}\r\n",
        )
        .unwrap();
        let deploy = deploy_modular_overlays(&lang_dir, &[ov1, ov2], &[]).unwrap();
        assert_eq!(deploy.mounted_blk_entries.len(), 2);
        let blk_after = LocalizationBlk::parse_file(&lang_dir.join("localization.blk")).unwrap();
        assert_eq!(blk_after.custom_overlay_entries().len(), 2);

        // Undeploy restores clean localization.blk
        undeploy_modular_overlays(&lang_dir, &deploy.mounted_blk_entries).unwrap();
        let blk_clean = LocalizationBlk::parse_file(&lang_dir.join("localization.blk")).unwrap();
        assert!(blk_clean.custom_overlay_entries().is_empty());
    }
}
