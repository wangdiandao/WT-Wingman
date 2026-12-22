use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use wingman_config::{atomic_write_raw, atomic_write_with_backup};

use crate::LocError;
use crate::blk::{
    LocalizationBlk, mount_overlay_entries, normalize_blk_lang_entry, unmount_overlay_entries,
};
use crate::csv::{CsvRow, CsvTable, write_csv_cell};
use crate::overlay::LocOverlay;
use crate::workspace::{LocOverrideEntry, LocWorkspace};

/// Subdirectory inside `<WT_ROOT>/lang/` where WT-Wingman writes mounted modular overlay CSVs.
pub const WINGMAN_MODULAR_DIR: &str = "wt_wingman";

/// Diagnostic describing an added or orphaned (deprecated upstream) localization key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyDiagnostic {
    pub overlay_id: String,
    pub target_csv: String,
    pub key: String,
    pub language: String,
}

/// Diagnostic recording a conflict where a higher-priority overlay overrode an earlier one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayConflict {
    pub target_csv: String,
    pub key: String,
    pub language: String,
    pub loser_overlay_id: String,
    pub winner_overlay_id: String,
}

/// Structured report produced by deterministic base-CSV compilation or post-update Rebase.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompileReport {
    /// Number of cell assignments applied onto base CSV tables.
    pub applied_entries: usize,
    /// Keys not present in base that were appended (when `append_missing_keys == true`).
    pub added_keys: Vec<KeyDiagnostic>,
    /// Keys present in overlays that no longer exist in the refreshed official base CSVs (Rebase).
    pub orphan_keys: Vec<KeyDiagnostic>,
    /// Conflicts where multiple enabled overlays modified the same `(target_csv, key, language)`.
    pub conflicts: Vec<OverlayConflict>,
    /// Filenames written to `output_lang_dir`.
    pub modified_files: Vec<String>,
}

/// Result of deploying overlays natively via `<WT_ROOT>/lang/localization.blk` mounting.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModularDeployReport {
    /// Files active on disk under `<WT_ROOT>/lang/wt_wingman/...` (relative to `<WT_ROOT>`).
    pub written_relative_paths: Vec<PathBuf>,
    /// `%lang/...` entries mounted into `<WT_ROOT>/lang/localization.blk`.
    pub mounted_blk_entries: Vec<String>,
    /// Total number of key rows emitted across all mounted overlay CSVs.
    pub total_entries_written: usize,
    /// Number of overlay CSV files actually rewritten to disk during this deployment call.
    pub rewritten_csv_count: usize,
    /// Whether `<WT_ROOT>/lang/localization.blk` was rewritten during this deployment call.
    pub blk_rewritten: bool,
}

