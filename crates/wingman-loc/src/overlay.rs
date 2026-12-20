use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_config::{LocModRecord, LocParadigm, atomic_write_with_backup};

use crate::LocError;
use crate::csv::CsvTable;
use crate::detect::{DetectedLocPack, PackJsonMetadata, infer_target_csv_domain};

/// Current schema version for serialized [`LocOverlay`] JSON files.
pub const OVERLAY_SCHEMA_VERSION: u32 = 1;

/// A single modular CSV table bundled in a Paradigm A overlay (e.g. `NewZh/NewZh_units.csv`),
/// stored as key -> language -> value entries alongside its relative path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModularCsvFile {
    /// Relative path under `lang/` (e.g. `NewZh/NewZh_units.csv`).
    pub relative_path: String,
    /// Inferred official War Thunder target CSV domain (e.g. `units.csv`).
    pub target_csv: String,
    /// Exact key -> (language_col -> value) entries extracted from this modular file.
    pub entries: BTreeMap<String, BTreeMap<String, String>>,
}

/// Declarative, immutable War Thunder localization overlay.
///
/// Maps `target_csv` (e.g. `"units.csv"`, `"menu.csv"`) -> `key` -> `language` (e.g. `"Chinese"`) -> `value`.
/// Preserves `\t`, literal `\t` (`\\t`), and `\u{200B}` characters verbatim in every cell value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocOverlay {
    #[serde(default = "default_overlay_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub paradigm: LocParadigm,
    /// Declarative patches: `target_csv -> (key -> (language -> value))`.
    #[serde(default)]
    pub patches: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
    /// Original modular CSV tables (for Paradigm A native `localization.blk` mounting).
    #[serde(default)]
    pub modular_files: Vec<ModularCsvFile>,
    /// Real metadata from `pack.json` if present (Paradigm D).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_json: Option<PackJsonMetadata>,
}

/// Summary of diffing a modified CSV against an official base CSV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvDiffResult {
    /// Modified or newly added entries: `key -> (language -> value)`.
    pub changed_entries: BTreeMap<String, BTreeMap<String, String>>,
    /// Number of existing base keys whose value changed in at least one language.
    pub modified_key_count: usize,
    /// Number of new keys present in `modified` that did not exist in `base`.
    pub added_key_count: usize,
    /// Number of identical keys skipped.
    pub unchanged_key_count: usize,
}

impl LocOverlay {
    /// Creates a new empty declarative overlay (e.g. for custom kill-message presets).
    pub fn new(id: impl Into<String>, name: impl Into<String>, paradigm: LocParadigm) -> Self {
        Self {
            schema_version: OVERLAY_SCHEMA_VERSION,
            id: id.into(),
            name: name.into(),
            paradigm,
            patches: BTreeMap::new(),
            modular_files: Vec::new(),
            pack_json: None,
        }
    }

    /// Inserts or updates a single `(target_csv, key, language, value)` entry verbatim.
    pub fn set_entry(
        &mut self,
        target_csv: impl Into<String>,
        key: impl Into<String>,
        language: impl Into<String>,
        value: impl Into<String>,
    ) {
        self.patches
            .entry(target_csv.into())
            .or_default()
            .entry(key.into())
            .or_default()
            .insert(language.into(), value.into());
    }

    /// Total number of unique `(target_csv, key)` entries patched by this overlay.
    pub fn entry_count(&self) -> usize {
        self.patches.values().map(BTreeMap::len).sum()
    }

    /// Sorted list of official target CSV filenames affected by this overlay.
    pub fn target_csv_files(&self) -> Vec<String> {
        self.patches.keys().cloned().collect()
    }

    /// List of modular relative CSV paths (for Paradigm A packs).
    pub fn modular_blk_files(&self) -> Vec<String> {
        self.modular_files
            .iter()
            .map(|f| f.relative_path.clone())
            .collect()
    }

    /// Builds a [`LocModRecord`] for registration in [`wingman_config::ModLibrary`],
    /// storing only real extracted fields.
    pub fn to_mod_record(
        &self,
        stored_path: PathBuf,
        byte_size: u64,
        imported_at: u64,
    ) -> LocModRecord {
        LocModRecord {
            id: self.id.clone(),
            display_name: self.name.clone(),
            stored_path,
            byte_size,
            imported_at,
            paradigm: self.paradigm,
            target_csv_files: self.target_csv_files(),
            entry_count: self.entry_count(),
            modular_blk_files: self.modular_blk_files(),
            pack_json_name: self.pack_json.as_ref().and_then(|p| p.name.clone()),
            pack_json_kind: self.pack_json.as_ref().and_then(|p| p.kind.clone()),
        }
    }

