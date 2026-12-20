use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use wingman_config::{atomic_write_raw, atomic_write_with_backup};

use crate::LocError;
use crate::blk::{mount_overlay_entries, normalize_blk_lang_entry, unmount_overlay_entries};
use crate::csv::{CsvRow, CsvTable};
use crate::overlay::LocOverlay;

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
    /// Files written on disk under `<WT_ROOT>/lang/wt_wingman/...` (relative to `<WT_ROOT>`).
    pub written_relative_paths: Vec<PathBuf>,
    /// `%lang/...` entries mounted into `<WT_ROOT>/lang/localization.blk`.
    pub mounted_blk_entries: Vec<String>,
    /// Total number of key rows emitted across all mounted overlay CSVs.
    pub total_entries_written: usize,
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
            }
        }
    }

    let updated_blk = mount_overlay_entries(
        &blk_content,
        previously_managed_blk,
        &report.mounted_blk_entries,
    )?;
    atomic_write_with_backup(&blk_path, updated_blk.as_bytes())?;

    Ok(report)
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