/// Deploys ordered [`LocOverlay`]s natively via War Thunder's `localization.blk` `locTable`
/// mechanism, leaving all official `<WT_ROOT>/lang/*.csv` files completely untouched!
///
/// Each overlay is written as clean semicolon CSV table(s) under
/// `<lang_dir>/wt_wingman/<sanitized_overlay_id>/...` and registered at the bottom of
/// `locTable{ ... }` in `<lang_dir>/localization.blk` in priority order (later entries
/// override earlier ones in War Thunder's loader).
pub fn deploy_modular_overlays(
    lang_dir: &Path,
    overlays: &[LocOverlay],
    previously_managed_blk: &[String],
) -> Result<ModularDeployReport, LocError> {
    let blk_path = lang_dir.join("localization.blk");
    let blk_content = fs::read_to_string(&blk_path).map_err(|e| LocError::io(&blk_path, e))?;

    let mut report = ModularDeployReport::default();

    for overlay in overlays {
        let safe_id = sanitize_dir_segment(&overlay.id);
        let overlay_dir = lang_dir.join(WINGMAN_MODULAR_DIR).join(&safe_id);
        fs::create_dir_all(&overlay_dir).map_err(|e| LocError::io(&overlay_dir, e))?;

        if !overlay.modular_files.is_empty() {
            for mfile in &overlay.modular_files {
                if mfile.entries.is_empty() {
                    continue;
                }
                let file_stem = Path::new(&mfile.relative_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("overlay.csv");
                let table = build_overlay_csv_table(&mfile.entries);
                let out_path = overlay_dir.join(file_stem);
                atomic_write_raw(&out_path, &table.to_bytes())?;

                let rel_under_lang = format!("{WINGMAN_MODULAR_DIR}/{safe_id}/{file_stem}");
                report
                    .written_relative_paths
                    .push(PathBuf::from("lang").join(&rel_under_lang));
                report
                    .mounted_blk_entries
                    .push(normalize_blk_lang_entry(&rel_under_lang));
                report.total_entries_written += table.rows.len();
                report.rewritten_csv_count += 1;
            }
        } else {
            for (target_csv, entries) in &overlay.patches {
                if entries.is_empty() {
                    continue;
                }
                let file_name = format!("{safe_id}_{target_csv}");
                let table = build_overlay_csv_table(entries);
                let out_path = overlay_dir.join(&file_name);
                atomic_write_raw(&out_path, &table.to_bytes())?;

                let rel_under_lang = format!("{WINGMAN_MODULAR_DIR}/{safe_id}/{file_name}");
                report
                    .written_relative_paths
                    .push(PathBuf::from("lang").join(&rel_under_lang));
                report
                    .mounted_blk_entries
                    .push(normalize_blk_lang_entry(&rel_under_lang));
                report.total_entries_written += table.rows.len();
                report.rewritten_csv_count += 1;
            }
        }
    }

    let updated_blk = mount_overlay_entries(
        &blk_content,
        previously_managed_blk,
        &report.mounted_blk_entries,
    )?;
    atomic_write_with_backup(&blk_path, updated_blk.as_bytes())?;
    report.blk_rewritten = true;

    Ok(report)
}

/// Zero-clone, incremental Paradigm A deployment directly from a [`LocWorkspace`].
///
/// - Streams each target CSV directly from `workspace.overrides` without deep-cloning into an
///   intermediate [`LocOverlay`] or [`CsvTable`].
/// - When `dirty_target_csvs` is `Some(dirty)`, only rewrites CSV files whose `target_csv` is in
///   `dirty` (or whose output file does not yet exist on disk).
/// - Removes obsolete `ws_<safe_id>_*.csv` files for targets no longer present in
///   `workspace.overrides`.
/// - Only rewrites `<lang_dir>/localization.blk` (and creates `.bak`) if the mounted entry list
///   actually differs from `previously_managed_blk` or `localization.blk` is missing any mounted
///   entry.
/// - Always populates [`ModularDeployReport::written_relative_paths`] with all active mounted
///   CSV paths under `lang/wt_wingman/...` so downstream deployment ledgers remain authoritative.
pub fn deploy_workspace_modular(
    lang_dir: &Path,
    workspace: &LocWorkspace,
    previously_managed_blk: &[String],
    dirty_target_csvs: Option<&BTreeSet<String>>,
) -> Result<ModularDeployReport, LocError> {
    let blk_path = lang_dir.join("localization.blk");
    let blk_content = fs::read_to_string(&blk_path).map_err(|e| LocError::io(&blk_path, e))?;

    let safe_id = sanitize_dir_segment(&format!("ws_{}", workspace.playset_id));
    let overlay_dir = lang_dir.join(WINGMAN_MODULAR_DIR).join(&safe_id);
    let mut overlay_dir_created = false;

    let mut report = ModularDeployReport::default();
    let mut active_file_names: BTreeSet<String> = BTreeSet::new();

    for (target_csv, entries) in &workspace.overrides {
        let row_count = entries.values().filter(|langs| !langs.is_empty()).count();
        if row_count == 0 {
            continue;
        }

        let file_name = format!("{safe_id}_{target_csv}");
        let out_path = overlay_dir.join(&file_name);
        let rel_under_lang = format!("{WINGMAN_MODULAR_DIR}/{safe_id}/{file_name}");

        let should_write = match dirty_target_csvs {
            None => true,
            Some(dirty) => dirty.contains(target_csv) || !out_path.is_file(),
        };

        if should_write {
            if !overlay_dir_created {
                fs::create_dir_all(&overlay_dir).map_err(|e| LocError::io(&overlay_dir, e))?;
                overlay_dir_created = true;
            }
            let bytes = serialize_workspace_target_csv(entries);
            atomic_write_raw(&out_path, &bytes)?;
            report.rewritten_csv_count += 1;
        }

        active_file_names.insert(file_name);
        report
            .written_relative_paths
            .push(PathBuf::from("lang").join(&rel_under_lang));
        report
            .mounted_blk_entries
            .push(normalize_blk_lang_entry(&rel_under_lang));
        report.total_entries_written += row_count;
    }

    // Remove obsolete `<safe_id>_*.csv` files for targets that are no longer in `workspace.overrides`.
    if overlay_dir.is_dir() {
        let prefix = format!("{safe_id}_");
        let read_dir = fs::read_dir(&overlay_dir).map_err(|e| LocError::io(&overlay_dir, e))?;
        for entry in read_dir.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with(&prefix)
                && name.to_ascii_lowercase().ends_with(".csv")
                && !active_file_names.contains(name)
            {
                fs::remove_file(&path).map_err(|e| LocError::io(&path, e))?;
            }
        }
        if active_file_names.is_empty() {
            let _ = fs::remove_dir(&overlay_dir);
        }
    }

    let prev_norm: Vec<String> = previously_managed_blk
        .iter()
        .map(|e| normalize_blk_lang_entry(e).to_ascii_lowercase())
        .collect();
    let desired_norm: Vec<String> = report
        .mounted_blk_entries
        .iter()
        .map(|e| normalize_blk_lang_entry(e).to_ascii_lowercase())
        .collect();

    let parsed_blk = LocalizationBlk::parse(&blk_content)?;
    let existing_in_blk: HashSet<String> = parsed_blk
        .loc_table
        .iter()
        .map(|e| normalize_blk_lang_entry(e).to_ascii_lowercase())
        .collect();
    let all_present_in_blk = desired_norm.iter().all(|e| existing_in_blk.contains(e));

    if prev_norm != desired_norm || !all_present_in_blk {
        let updated_blk = mount_overlay_entries(
            &blk_content,
            previously_managed_blk,
            &report.mounted_blk_entries,
        )?;
        if updated_blk != blk_content {
            atomic_write_with_backup(&blk_path, updated_blk.as_bytes())?;
            report.blk_rewritten = true;
        }
    }

    Ok(report)
}