    /// Atomically saves this overlay to disk as JSON (with `.bak` backup).
    pub fn save_json(&self, path: &Path) -> Result<(), LocError> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| LocError::Json {
            path: path.to_path_buf(),
            source: e,
        })?;
        atomic_write_with_backup(path, &bytes)?;
        Ok(())
    }

    /// Loads a [`LocOverlay`] from a JSON file on disk.
    pub fn load_json(path: &Path) -> Result<Self, LocError> {
        let bytes = fs::read(path).map_err(|e| LocError::io(path, e))?;
        serde_json::from_slice(&bytes).map_err(|e| LocError::Json {
            path: path.to_path_buf(),
            source: e,
        })
    }
}

/// Extracts a clean declarative [`LocOverlay`] from a Paradigm A (`ModularBlkOverlay`) package
/// (`#7701`, `#8730`), reading every modular CSV referenced by `localization.blk` directly.
pub fn extract_modular_overlay(
    id: impl Into<String>,
    name: impl Into<String>,
    detected: &DetectedLocPack,
    include_unreferenced: bool,
) -> Result<LocOverlay, LocError> {
    let mut overlay = LocOverlay::new(id, name, LocParadigm::ModularBlkOverlay);

    let mut files = detected.modular_csv_files.clone();
    if include_unreferenced {
        files.extend(detected.unreferenced_modular_csvs.clone());
    }

    for (rel_path, disk_path) in files {
        let table = CsvTable::parse_file(&disk_path)?;
        let file_name = disk_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&rel_path);
        let target_csv = infer_target_csv_domain(file_name, &table);
        let entries = extract_table_entries(&table, None);

        // Merge into declarative patches map (key -> lang -> val)
        let target_map = overlay.patches.entry(target_csv.clone()).or_default();
        for (key, langs) in &entries {
            let entry_langs = target_map.entry(key.clone()).or_default();
            for (lang, val) in langs {
                entry_langs.insert(lang.clone(), val.clone());
            }
        }

        overlay.modular_files.push(ModularCsvFile {
            relative_path: rel_path,
            target_csv,
            entries,
        });
    }

    Ok(overlay)
}

/// Diffs a community-modified full CSV (`modified`, Paradigm B e.g. `#9444` `menu.csv`)
/// against the official War Thunder base CSV (`base`), extracting ONLY modified or newly added
/// key-value pairs into a minimal declarative patch map.
///
/// If `languages` is `Some`, only those language columns (e.g. `["Chinese"]`) are compared;
/// if `None`, all language columns present in `modified` are compared.
pub fn diff_csv_tables(
    base: &CsvTable,
    modified: &CsvTable,
    languages: Option<&[String]>,
) -> CsvDiffResult {
    let base_index = base.key_index();
    let mod_lang_cols = filter_language_columns(modified, languages);
    let mod_lang_indices: Vec<usize> = mod_lang_cols.iter().map(|(i, _)| *i).collect();

    // Map each language column name to its column index in `base` (if present).
    let base_col_map: Vec<(usize, String, Option<usize>)> = mod_lang_cols
        .into_iter()
        .map(|(mod_idx, lang_name)| {
            let base_idx = base.find_column(&lang_name);
            (mod_idx, lang_name, base_idx)
        })
        .collect();

    let mut changed_entries: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut modified_key_count = 0usize;
    let mut added_key_count = 0usize;
    let mut unchanged_key_count = 0usize;

    for row in &modified.rows {
        if row.is_blank_or_divider(&mod_lang_indices) {
            continue;
        }
        let key = row.key();
        if let Some(&base_row_idx) = base_index.get(key) {
            let base_row = &base.rows[base_row_idx];
            let mut key_diffs = BTreeMap::new();
            for &(mod_idx, ref lang_name, base_idx) in &base_col_map {
                let mod_val = row.get(mod_idx).unwrap_or("");
                let base_val = base_idx.and_then(|bi| base_row.get(bi)).unwrap_or("");
                if mod_val != base_val {
                    key_diffs.insert(lang_name.clone(), mod_val.to_string());
                }
            }
            if key_diffs.is_empty() {
                unchanged_key_count += 1;
            } else {
                modified_key_count += 1;
                changed_entries.insert(key.to_string(), key_diffs);
            }
        } else {
            // Key does not exist in official base -> added key.
            let mut added_langs = BTreeMap::new();
            for &(mod_idx, ref lang_name, _) in &base_col_map {
                if let Some(mod_val) = row.get(mod_idx)
                    && !mod_val.is_empty()
                {
                    added_langs.insert(lang_name.clone(), mod_val.to_string());
                }
            }
            if !added_langs.is_empty() {
                added_key_count += 1;
                changed_entries.insert(key.to_string(), added_langs);
            }
        }
    }

    CsvDiffResult {
        changed_entries,
        modified_key_count,
        added_key_count,
        unchanged_key_count,
    }
}