/// Serializes a single `target_csv`'s workspace overrides directly into UTF-8 CRLF semicolon CSV
/// bytes without constructing intermediate [`LocOverlay`] or [`CsvTable`] clones.
pub(crate) fn serialize_workspace_target_csv(
    entries: &BTreeMap<String, BTreeMap<String, LocOverrideEntry>>,
) -> Vec<u8> {
    let mut lang_set: BTreeSet<&str> = BTreeSet::new();
    let mut estimated_bytes = 32usize;
    for (key, langs) in entries {
        if langs.is_empty() {
            continue;
        }
        estimated_bytes += key.len() + 4;
        for (lang, entry) in langs {
            lang_set.insert(lang.as_str());
            estimated_bytes += entry.value.len() + 2;
        }
    }
    let languages: Vec<&str> = lang_set.into_iter().collect();
    for &lang in &languages {
        estimated_bytes += lang.len() + 4;
    }

    let mut out = String::with_capacity(estimated_bytes);
    out.push_str("<ID|readonly|noverify>");
    for &lang in &languages {
        out.push(';');
        out.push('<');
        out.push_str(lang);
        out.push('>');
    }
    out.push_str("\r\n");

    for (key, langs) in entries {
        if langs.is_empty() {
            continue;
        }
        write_csv_cell(&mut out, key, false);
        for &lang in &languages {
            out.push(';');
            if let Some(entry) = langs.get(lang) {
                write_csv_cell(&mut out, &entry.value, false);
            }
        }
        out.push_str("\r\n");
    }

    out.into_bytes()
}

/// Removes WT-Wingman-managed entries from `<lang_dir>/localization.blk` cleanly (e.g. when
/// entering Vanilla / 纯净模式).
pub fn undeploy_modular_overlays(
    lang_dir: &Path,
    managed_blk_entries: &[String],
) -> Result<(), LocError> {
    let blk_path = lang_dir.join("localization.blk");
    if !blk_path.exists() {
        return Ok(());
    }
    let blk_content = fs::read_to_string(&blk_path).map_err(|e| LocError::io(&blk_path, e))?;
    let cleaned = unmount_overlay_entries(&blk_content, managed_blk_entries)?;
    atomic_write_with_backup(&blk_path, cleaned.as_bytes())?;
    Ok(())
}

/// Pure, deterministic compiler that applies ordered `overlays` onto an immutable `base`
/// [`CsvTable`] for `target_csv`.
///
/// - Later overlays in `overlays` win on conflict and emit [`OverlayConflict`] diagnostics.
/// - Keys missing from `base`:
///   - When `append_missing_keys == true`, appended as new rows and recorded in `added_keys`.
///   - When `append_missing_keys == false` (Rebase mode), recorded in `orphan_keys` without
///     polluting the table.
/// - Preserves all untouched languages, column order, encoding/BOM, and special characters
///   (`\t`, literal `\\t`, `\u{200B}`).
pub fn compile_overlays_onto_table(
    base: &CsvTable,
    target_csv: &str,
    overlays: &[LocOverlay],
    append_missing_keys: bool,
) -> (CsvTable, CompileReport) {
    let mut compiled = base.clone();
    let mut key_to_row = compiled.key_index();
    let mut report = CompileReport::default();

    // Track last winning overlay ID per (key, language_lower) for conflict reporting.
    let mut last_writer: BTreeMap<(String, String), String> = BTreeMap::new();

    for overlay in overlays {
        let Some(file_patches) = overlay.patches.get(target_csv) else {
            continue;
        };

        for (key, lang_map) in file_patches {
            if let Some(&row_idx) = key_to_row.get(key) {
                for (lang, value) in lang_map {
                    let col_idx = compiled.ensure_column(lang);
                    compiled.rows[row_idx].set(col_idx, value.clone());
                    report.applied_entries += 1;

                    let conflict_key = (key.clone(), lang.to_ascii_lowercase());
                    if let Some(prev_id) = last_writer.insert(conflict_key, overlay.id.clone())
                        && prev_id != overlay.id
                    {
                        report.conflicts.push(OverlayConflict {
                            target_csv: target_csv.to_string(),
                            key: key.clone(),
                            language: lang.clone(),
                            loser_overlay_id: prev_id,
                            winner_overlay_id: overlay.id.clone(),
                        });
                    }
                }
            } else if append_missing_keys {
                let mut new_row = CsvRow {
                    cells: vec![String::new(); compiled.headers.len().max(1)],
                };
                new_row.cells[0] = key.clone();
                for (lang, value) in lang_map {
                    let col_idx = compiled.ensure_column(lang);
                    new_row.set(col_idx, value.clone());
                    report.applied_entries += 1;
                    report.added_keys.push(KeyDiagnostic {
                        overlay_id: overlay.id.clone(),
                        target_csv: target_csv.to_string(),
                        key: key.clone(),
                        language: lang.clone(),
                    });
                    last_writer
                        .insert((key.clone(), lang.to_ascii_lowercase()), overlay.id.clone());
                }
                let new_idx = compiled.rows.len();
                compiled.rows.push(new_row);
                key_to_row.insert(key.clone(), new_idx);
            } else {
                for lang in lang_map.keys() {
                    report.orphan_keys.push(KeyDiagnostic {
                        overlay_id: overlay.id.clone(),
                        target_csv: target_csv.to_string(),
                        key: key.clone(),
                        language: lang.clone(),
                    });
                }
            }
        }
    }

    if report.applied_entries > 0 {
        report.modified_files.push(target_csv.to_string());
    }

    (compiled, report)
}