/// Imports a single CSV table (Paradigm B full replacement or Paradigm C chosen variant)
/// as a declarative [`LocOverlay`].
///
/// When `base_table` is `Some`, extracts ONLY the diff against the official base CSV;
/// when `base_table` is `None`, imports all non-divider entries (filtered by `languages` if given).
pub fn import_csv_as_overlay(
    id: impl Into<String>,
    name: impl Into<String>,
    paradigm: LocParadigm,
    target_csv: impl Into<String>,
    table: &CsvTable,
    base_table: Option<&CsvTable>,
    languages: Option<&[String]>,
) -> LocOverlay {
    let target_csv = target_csv.into();
    let mut overlay = LocOverlay::new(id, name, paradigm);
    let entries = match base_table {
        Some(base) => diff_csv_tables(base, table, languages).changed_entries,
        None => extract_table_entries(table, languages),
    };
    if !entries.is_empty() {
        overlay.patches.insert(target_csv, entries);
    }
    overlay
}

/// Extracts a [`LocOverlay`] from a Paradigm D (`PackJsonBundle`, e.g. `#9603`) package.
///
/// Uses real `pack.json` `name` if available, and diffs each CSV against `base_lang_dir/<csv>`
/// when an official base directory is supplied (or imports the requested `languages` when absent).
pub fn extract_pack_json_overlay(
    id: impl Into<String>,
    fallback_name: impl Into<String>,
    detected: &DetectedLocPack,
    base_lang_dir: Option<&Path>,
    languages: Option<&[String]>,
) -> Result<LocOverlay, LocError> {
    let display_name = detected
        .pack_json
        .as_ref()
        .and_then(|p| p.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fallback_name.into());

    let mut overlay = LocOverlay::new(id, display_name, LocParadigm::PackJsonBundle);
    overlay.pack_json = detected.pack_json.clone();

    for cand in &detected.csv_candidates {
        let table = CsvTable::parse_file(&cand.path)?;
        let base_table = base_lang_dir
            .map(|dir| dir.join(&cand.inferred_target))
            .filter(|p| p.is_file())
            .map(|p| CsvTable::parse_file(&p))
            .transpose()?;

        let entries = match base_table.as_ref() {
            Some(base) => diff_csv_tables(base, &table, languages).changed_entries,
            None => extract_table_entries(&table, languages),
        };

        if !entries.is_empty() {
            overlay
                .patches
                .insert(cand.inferred_target.clone(), entries);
        }
    }

    Ok(overlay)
}

/// Extracts all non-divider `(key -> (lang -> value))` entries from a CSV table,
/// preserving `\t`, literal `\\t`, and `\u{200B}` verbatim.
pub fn extract_table_entries(
    table: &CsvTable,
    languages: Option<&[String]>,
) -> BTreeMap<String, BTreeMap<String, String>> {
    let lang_cols = filter_language_columns(table, languages);
    let lang_indices: Vec<usize> = lang_cols.iter().map(|(i, _)| *i).collect();
    let mut entries = BTreeMap::new();

    for row in &table.rows {
        if row.is_blank_or_divider(&lang_indices) {
            continue;
        }
        let mut lang_map = BTreeMap::new();
        for &(col_idx, ref lang_name) in &lang_cols {
            if let Some(val) = row.get(col_idx)
                && !val.is_empty()
            {
                lang_map.insert(lang_name.clone(), val.to_string());
            }
        }
        if !lang_map.is_empty() {
            entries.insert(row.key().to_string(), lang_map);
        }
    }

    entries
}

fn filter_language_columns(table: &CsvTable, languages: Option<&[String]>) -> Vec<(usize, String)> {
    let all = table.language_columns();
    match languages {
        None => all,
        Some(wanted) => all
            .into_iter()
            .filter(|(_, name)| wanted.iter().any(|w| w.eq_ignore_ascii_case(name)))
            .collect(),
    }
}

const fn default_overlay_schema_version() -> u32 {
    OVERLAY_SCHEMA_VERSION
}