/// Compiles all affected official CSV files from immutable `base_lang_dir` snapshots and writes
/// the compiled outputs atomically into `output_lang_dir`.
///
/// Official files inside `base_lang_dir` are never modified.
pub fn compile_overlays_to_dir(
    base_lang_dir: &Path,
    output_lang_dir: &Path,
    overlays: &[LocOverlay],
    append_missing_keys: bool,
) -> Result<CompileReport, LocError> {
    fs::create_dir_all(output_lang_dir).map_err(|e| LocError::io(output_lang_dir, e))?;

    let affected_files: BTreeSet<String> = overlays
        .iter()
        .flat_map(|o| o.patches.keys().cloned())
        .collect();

    let mut total_report = CompileReport::default();

    for target_csv in affected_files {
        let base_path = base_lang_dir.join(&target_csv);
        if !base_path.is_file() {
            // If base file does not exist, record all keys as orphans (or write standalone when appending).
            if append_missing_keys {
                let mut merged: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
                for overlay in overlays {
                    if let Some(patches) = overlay.patches.get(&target_csv) {
                        for (k, langs) in patches {
                            let slot = merged.entry(k.clone()).or_default();
                            for (lang, val) in langs {
                                slot.insert(lang.clone(), val.clone());
                                total_report.applied_entries += 1;
                                total_report.added_keys.push(KeyDiagnostic {
                                    overlay_id: overlay.id.clone(),
                                    target_csv: target_csv.clone(),
                                    key: k.clone(),
                                    language: lang.clone(),
                                });
                            }
                        }
                    }
                }
                if !merged.is_empty() {
                    let table = build_overlay_csv_table(&merged);
                    atomic_write_raw(&output_lang_dir.join(&target_csv), &table.to_bytes())?;
                    total_report.modified_files.push(target_csv);
                }
            } else {
                for overlay in overlays {
                    if let Some(patches) = overlay.patches.get(&target_csv) {
                        for (k, langs) in patches {
                            for lang in langs.keys() {
                                total_report.orphan_keys.push(KeyDiagnostic {
                                    overlay_id: overlay.id.clone(),
                                    target_csv: target_csv.clone(),
                                    key: k.clone(),
                                    language: lang.clone(),
                                });
                            }
                        }
                    }
                }
            }
            continue;
        }

        let base_table = CsvTable::parse_file(&base_path)?;
        let (compiled, file_report) =
            compile_overlays_onto_table(&base_table, &target_csv, overlays, append_missing_keys);

        if file_report.applied_entries > 0 {
            let out_path = output_lang_dir.join(&target_csv);
            atomic_write_raw(&out_path, &compiled.to_bytes())?;
            total_report.modified_files.push(target_csv);
        }

        total_report.applied_entries += file_report.applied_entries;
        total_report.added_keys.extend(file_report.added_keys);
        total_report.orphan_keys.extend(file_report.orphan_keys);
        total_report.conflicts.extend(file_report.conflicts);
    }

    Ok(total_report)
}

/// Post-update Rebase engine: recompiles all enabled overlays against a freshly updated official
/// base `lang/` snapshot.
///
/// New keys added by Gaijin are preserved intact; keys in overlays that were removed upstream are
/// surfaced cleanly in `CompileReport::orphan_keys`.
pub fn rebase_overlays_against_base(
    new_base_lang_dir: &Path,
    output_lang_dir: &Path,
    overlays: &[LocOverlay],
) -> Result<CompileReport, LocError> {
    compile_overlays_to_dir(new_base_lang_dir, output_lang_dir, overlays, false)
}

/// Builds a minimal clean War Thunder overlay [`CsvTable`] (`<ID|readonly|noverify>;<Chinese>...`)
/// from a `key -> (language -> value)` map.
pub fn build_overlay_csv_table(entries: &BTreeMap<String, BTreeMap<String, String>>) -> CsvTable {
    let mut lang_set: BTreeSet<String> = BTreeSet::new();
    for langs in entries.values() {
        for lang in langs.keys() {
            lang_set.insert(lang.clone());
        }
    }
    let languages: Vec<String> = lang_set.into_iter().collect();

    let mut headers = Vec::with_capacity(1 + languages.len());
    headers.push("<ID|readonly|noverify>".to_string());
    for lang in &languages {
        headers.push(format!("<{lang}>"));
    }

    let mut table = CsvTable::new(headers);
    for (key, langs) in entries {
        let mut cells = Vec::with_capacity(1 + languages.len());
        cells.push(key.clone());
        for lang in &languages {
            cells.push(langs.get(lang).cloned().unwrap_or_default());
        }
        table.rows.push(CsvRow { cells });
    }

    table
}

fn sanitize_dir_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "overlay".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{LocSourceKind, LocSourceRecord, MANUAL_SOURCE_ID};
    use tempfile::TempDir;

    fn manual_source() -> LocSourceRecord {
        LocSourceRecord {
            id: MANUAL_SOURCE_ID.into(),
            label: "Manual".into(),
            kind: LocSourceKind::Manual,
            created_at: 100,
            paradigm: None,
        }
    }

    #[test]
    fn deploy_workspace_modular_incremental_dirty_write_and_skip_blk_rewrite() {
        let dir = TempDir::new().unwrap();
        let lang_dir = dir.path();
        let blk_path = lang_dir.join("localization.blk");
        let blk_bak_path = lang_dir.join("localization.blk.bak");
        let initial_blk =
            "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/units.csv\"\r\n}\r\n";
        fs::write(&blk_path, initial_blk).unwrap();

        let mut ws = LocWorkspace::new("ps-daily");
        ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "一\u{200B}发\\t入魂".into(),
            Some("摧毁目标"),
            manual_source(),
        );
        ws.set_override(
            "units.csv",
            "us_m1a2_shop",
            "Chinese",
            "艾布拉姆斯".into(),
            Some("M1A2"),
            manual_source(),
        );

        // 1. Initial full deploy writes both CSVs and updates localization.blk.
        let r1 = deploy_workspace_modular(lang_dir, &ws, &[], None).unwrap();
        assert_eq!(r1.rewritten_csv_count, 2);
        assert!(r1.blk_rewritten);
        assert_eq!(r1.written_relative_paths.len(), 2);
        assert_eq!(r1.mounted_blk_entries.len(), 2);
        assert_eq!(r1.total_entries_written, 2);

        // Output CSV matches `build_overlay_csv_table` byte-for-byte.
        let menu_csv_path = lang_dir.join("wt_wingman/ws_ps-daily/ws_ps-daily_menu.csv");
        let units_csv_path = lang_dir.join("wt_wingman/ws_ps-daily/ws_ps-daily_units.csv");
        let pure = ws.to_pure_overlay();
        let expected_menu = build_overlay_csv_table(&pure.patches["menu.csv"]).to_bytes();
        assert_eq!(fs::read(&menu_csv_path).unwrap(), expected_menu);

        // Remove .bak and plant a sentinel into units.csv to verify incremental deploy skips it.
        let _ = fs::remove_file(&blk_bak_path);
        fs::write(&units_csv_path, b"SENTINEL_UNTOUCHED").unwrap();

        // 2. Edit menu.csv only -> incremental deploy rewrites ONLY menu.csv and SKIPS localization.blk!
        ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "精准击毁".into(),
            Some("摧毁目标"),
            manual_source(),
        );
        let dirty = BTreeSet::from(["menu.csv".to_string()]);
        let r2 =
            deploy_workspace_modular(lang_dir, &ws, &r1.mounted_blk_entries, Some(&dirty)).unwrap();
        assert_eq!(r2.rewritten_csv_count, 1);
        assert!(!r2.blk_rewritten);
        assert!(
            !blk_bak_path.exists(),
            "localization.blk.bak must not be created when mounted list is unchanged"
        );
        assert_eq!(r2.written_relative_paths, r1.written_relative_paths);
        assert_eq!(r2.mounted_blk_entries, r1.mounted_blk_entries);
        // units.csv was NOT rewritten!
        assert_eq!(fs::read(&units_csv_path).unwrap(), b"SENTINEL_UNTOUCHED");
        // menu.csv WAS updated!
        let parsed_menu = CsvTable::parse_file(&menu_csv_path).unwrap();
        assert_eq!(parsed_menu.rows[0].get(1), Some("精准击毁"));

        // 3. If a non-dirty file is missing on disk, it is still written!
        fs::remove_file(&units_csv_path).unwrap();
        let r3 =
            deploy_workspace_modular(lang_dir, &ws, &r2.mounted_blk_entries, Some(&dirty)).unwrap();
        assert_eq!(r3.rewritten_csv_count, 2);
        assert!(!r3.blk_rewritten);
        assert!(units_csv_path.is_file());

        // 4. If War Thunder reset localization.blk, deploy detects missing entries and remounts them.
        fs::write(&blk_path, initial_blk).unwrap();
        let empty_dirty = BTreeSet::new();
        let r4 =
            deploy_workspace_modular(lang_dir, &ws, &r3.mounted_blk_entries, Some(&empty_dirty))
                .unwrap();
        assert_eq!(r4.rewritten_csv_count, 0);
        assert!(r4.blk_rewritten);
        let blk_after = LocalizationBlk::parse_file(&blk_path).unwrap();
        assert_eq!(blk_after.custom_overlay_entries().len(), 2);

        // 5. Reverting all overrides in units.csv removes obsolete CSV file & updates localization.blk.
        assert!(ws.revert_entry("units.csv", "us_m1a2_shop", "Chinese"));
        let r5 =
            deploy_workspace_modular(lang_dir, &ws, &r4.mounted_blk_entries, Some(&empty_dirty))
                .unwrap();
        assert!(!units_csv_path.exists());
        assert!(menu_csv_path.is_file());
        assert!(r5.blk_rewritten);
        assert_eq!(r5.written_relative_paths.len(), 1);
        assert_eq!(r5.mounted_blk_entries.len(), 1);
        let blk_pruned = LocalizationBlk::parse_file(&blk_path).unwrap();
        assert_eq!(blk_pruned.custom_overlay_entries().len(), 1);
    }
}
