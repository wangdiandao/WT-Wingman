use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use wingman_config::{LocParadigm, atomic_write_with_backup};

use crate::LocError;
use crate::blk::{LocalizationBlk, is_official_lang_csv_name};
use crate::csv::CsvTable;
use crate::detect::{DetectedLocPack, infer_target_csv_domain};
use crate::overlay::{LocOverlay, extract_modular_overlay, extract_table_entries};

/// Current schema version for serialized [`LocWorkspace`] JSON files.
pub const WORKSPACE_SCHEMA_VERSION: u32 = 1;

/// Canonical source ID used for direct user edits in the CSV editor.
pub const MANUAL_SOURCE_ID: &str = "manual";

/// Origin category for a batch of localization overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocSourceKind {
    /// Direct manual edit made in the WT-Wingman CSV editor.
    Manual,
    /// Overrides merged from an imported localization pack via Diff review.
    ImportedPack,
}

/// Metadata for a source batch tracked strictly inside WT-Wingman's managed library.
///
/// Never written into War Thunder's `<WT_ROOT>/lang/` directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocSourceRecord {
    pub id: String,
    pub label: String,
    pub kind: LocSourceKind,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paradigm: Option<LocParadigm>,
}

/// Single localization cell override with lightweight origin tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocOverrideEntry {
    /// Exact replacement text (preserving `\t`, literal `\\t`, and `\u{200B}` verbatim).
    pub value: String,
    /// Origin batch ID (`"manual"` or an import batch ID in [`LocWorkspace::sources`]).
    #[serde(default = "default_manual_source_id")]
    pub source_id: String,
}

/// Summary of an active source batch inside a [`LocWorkspace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocSourceSummary {
    pub id: String,
    pub label: String,
    pub kind: LocSourceKind,
    pub created_at: u64,
    pub entry_count: usize,
    pub file_count: usize,
}

/// Per-playset incremental localization workspace stored outside `<WT_ROOT>` under
/// `<data_root>/loc_workspaces/<playset_id>.json`.
///
/// Maps `target_csv -> key -> language -> LocOverrideEntry`, plus language-independent
/// bookmarked favorite entries (`target_csv -> BTreeSet<key>`).
/// When deployed to War Thunder, [`Self::to_pure_overlay`] strips all source and favorite metadata
/// and emits strictly clean standard War Thunder semicolon CSVs mounted via `localization.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocWorkspace {
    #[serde(default = "default_workspace_schema_version")]
    pub schema_version: u32,
    pub playset_id: String,
    #[serde(default)]
    pub sources: BTreeMap<String, LocSourceRecord>,
    /// `target_csv -> (key -> (language -> LocOverrideEntry))`
    #[serde(default)]
    pub overrides: BTreeMap<String, BTreeMap<String, BTreeMap<String, LocOverrideEntry>>>,
    /// Bookmarked favorite entries (`target_csv -> BTreeSet<key>`), never deployed to `<WT_ROOT>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub favorites: BTreeMap<String, BTreeSet<String>>,
}

impl LocWorkspace {
    /// Creates an empty localization workspace for `playset_id`.
    pub fn new(playset_id: impl Into<String>) -> Self {
        Self {
            schema_version: WORKSPACE_SCHEMA_VERSION,
            playset_id: playset_id.into(),
            sources: BTreeMap::new(),
            overrides: BTreeMap::new(),
            favorites: BTreeMap::new(),
        }
    }

    /// Loads a workspace JSON from `path`, or returns an empty workspace if the file does not exist.
    pub fn load_or_default(path: &Path, playset_id: &str) -> Result<Self, LocError> {
        if !path.is_file() {
            return Ok(Self::new(playset_id));
        }
        let bytes = fs::read(path).map_err(|e| LocError::io(path, e))?;
        let mut ws: Self = serde_json::from_slice(&bytes).map_err(|e| LocError::Json {
            path: path.to_path_buf(),
            source: e,
        })?;
        if ws.playset_id.is_empty() {
            ws.playset_id = playset_id.to_owned();
        }
        Ok(ws)
    }

    /// Atomically saves this workspace JSON to `path` with `.bak` backup using compact JSON.
    pub fn save_json(&self, path: &Path) -> Result<(), LocError> {
        let bytes = serde_json::to_vec(self).map_err(|e| LocError::Json {
            path: path.to_path_buf(),
            source: e,
        })?;
        atomic_write_with_backup(path, &bytes)?;
        Ok(())
    }

    /// Computes a deterministic, fast deployment fingerprint over `self.overrides` ONLY
    /// (`target_csv`, `key`, `language`, `entry.value`), explicitly excluding `favorites` and
    /// `sources` metadata.
    ///
    /// Toggling favorite bookmarks or changing source labels will never alter this fingerprint,
    /// avoiding unnecessary War Thunder CSV recompilation.
    pub fn overrides_fingerprint(&self) -> String {
        const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

        #[inline]
        fn fnv_update(mut hash: u64, bytes: &[u8]) -> u64 {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(FNV_PRIME);
            }
            hash
        }

        #[inline]
        fn fnv_update_str(hash: u64, s: &str) -> u64 {
            let hash = fnv_update(hash, &(s.len() as u64).to_le_bytes());
            fnv_update(hash, s.as_bytes())
        }

        let mut hash = FNV_OFFSET_BASIS;
        let mut file_count = 0usize;
        let mut key_count = 0usize;
        let mut cell_count = 0usize;

        for (target_csv, keys) in &self.overrides {
            if keys.is_empty() {
                continue;
            }
            let mut file_has_cells = false;
            for (key, langs) in keys {
                if langs.is_empty() {
                    continue;
                }
                if !file_has_cells {
                    file_has_cells = true;
                    file_count += 1;
                    hash = fnv_update(hash, b"F");
                    hash = fnv_update_str(hash, target_csv);
                }
                key_count += 1;
                hash = fnv_update(hash, b"K");
                hash = fnv_update_str(hash, key);
                for (lang, entry) in langs {
                    cell_count += 1;
                    hash = fnv_update(hash, b"L");
                    hash = fnv_update_str(hash, lang);
                    hash = fnv_update_str(hash, &entry.value);
                }
            }
        }

        format!("v1:{hash:016x}:{file_count}:{key_count}:{cell_count}")
    }

    /// Returns `true` when the workspace contains zero overrides.
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }

    /// Total number of overridden `(target_csv, key, language)` cells.
    pub fn cell_count(&self) -> usize {
        self.overrides
            .values()
            .flat_map(|keys| keys.values())
            .map(BTreeMap::len)
            .sum()
    }

    /// Total number of unique overridden `(target_csv, key)` entries.
    pub fn entry_count(&self) -> usize {
        self.overrides.values().map(BTreeMap::len).sum()
    }

    /// Number of distinct CSV files that have at least one override.
    pub fn modified_file_count(&self) -> usize {
        self.overrides.len()
    }

    /// Per-file count of overridden unique keys (`target_csv -> count`).
    pub fn file_override_counts(&self) -> BTreeMap<String, usize> {
        self.overrides
            .iter()
            .map(|(file, keys)| (file.clone(), keys.len()))
            .collect()
    }

    /// Looks up a single cell override by `(target_csv, key, language)`.
    pub fn get_override(
        &self,
        target_csv: &str,
        key: &str,
        language: &str,
    ) -> Option<&LocOverrideEntry> {
        let keys = self.overrides.get(target_csv)?;
        let langs = keys.get(key)?;
        langs.get(language).or_else(|| {
            langs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(language))
                .map(|(_, v)| v)
        })
    }

    /// Resolves a human-readable source label for `source_id`.
    pub fn source_label(&self, source_id: &str) -> String {
        if let Some(rec) = self.sources.get(source_id) {
            return rec.label.clone();
        }
        if source_id == MANUAL_SOURCE_ID {
            "Manual".to_string()
        } else {
            source_id.to_string()
        }
    }

    /// Sets or updates a single `(target_csv, key, language)` cell override.
    ///
    /// If `base_value` is `Some(base)` and `value == base`, the override is automatically removed
    /// (reverting cleanly to the official base value) so no redundant no-op overrides accumulate.
    #[allow(clippy::too_many_arguments)]
    pub fn set_override(
        &mut self,
        target_csv: &str,
        key: &str,
        language: &str,
        value: String,
        base_value: Option<&str>,
        source: LocSourceRecord,
    ) -> bool {
        self.set_override_inner(target_csv, key, language, value, base_value, &source, true)
    }

    /// Batch variant of [`Self::set_override`] that defers pruning unused source records.
    ///
    /// Callers performing bulk edits should call [`Self::prune_unused_sources`] once after the
    /// batch completes to keep operations $O(N)$ instead of $O(N^2)$.
    #[allow(clippy::too_many_arguments)]
    pub fn set_override_deferred_prune(
        &mut self,
        target_csv: &str,
        key: &str,
        language: &str,
        value: String,
        base_value: Option<&str>,
        source: &LocSourceRecord,
    ) -> bool {
        self.set_override_inner(target_csv, key, language, value, base_value, source, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn set_override_inner(
        &mut self,
        target_csv: &str,
        key: &str,
        language: &str,
        value: String,
        base_value: Option<&str>,
        source: &LocSourceRecord,
        prune: bool,
    ) -> bool {
        if base_value == Some(value.as_str()) {
            return self.revert_entry_inner(target_csv, key, language, prune);
        }

        if !self.sources.contains_key(&source.id) {
            self.sources.insert(source.id.clone(), source.clone());
        }
        let source_id = source.id.clone();

        let lang_map = self
            .overrides
            .entry(target_csv.to_string())
            .or_default()
            .entry(key.to_string())
            .or_default();

        // Remove any case-variant duplicate language column key before inserting canonical name.
        if !lang_map.contains_key(language) {
            let existing_key = lang_map
                .keys()
                .find(|k| k.eq_ignore_ascii_case(language))
                .cloned();
            if let Some(prev_key) = existing_key {
                lang_map.remove(&prev_key);
            }
        }

        let entry = LocOverrideEntry { value, source_id };
        let prev = lang_map.insert(language.to_string(), entry.clone());
        let changed = prev.as_ref().is_none_or(|p| *p != entry);
        if prune {
            self.prune_unused_sources();
        }
        changed
    }

    /// Removes a single `(target_csv, key, language)` override (single-entry revert to default).
    ///
    /// Returns `true` if an override was present and removed.
    pub fn revert_entry(&mut self, target_csv: &str, key: &str, language: &str) -> bool {
        self.revert_entry_inner(target_csv, key, language, true)
    }

    fn revert_entry_inner(
        &mut self,
        target_csv: &str,
        key: &str,
        language: &str,
        prune: bool,
    ) -> bool {
        let mut removed = false;
        let mut remove_file = false;
        if let Some(keys) = self.overrides.get_mut(target_csv) {
            let mut remove_key = false;
            if let Some(langs) = keys.get_mut(key) {
                let target_lang = if langs.contains_key(language) {
                    Some(language.to_string())
                } else {
                    langs
                        .keys()
                        .find(|k| k.eq_ignore_ascii_case(language))
                        .cloned()
                };
                if let Some(lang_key) = target_lang {
                    langs.remove(&lang_key);
                    removed = true;
                }
                remove_key = langs.is_empty();
            }
            if remove_key {
                keys.remove(key);
            }
            remove_file = keys.is_empty();
        }
        if remove_file {
            self.overrides.remove(target_csv);
        }
        if removed && prune {
            self.prune_unused_sources();
        }
        removed
    }

    /// Removes all overrides belonging to `source_id` (one-click batch revert).
    ///
    /// Returns the number of removed cell overrides.
    pub fn revert_source(&mut self, source_id: &str) -> usize {
        let mut removed = 0usize;
        self.overrides.retain(|_, keys| {
            keys.retain(|_, langs| {
                let before = langs.len();
                langs.retain(|_, entry| entry.source_id != source_id);
                removed += before - langs.len();
                !langs.is_empty()
            });
            !keys.is_empty()
        });
        self.sources.remove(source_id);
        self.prune_unused_sources();
        removed
    }

    /// Returns `true` when `(target_csv, key)` is bookmarked as a favorite.
    pub fn is_favorite(&self, target_csv: &str, key: &str) -> bool {
        self.favorites
            .get(target_csv)
            .is_some_and(|keys| keys.contains(key))
    }

    /// Toggles the favorite bookmark for `(target_csv, key)` and returns the new state.
    pub fn toggle_favorite(&mut self, target_csv: &str, key: &str) -> bool {
        let entry = self.favorites.entry(target_csv.to_string()).or_default();
        let next = if entry.contains(key) {
            entry.remove(key);
            false
        } else {
            entry.insert(key.to_string());
            true
        };
        if entry.is_empty() {
            self.favorites.remove(target_csv);
        }
        next
    }

    /// Total number of bookmarked favorite entries across all CSV files.
    pub fn favorite_count(&self) -> usize {
        self.favorites.values().map(BTreeSet::len).sum()
    }

    /// Removes every override in this workspace (global reset to default), preserving favorites.
    ///
    /// Returns the number of removed cell overrides.
    pub fn revert_all(&mut self) -> usize {
        let count = self.cell_count();
        self.overrides.clear();
        self.sources.clear();
        count
    }

    /// Drops source records that are no longer referenced by any active override.
    pub fn prune_unused_sources(&mut self) {
        if self.sources.is_empty() {
            return;
        }
        let target_count = self.sources.len();
        let mut used: HashSet<&str> = HashSet::with_capacity(target_count);
        for keys in self.overrides.values() {
            for langs in keys.values() {
                for entry in langs.values() {
                    let sid = entry.source_id.as_str();
                    if !used.contains(sid) && self.sources.contains_key(sid) {
                        used.insert(sid);
                        if used.len() == target_count {
                            return;
                        }
                    }
                }
            }
        }
        self.sources.retain(|id, _| used.contains(id.as_str()));
    }

    /// Returns ordered summaries of all active origin batches (Manual first, then imports newest first).
    pub fn source_summaries(&self) -> Vec<LocSourceSummary> {
        let mut counts: BTreeMap<&str, (usize, BTreeSet<&str>)> = BTreeMap::new();
        for (file, keys) in &self.overrides {
            for langs in keys.values() {
                for entry in langs.values() {
                    let slot = counts.entry(entry.source_id.as_str()).or_default();
                    slot.0 += 1;
                    slot.1.insert(file.as_str());
                }
            }
        }

        let mut list: Vec<LocSourceSummary> = counts
            .into_iter()
            .map(|(id, (entry_count, files))| {
                let rec = self.sources.get(id);
                LocSourceSummary {
                    id: id.to_string(),
                    label: rec
                        .map(|r| r.label.clone())
                        .unwrap_or_else(|| self.source_label(id)),
                    kind: rec.map(|r| r.kind).unwrap_or(if id == MANUAL_SOURCE_ID {
                        LocSourceKind::Manual
                    } else {
                        LocSourceKind::ImportedPack
                    }),
                    created_at: rec.map(|r| r.created_at).unwrap_or(0),
                    entry_count,
                    file_count: files.len(),
                }
            })
            .collect();

        list.sort_by(|a, b| {
            let a_manual = a.kind == LocSourceKind::Manual;
            let b_manual = b.kind == LocSourceKind::Manual;
            b_manual
                .cmp(&a_manual)
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| a.label.cmp(&b.label))
        });
        list
    }

    /// Merges a legacy [`LocOverlay`] into this workspace under `source`, preserving all verbatim
    /// cell characters. Used for seamless one-time migration of legacy `Playset.enabled_locs`.
    pub fn merge_legacy_overlay(&mut self, overlay: &LocOverlay, source: LocSourceRecord) -> usize {
        let mut applied = 0usize;
        for (target_csv, keys) in &overlay.patches {
            for (key, langs) in keys {
                for (lang, value) in langs {
                    if self.set_override_inner(
                        target_csv,
                        key,
                        lang,
                        value.clone(),
                        None,
                        &source,
                        false,
                    ) {
                        applied += 1;
                    }
                }
            }
        }
        self.prune_unused_sources();
        applied
    }

    /// Batch-copies overrides from `from_lang` to `to_lang` across every `(target_csv, key)` in
    /// this workspace (for example `Chinese` -> `HChinese`).
    ///
    /// - When `only_empty == true`, skips keys that already have a non-empty `to_lang` override.
    /// - When `only_empty == false`, overwrites any existing `to_lang` override.
    /// - Preserves `\t`, literal `\\t`, and `\u{200B}` verbatim and records `source_id` on copied
    ///   entries.
    /// - Returns the number of cells copied/updated.
    pub fn copy_language_column(
        &mut self,
        from_lang: &str,
        to_lang: &str,
        only_empty: bool,
        source_id: &str,
    ) -> usize {
        if from_lang.trim().is_empty()
            || to_lang.trim().is_empty()
            || from_lang.eq_ignore_ascii_case(to_lang)
        {
            return 0;
        }

        let mut copied = 0usize;

        for keys in self.overrides.values_mut() {
            for langs in keys.values_mut() {
                let Some(src_value) = find_lang_in_map(langs, from_lang).map(|e| e.value.clone())
                else {
                    continue;
                };

                let existing_key = if langs.contains_key(to_lang) {
                    Some(to_lang.to_string())
                } else {
                    langs
                        .keys()
                        .find(|k| k.eq_ignore_ascii_case(to_lang))
                        .cloned()
                };

                if only_empty
                    && let Some(ref k) = existing_key
                    && langs.get(k).is_some_and(|e| !e.value.is_empty())
                {
                    continue;
                }

                let new_entry = LocOverrideEntry {
                    value: src_value,
                    source_id: source_id.to_string(),
                };

                if let Some(ref k) = existing_key
                    && k == to_lang
                    && langs.get(k) == Some(&new_entry)
                {
                    continue;
                }

                if let Some(prev_key) = existing_key
                    && prev_key != to_lang
                {
                    langs.remove(&prev_key);
                }

                langs.insert(to_lang.to_string(), new_entry);
                copied += 1;
            }
        }

        if copied > 0 {
            if !self.sources.contains_key(source_id) {
                let kind = if source_id == MANUAL_SOURCE_ID {
                    LocSourceKind::Manual
                } else {
                    LocSourceKind::ImportedPack
                };
                let label = if source_id == MANUAL_SOURCE_ID {
                    "Manual".to_string()
                } else {
                    source_id.to_string()
                };
                self.sources.insert(
                    source_id.to_string(),
                    LocSourceRecord {
                        id: source_id.to_string(),
                        label,
                        kind,
                        created_at: 0,
                        paradigm: None,
                    },
                );
            }
            self.prune_unused_sources();
        }

        copied
    }

    /// Converts this workspace into a pure, metadata-free [`LocOverlay`] ready for Paradigm A
    /// `localization.blk` deployment.
    ///
    /// Guarantees ZERO source metadata or private columns are ever written into War Thunder's
    /// `<WT_ROOT>/lang/` directory.
    pub fn to_pure_overlay(&self) -> LocOverlay {
        let mut overlay = LocOverlay::new(
            format!("ws_{}", self.playset_id),
            format!("Workspace {}", self.playset_id),
            LocParadigm::CustomOverlay,
        );
        for (target_csv, keys) in &self.overrides {
            let target_map = overlay.patches.entry(target_csv.clone()).or_default();
            for (key, langs) in keys {
                let lang_map = target_map.entry(key.clone()).or_default();
                for (lang, entry) in langs {
                    lang_map.insert(lang.clone(), entry.value.clone());
                }
            }
        }
        overlay
    }
}

/// Curated combat / kill-feed key matching patterns in War Thunder's `menu.csv` / `hud.csv` / `ui.csv`.
pub fn is_kill_message_key(target_csv: &str, key: &str) -> bool {
    let file_lower = target_csv.to_ascii_lowercase();
    if !matches!(
        file_lower.as_str(),
        "menu.csv" | "hud.csv" | "ui.csv" | "menu_debriefing.csv" | "unlocks_streaks.csv"
    ) {
        return false;
    }
    let k = key.to_ascii_lowercase();
    k.starts_with("exp_reasons/")
        || k.starts_with("kill/")
        || k.starts_with("hud/kill")
        || k.starts_with("hud/target_")
        || k.starts_with("hud/aircraft_")
        || k.starts_with("hud/critical")
        || k.starts_with("hud/severe")
        || k.starts_with("hud/hit")
        || k.starts_with("hud/assist")
        || k.starts_with("hud/ricochet")
        || k.starts_with("hud/scout")
        || k.starts_with("hud/base_")
        || k.starts_with("hud/zone_")
        || k.starts_with("multiplayer/kill")
        || k.starts_with("multiplayer/assist")
        || k.starts_with("multiplayer/hit")
        || k.starts_with("hit_")
        || k.contains("target_destroyed")
        || k.contains("critical_hit")
        || k.contains("severe_damage")
}

/// Parsed read-only official War Thunder CSV file from `<WT_ROOT>/lang/`.
#[derive(Debug, Clone)]
pub struct LocBaseFile {
    pub file_name: String,
    pub table: CsvTable,
    pub key_index: BTreeMap<String, usize>,
    /// Pre-filtered non-blank row indices sorted alphabetically by key (computed once at load).
    pub sorted_valid_rows: Vec<usize>,
    pub languages: Vec<String>,
}

impl LocBaseFile {
    /// Looks up the official base value for `(key, language)`.
    pub fn get_value(&self, key: &str, language: &str) -> Option<&str> {
        let &row_idx = self.key_index.get(key)?;
        let col_idx = self.table.find_column(language)?;
        self.table.rows[row_idx].get(col_idx)
    }

    /// Returns all non-empty language values for `key` in this official CSV file.
    pub fn all_language_values(&self, key: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let Some(&row_idx) = self.key_index.get(key) else {
            return out;
        };
        let row = &self.table.rows[row_idx];
        for (col_idx, lang_name) in self.table.language_columns() {
            if let Some(val) = row.get(col_idx) {
                out.insert(lang_name, val.to_string());
            }
        }
        out
    }
}

/// Deterministic staleness fingerprint for War Thunder's official `<WT_ROOT>/lang/` CSV files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocBaseFingerprint {
    /// War Thunder game version string when the base catalog was fingerprinted (e.g. `"2.43.0.15"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_version: Option<String>,
    /// Number of official CSV files included in this fingerprint.
    pub file_count: usize,
    /// Deterministic FNV-1a 64-bit hash of sorted official CSV `(filename, size, mtime_secs, mtime_nanos)`.
    pub content_hash: String,
}

impl LocBaseFingerprint {
    /// Computes a deterministic staleness fingerprint for official CSV files under `lang_dir`.
    pub fn compute(lang_dir: &Path, game_version: Option<&str>) -> Result<Self, LocError> {
        const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

        #[inline]
        fn fnv_update(mut hash: u64, bytes: &[u8]) -> u64 {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(FNV_PRIME);
            }
            hash
        }

        if !lang_dir.is_dir() {
            return Ok(Self {
                game_version: game_version.map(str::to_owned),
                file_count: 0,
                content_hash: format!("v1:{FNV_OFFSET_BASIS:016x}:0"),
            });
        }

        let candidate_names = collect_official_csv_candidates(lang_dir);
        let mut hash = FNV_OFFSET_BASIS;
        let mut file_count = 0usize;

        for name in candidate_names {
            let path = lang_dir.join(&name);
            if !path.is_file() {
                continue;
            }
            let meta = fs::metadata(&path).map_err(|e| LocError::io(&path, e))?;
            let size = meta.len();
            let (mtime_secs, mtime_nanos) = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or((0u64, 0u32), |d| (d.as_secs(), d.subsec_nanos()));

            file_count += 1;
            hash = fnv_update(hash, b"F");
            hash = fnv_update(hash, &(name.len() as u64).to_le_bytes());
            hash = fnv_update(hash, name.as_bytes());
            hash = fnv_update(hash, &size.to_le_bytes());
            hash = fnv_update(hash, &mtime_secs.to_le_bytes());
            hash = fnv_update(hash, &mtime_nanos.to_le_bytes());
        }

        Ok(Self {
            game_version: game_version.map(str::to_owned),
            file_count,
            content_hash: format!("v1:{hash:016x}:{file_count}"),
        })
    }
}

/// Returns `true` when the cached official `lang/` base catalog should be considered stale
/// (missing fingerprint, game version changed, or official CSV count/sizes/mtimes changed).
pub fn is_base_stale(
    current_game_version: Option<&str>,
    cached_fingerprint: Option<&LocBaseFingerprint>,
    lang_dir: &Path,
) -> bool {
    let Some(cached) = cached_fingerprint else {
        return true;
    };
    if cached.game_version.as_deref() != current_game_version {
        return true;
    }
    let Ok(fresh) = LocBaseFingerprint::compute(lang_dir, current_game_version) else {
        return true;
    };
    fresh.file_count != cached.file_count || fresh.content_hash != cached.content_hash
}

fn collect_official_csv_candidates(lang_dir: &Path) -> BTreeSet<String> {
    let mut candidate_names: BTreeSet<String> = BTreeSet::new();
    let blk_path = lang_dir.join("localization.blk");
    if blk_path.is_file()
        && let Ok(blk) = LocalizationBlk::parse_file(&blk_path)
    {
        for rel in blk.official_entries() {
            if !rel.contains('/') {
                candidate_names.insert(rel);
            }
        }
    }

    if let Ok(read_dir) = fs::read_dir(lang_dir) {
        for entry in read_dir.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(".csv") {
                continue;
            }
            if name.to_ascii_lowercase().starts_with("usr_") {
                continue;
            }
            if candidate_names.is_empty() || is_official_lang_csv_name(name) {
                candidate_names.insert(name.to_string());
            }
        }
    }

    candidate_names
}

/// In-memory read-only catalog of all official War Thunder CSV files loaded from `<WT_ROOT>/lang/`.
#[derive(Debug, Clone, Default)]
pub struct LocBaseCatalog {
    pub files: BTreeMap<String, LocBaseFile>,
    /// Ordered list of file names aligned with `u16` file indices in [`LocRowRef::Base`].
    pub file_names: Vec<String>,
    /// Reverse lookup `file_name -> file_idx` for O(1) index resolution.
    pub file_indices: BTreeMap<String, u16>,
    pub languages: Vec<String>,
}

impl LocBaseCatalog {
    /// Loads all official War Thunder `*.csv` files from `lang_dir` (never mutating any file).
    ///
    /// Ignores WT-Wingman's own `wt_wingman/` directory and any mission `usr_*.csv` files.
    pub fn load_from_lang_dir(lang_dir: &Path) -> Result<Self, LocError> {
        if !lang_dir.is_dir() {
            return Ok(Self::default());
        }

        let candidate_names = collect_official_csv_candidates(lang_dir);

        let mut tasks: Vec<(String, PathBuf, u64)> = candidate_names
            .into_iter()
            .filter_map(|name| {
                let path = lang_dir.join(&name);
                if !path.is_file() {
                    return None;
                }
                let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                Some((name, path, size))
            })
            .collect();

        // Longest Processing Time first so large files (`units.csv`, `menu.csv`) start first.
        tasks.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

        let parse_one = |name: &str, path: &Path| -> Option<LocBaseFile> {
            let table = CsvTable::parse_file(path).ok()?;
            let key_index = table.key_index();
            let lang_cols = table.language_columns();
            let lang_col_indices: Vec<usize> = lang_cols.iter().map(|(i, _)| *i).collect();
            let sorted_valid_rows: Vec<usize> = key_index
                .values()
                .copied()
                .filter(|&row_idx| !table.rows[row_idx].is_blank_or_divider(&lang_col_indices))
                .collect();
            let languages: Vec<String> = lang_cols.into_iter().map(|(_, lang)| lang).collect();
            Some(LocBaseFile {
                file_name: name.to_string(),
                table,
                key_index,
                sorted_valid_rows,
                languages,
            })
        };

        let worker_count = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1)
            .min(8)
            .min(tasks.len());

        let parsed_files: Vec<LocBaseFile> = if worker_count <= 1 {
            tasks
                .iter()
                .filter_map(|(name, path, _)| parse_one(name, path))
                .collect()
        } else {
            let next_idx = AtomicUsize::new(0);
            let tasks_ref = &tasks;
            let next_idx_ref = &next_idx;
            let mut per_worker: Vec<Vec<LocBaseFile>> = std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(worker_count);
                for _ in 0..worker_count {
                    handles.push(s.spawn(move || {
                        let mut local = Vec::new();
                        loop {
                            let idx = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                            let Some((name, path, _)) = tasks_ref.get(idx) else {
                                break;
                            };
                            if let Some(bf) = parse_one(name, path) {
                                local.push(bf);
                            }
                        }
                        local
                    }));
                }
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_default())
                    .collect()
            });
            let total_len = per_worker.iter().map(Vec::len).sum();
            let mut combined = Vec::with_capacity(total_len);
            for bucket in per_worker.drain(..) {
                combined.extend(bucket);
            }
            combined
        };

        let mut files = BTreeMap::new();
        let mut lang_set: BTreeSet<String> = BTreeSet::new();
        for bf in parsed_files {
            for lang in &bf.languages {
                lang_set.insert(lang.clone());
            }
            files.insert(bf.file_name.clone(), bf);
        }

        let file_names: Vec<String> = files.keys().cloned().collect();
        let file_indices: BTreeMap<String, u16> = file_names
            .iter()
            .enumerate()
            .filter_map(|(idx, name)| u16::try_from(idx).ok().map(|i| (name.clone(), i)))
            .collect();

        let mut languages: Vec<String> = lang_set.into_iter().collect();
        // Put Chinese / English / Russian / TChinese first for ergonomic selection.
        languages.sort_by(|a, b| {
            let rank = |s: &str| match s.to_ascii_lowercase().as_str() {
                "chinese" => 0,
                "english" => 1,
                "tchinese" => 2,
                "russian" => 3,
                "japanese" => 4,
                "german" => 5,
                "french" => 6,
                _ => 10,
            };
            rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
        });

        Ok(Self {
            files,
            file_names,
            file_indices,
            languages,
        })
    }

    /// Total number of valid (non-blank) base rows across all loaded official CSV files.
    pub fn total_valid_rows(&self) -> usize {
        self.files.values().map(|f| f.sorted_valid_rows.len()).sum()
    }

    /// Looks up the official base value for `(target_csv, key, language)`.
    pub fn get_base_value(&self, target_csv: &str, key: &str, language: &str) -> Option<&str> {
        self.files.get(target_csv)?.get_value(key, language)
    }

    /// Returns `true` if `key` exists in `target_csv`.
    pub fn contains_key(&self, target_csv: &str, key: &str) -> bool {
        self.files
            .get(target_csv)
            .is_some_and(|f| f.key_index.contains_key(key))
    }

    /// Returns a list of `(file_name, row_count)` summaries for all loaded official CSVs.
    pub fn file_summaries(&self) -> Vec<(String, usize)> {
        self.files
            .iter()
            .map(|(name, file)| (name.clone(), file.key_index.len()))
            .collect()
    }

    /// Extracts localized `(Chinese, English)` vehicle display names from the loaded `units.csv`
    /// table, keyed by lowercased vehicle stem ID.
    ///
    /// Resolves key suffixes with priority `_shop` (4) > `_0` (3) > `_1` (2) > `_2` (1),
    /// stripping zero-width spaces (`\u{200B}`) and surrounding whitespace, so callers do not
    /// need to re-parse `units.csv` separately.
    pub fn extract_vehicle_names(&self) -> BTreeMap<String, (Option<String>, Option<String>)> {
        let Some(units_file) = self.files.get("units.csv").or_else(|| {
            self.files
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("units.csv"))
                .map(|(_, f)| f)
        }) else {
            return BTreeMap::new();
        };

        let table = &units_file.table;
        let zh_col = table.find_column("Chinese");
        let en_col = table.find_column("English");
        if zh_col.is_none() && en_col.is_none() {
            return BTreeMap::new();
        }

        #[derive(Default)]
        struct BestVehicleName {
            zh_prio: u8,
            zh: Option<String>,
            en_prio: u8,
            en: Option<String>,
        }

        #[inline]
        fn clean_display_name(raw: &str) -> Option<String> {
            let cleaned = if raw.contains('\u{200B}') {
                raw.replace('\u{200B}', "").trim().to_owned()
            } else {
                raw.trim().to_owned()
            };
            (!cleaned.is_empty()).then_some(cleaned)
        }

        let mut best: BTreeMap<String, BestVehicleName> = BTreeMap::new();
        for row in &table.rows {
            let key = row.key();
            let (vehicle_id, prio) = if let Some(stem) = key.strip_suffix("_shop") {
                (stem, 4u8)
            } else if let Some(stem) = key.strip_suffix("_0") {
                (stem, 3u8)
            } else if let Some(stem) = key.strip_suffix("_1") {
                (stem, 2u8)
            } else if let Some(stem) = key.strip_suffix("_2") {
                (stem, 1u8)
            } else {
                continue;
            };
            if vehicle_id.is_empty() {
                continue;
            }
            let zh = zh_col.and_then(|c| row.get(c)).and_then(clean_display_name);
            let en = en_col.and_then(|c| row.get(c)).and_then(clean_display_name);
            if zh.is_none() && en.is_none() {
                continue;
            }
            let lower_id = vehicle_id.to_ascii_lowercase();
            let entry = best.entry(lower_id).or_default();
            if let Some(zh_val) = zh
                && prio > entry.zh_prio
            {
                entry.zh_prio = prio;
                entry.zh = Some(zh_val);
            }
            if let Some(en_val) = en
                && prio > entry.en_prio
            {
                entry.en_prio = prio;
                entry.en = Some(en_val);
            }
        }

        best.into_iter().map(|(k, v)| (k, (v.zh, v.en))).collect()
    }
}

/// Scope filter for querying CSV entries in the direct editor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LocQueryScope {
    /// Search/browse across all loaded official CSV files + workspace overrides.
    #[default]
    AllFiles,
    /// Show only entries modified in the current playset workspace.
    ModifiedOnly,
    /// Show only entries bookmarked as favorites by the user.
    Favorites,
    /// Restrict to a specific official CSV file (e.g. `"menu.csv"`, `"units.csv"`).
    File(String),
}

/// Parameters for querying and fuzzy-searching the direct CSV editor table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocQueryParams {
    pub scope: LocQueryScope,
    pub language: String,
    pub query: String,
    pub modified_only: bool,
    pub source_filter: Option<String>,
    pub limit: Option<usize>,
}

/// Compact handle identifying a single row without allocating per-row Strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocRowRef {
    /// Entry backed by an official CSV row in [`LocBaseCatalog`].
    Base { file_idx: u16, row_idx: u32 },
    /// Custom added key existing only in [`LocWorkspace::overrides`] or [`LocWorkspace::favorites`].
    Added { target_csv: String, key: String },
}

/// Lightweight virtualized row handle returned by [`query_workspace_handles`].
///
/// Materialized on demand into [`LocRowView`] only for the ~15–20 visible rows inside the
/// viewport via [`materialize_row_handle`], eliminating hundreds of thousands of heap allocations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocRowHandle {
    pub row_ref: LocRowRef,
    pub is_modified: bool,
    pub is_favorite: bool,
    pub match_score: i32,
}

/// Single projected row rendered in the direct CSV editor table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocRowView {
    pub target_csv: String,
    pub key: String,
    pub language: String,
    pub base_value: String,
    pub english_reference: Option<String>,
    pub current_value: String,
    pub is_modified: bool,
    pub is_favorite: bool,
    pub is_added_key: bool,
    pub source_id: Option<String>,
    pub source_label: Option<String>,
    pub placeholder_warning: bool,
    pub has_special_chars: bool,
    pub match_score: i32,
}

struct ParsedToken {
    lower: String,
    chars: Vec<char>,
    is_ascii: bool,
}

/// Precompiled query tokens avoiding repeated per-row allocations during fuzzy search.
struct ParsedQuery {
    tokens: Vec<ParsedToken>,
}

impl ParsedQuery {
    fn new(query: &str) -> Self {
        let tokens = query
            .split_whitespace()
            .filter_map(|tok| {
                let lower = tok.to_lowercase();
                if lower.is_empty() {
                    return None;
                }
                let is_ascii = lower.is_ascii();
                let chars: Vec<char> = if is_ascii {
                    Vec::new()
                } else {
                    lower.chars().collect()
                };
                Some(ParsedToken {
                    lower,
                    chars,
                    is_ascii,
                })
            })
            .collect();
        Self { tokens }
    }

    fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    fn score_haystack(&self, haystack: &str) -> Option<i32> {
        if self.tokens.is_empty() {
            return Some(0);
        }
        if haystack.is_empty() {
            return None;
        }
        let hay_is_ascii = haystack.is_ascii();
        let mut total_score = 0i32;

        for tok in &self.tokens {
            let s = if tok.is_ascii && hay_is_ascii {
                score_ascii_token(tok.lower.as_bytes(), haystack.as_bytes())?
            } else {
                score_unicode_token(tok, haystack)?
            };
            total_score += s;
        }
        Some(total_score)
    }
}

#[inline]
fn is_sep_byte(b: u8) -> bool {
    matches!(b, b'/' | b'_' | b'-' | b' ' | b'.')
}

#[inline]
fn is_sep_char(c: char) -> bool {
    matches!(c, '/' | '_' | '-' | ' ' | '.')
}

/// Zero-allocation ASCII case-insensitive substring + subsequence fuzzy scorer.
fn score_ascii_token(tok: &[u8], hay: &[u8]) -> Option<i32> {
    let tlen = tok.len();
    let hlen = hay.len();
    if tlen == 0 {
        return Some(0);
    }
    if tlen > hlen {
        return None;
    }

    // 1. Fast exact case-insensitive substring scan (zero heap allocations).
    let first = tok[0];
    let limit = hlen - tlen;
    let mut i = 0usize;
    while i <= limit {
        if hay[i].to_ascii_lowercase() == first {
            let mut matched = true;
            let mut j = 1usize;
            while j < tlen {
                if hay[i + j].to_ascii_lowercase() != tok[j] {
                    matched = false;
                    break;
                }
                j += 1;
            }
            if matched {
                let mut bonus = 120 + (tlen as i32 * 8);
                if i == 0 {
                    bonus += 80;
                } else if is_sep_byte(hay[i - 1]) {
                    bonus += 45;
                }
                if hlen == tlen {
                    bonus += 100;
                }
                return Some(bonus - (i.min(200) as i32 / 4));
            }
        }
        i += 1;
    }

    // 2. Zero-allocation subsequence fuzzy scan.
    let mut h_idx = 0usize;
    let mut first_pos = None;
    let mut prev_pos: Option<usize> = None;
    let mut consecutive = 0i32;
    let mut token_score = 0i32;

    for &tb in tok {
        let mut found = None;
        while h_idx < hlen {
            if hay[h_idx].to_ascii_lowercase() == tb {
                found = Some(h_idx);
                h_idx += 1;
                break;
            }
            h_idx += 1;
        }
        let pos = found?;
        if first_pos.is_none() {
            first_pos = Some(pos);
        }
        token_score += 10;
        if pos == 0 || is_sep_byte(hay[pos - 1]) {
            token_score += 18;
        }
        if prev_pos == Some(pos.saturating_sub(1)) && pos > 0 {
            consecutive += 1;
            token_score += consecutive * 6;
        } else {
            consecutive = 0;
        }
        prev_pos = Some(pos);
    }

    let span = h_idx.saturating_sub(first_pos.unwrap_or(0));
    let gap_penalty = span.saturating_sub(tlen).min(80) as i32;
    Some((token_score - gap_penalty).max(1))
}

/// Allocation-minimal Unicode fuzzy scorer (SIMD `str::contains` fast-path for CJK,
/// streaming single-pass subsequence fallback).
fn score_unicode_token(tok: &ParsedToken, haystack: &str) -> Option<i32> {
    // 1. Direct SIMD substring check (exact hit for Chinese/CJK and already-lowercase text!).
    if let Some(byte_pos) = haystack.find(&tok.lower) {
        let char_len = if tok.is_ascii {
            tok.lower.len()
        } else {
            tok.chars.len()
        };
        let mut bonus = 120 + (char_len as i32 * 8);
        if byte_pos == 0 {
            bonus += 80;
        } else if haystack[..byte_pos].ends_with(is_sep_char) {
            bonus += 45;
        }
        if haystack.len() == tok.lower.len() {
            bonus += 100;
        }
        return Some(bonus - (byte_pos.min(200) as i32 / 4));
    }

    // 2. If haystack contains uppercase ASCII or non-ASCII uppercase, check lowercase substring
    //    only if ASCII fast check couldn't hit; for pure CJK (no uppercase letters), skip straight
    //    to streaming subsequence scan with ZERO heap allocations!
    let has_upper = haystack.chars().any(char::is_uppercase);
    if has_upper {
        let hay_lower = haystack.to_lowercase();
        if let Some(byte_pos) = hay_lower.find(&tok.lower) {
            let char_len = if tok.is_ascii {
                tok.lower.len()
            } else {
                tok.chars.len()
            };
            let mut bonus = 120 + (char_len as i32 * 8);
            if byte_pos == 0 {
                bonus += 80;
            } else if hay_lower[..byte_pos].ends_with(is_sep_char) {
                bonus += 45;
            }
            if hay_lower.len() == tok.lower.len() {
                bonus += 100;
            }
            return Some(bonus - (byte_pos.min(200) as i32 / 4));
        }
    }

    // 3. Streaming zero-allocation Unicode subsequence match.
    let mut tok_iter = if tok.is_ascii {
        None
    } else {
        Some(tok.chars.iter().copied())
    };
    let mut ascii_iter = if tok.is_ascii {
        Some(tok.lower.chars())
    } else {
        None
    };
    let next_target = |t_it: &mut Option<std::iter::Copied<std::slice::Iter<'_, char>>>,
                       a_it: &mut Option<std::str::Chars<'_>>| {
        if let Some(it) = t_it {
            it.next()
        } else if let Some(it) = a_it {
            it.next()
        } else {
            None
        }
    };

    let Some(mut target) = next_target(&mut tok_iter, &mut ascii_iter) else {
        return Some(0);
    };
    let tok_len = if tok.is_ascii {
        tok.lower.len()
    } else {
        tok.chars.len()
    };

    let mut pos = 0usize;
    let mut prev_char: Option<char> = None;
    let mut first_pos: Option<usize> = None;
    let mut last_match_pos: Option<usize> = None;
    let mut consecutive = 0i32;
    let mut token_score = 0i32;

    for raw_c in haystack.chars() {
        for hc in raw_c.to_lowercase() {
            if hc == target {
                if first_pos.is_none() {
                    first_pos = Some(pos);
                }
                token_score += 10;
                if pos == 0 || prev_char.is_some_and(is_sep_char) {
                    token_score += 18;
                }
                if last_match_pos == Some(pos.saturating_sub(1)) && pos > 0 {
                    consecutive += 1;
                    token_score += consecutive * 6;
                } else {
                    consecutive = 0;
                }
                last_match_pos = Some(pos);
                if let Some(next_c) = next_target(&mut tok_iter, &mut ascii_iter) {
                    target = next_c;
                } else {
                    let span = (pos + 1).saturating_sub(first_pos.unwrap_or(0));
                    let gap_penalty = span.saturating_sub(tok_len).min(80) as i32;
                    return Some((token_score - gap_penalty).max(1));
                }
            }
            prev_char = Some(hc);
            pos += 1;
        }
    }
    None
}

/// Computes a Unicode-aware fuzzy match score (`Some(score)` if matched, higher is better).
///
/// Supports multi-token queries (every whitespace-separated token must match), exact substring
/// bonuses, prefix & separator boundary bonuses (`/` `_` ` `), and subsequence matching so both
/// English keys (`"killen"` -> `"hud/kill_enemy"`) and Chinese phrases (`"摧目标"` -> `"摧毁目标"`)
/// match naturally.
pub fn fuzzy_match_score(query: &str, haystack: &str) -> Option<i32> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Some(0);
    }
    let parsed = ParsedQuery::new(trimmed);
    parsed.score_haystack(haystack)
}

/// Detects War Thunder formatting placeholders (`{name}`, `%s`, `%d`, `<color=...>`) present in
/// `base` that are missing from `custom`.
pub fn detect_missing_placeholders(base: &str, custom: &str) -> Vec<String> {
    if base.is_empty() || base == custom {
        return Vec::new();
    }
    let mut missing = Vec::new();
    for token in extract_placeholders(base) {
        if !custom.contains(&token) && !missing.contains(&token) {
            missing.push(token);
        }
    }
    missing
}

fn extract_placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'{'
            && let Some(rel_end) = text[i..].find('}')
        {
            let token = &text[i..=i + rel_end];
            if token.len() >= 3 && token.len() <= 48 && !token.contains('\n') {
                out.push(token.to_string());
                i += rel_end + 1;
                continue;
            }
        }
        if bytes[i] == b'%' && i + 1 < len {
            let next = bytes[i + 1];
            if matches!(next, b's' | b'd' | b'f' | b'i' | b'u') {
                out.push(text[i..i + 2].to_string());
                i += 2;
                continue;
            }
        }
        if bytes[i] == b'<'
            && text[i..].starts_with("<color=")
            && let Some(rel_end) = text[i..].find('>')
        {
            let token = &text[i..=i + rel_end];
            if token.len() <= 32 {
                out.push(token.to_string());
                i += rel_end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Returns `true` if `text` contains War Thunder layout control characters (`\t`, literal `\\t`,
/// zero-width space `\u{200B}`, or embedded newlines).
pub fn has_special_loc_chars(text: &str) -> bool {
    text.contains('\t')
        || text.contains("\\t")
        || text.contains('\u{200B}')
        || text.contains('\n')
        || text.contains('\r')
}

/// High-performance virtualized query returning lightweight [`LocRowHandle`]s with zero per-row
/// `String` allocations across hundreds of thousands of CSV entries.
pub fn query_workspace_handles(
    base_catalog: &LocBaseCatalog,
    workspace: &LocWorkspace,
    params: &LocQueryParams,
) -> (Vec<LocRowHandle>, usize) {
    let parsed_query = ParsedQuery::new(params.query.trim());
    let has_query = !parsed_query.is_empty();
    let only_modified = params.modified_only
        || matches!(params.scope, LocQueryScope::ModifiedOnly)
        || params.source_filter.is_some();
    let only_favorites = matches!(params.scope, LocQueryScope::Favorites);

    let target_files: Vec<String> = match &params.scope {
        LocQueryScope::File(f) => vec![f.clone()],
        LocQueryScope::Favorites => {
            let mut set: BTreeSet<String> = workspace.favorites.keys().cloned().collect();
            if only_modified {
                set.retain(|f| workspace.overrides.contains_key(f));
            }
            set.into_iter().collect()
        }
        _ => {
            if only_modified {
                workspace.overrides.keys().cloned().collect()
            } else {
                let mut set: BTreeSet<String> = base_catalog.file_names.iter().cloned().collect();
                for f in workspace.overrides.keys() {
                    set.insert(f.clone());
                }
                set.into_iter().collect()
            }
        }
    };

    let mut modified_handles: Vec<LocRowHandle> = Vec::new();
    let mut base_handles: Vec<LocRowHandle> = Vec::new();
    let mut total_matched = 0usize;

    for target_csv in &target_files {
        let base_file = base_catalog.files.get(target_csv);
        let file_idx = base_catalog.file_indices.get(target_csv).copied();
        let ws_file = workspace.overrides.get(target_csv);
        let fav_set = workspace.favorites.get(target_csv);

        if only_modified && ws_file.is_none() {
            continue;
        }
        if only_favorites && fav_set.is_none() {
            continue;
        }

        let file_matches_query = if has_query {
            parsed_query.score_haystack(target_csv)
        } else {
            None
        };

        let lang_col = base_file.and_then(|bf| bf.table.find_column(&params.language));

        if only_favorites {
            // Fast O(|favorites|) path!
            if let Some(fav_keys) = fav_set {
                for key in fav_keys {
                    let ov = ws_file.and_then(|wf| find_lang_override(wf, key, &params.language));
                    if only_modified && ov.is_none() {
                        continue;
                    }
                    if let Some(ref src_f) = params.source_filter
                        && ov.is_none_or(|o| o.source_id != *src_f)
                    {
                        continue;
                    }
                    let base_idx = base_file.and_then(|bf| bf.key_index.get(key).copied());
                    let base_val = match (base_file, base_idx, lang_col) {
                        (Some(bf), Some(ridx), Some(c)) => bf.table.rows[ridx].get(c).unwrap_or(""),
                        _ => "",
                    };
                    let current_val = ov.map(|o| o.value.as_str()).unwrap_or(base_val);
                    let score = if has_query {
                        let Some(s) = score_row_parsed(
                            &parsed_query,
                            file_matches_query,
                            key,
                            base_val,
                            current_val,
                        ) else {
                            continue;
                        };
                        s
                    } else {
                        0
                    };
                    total_matched += 1;
                    let is_modified = ov.is_some();
                    let row_ref = match (file_idx, base_idx) {
                        (Some(fi), Some(ri)) => LocRowRef::Base {
                            file_idx: fi,
                            row_idx: ri as u32,
                        },
                        _ => LocRowRef::Added {
                            target_csv: target_csv.clone(),
                            key: key.clone(),
                        },
                    };
                    let handle = LocRowHandle {
                        row_ref,
                        is_modified,
                        is_favorite: true,
                        match_score: score,
                    };
                    if is_modified {
                        modified_handles.push(handle);
                    } else {
                        base_handles.push(handle);
                    }
                }
            }
            continue;
        }

        if only_modified {
            // Fast O(|modified|) path!
            if let Some(ws_keys) = ws_file {
                for (key, langs) in ws_keys {
                    let Some(ov) = find_lang_in_map(langs, &params.language) else {
                        continue;
                    };
                    if let Some(ref src_f) = params.source_filter
                        && ov.source_id != *src_f
                    {
                        continue;
                    }
                    let base_idx = base_file.and_then(|bf| bf.key_index.get(key).copied());
                    let base_val = match (base_file, base_idx, lang_col) {
                        (Some(bf), Some(ridx), Some(c)) => bf.table.rows[ridx].get(c).unwrap_or(""),
                        _ => "",
                    };
                    let score = if has_query {
                        let Some(s) = score_row_parsed(
                            &parsed_query,
                            file_matches_query,
                            key,
                            base_val,
                            &ov.value,
                        ) else {
                            continue;
                        };
                        s
                    } else {
                        0
                    };
                    total_matched += 1;
                    let row_ref = match (file_idx, base_idx) {
                        (Some(fi), Some(ri)) => LocRowRef::Base {
                            file_idx: fi,
                            row_idx: ri as u32,
                        },
                        _ => LocRowRef::Added {
                            target_csv: target_csv.clone(),
                            key: key.clone(),
                        },
                    };
                    modified_handles.push(LocRowHandle {
                        row_ref,
                        is_modified: true,
                        is_favorite: fav_set.is_some_and(|s| s.contains(key)),
                        match_score: score,
                    });
                }
            }
            continue;
        }

        // Full base scan over pre-sorted `sorted_valid_rows`: ZERO String allocations!
        if let (Some(bf), Some(fi)) = (base_file, file_idx) {
            let has_ws = ws_file.is_some();
            let has_fav = fav_set.is_some();
            for &row_idx in &bf.sorted_valid_rows {
                let row = &bf.table.rows[row_idx];
                let key = row.key();
                let base_val = lang_col.and_then(|c| row.get(c)).unwrap_or("");
                let ov = if has_ws {
                    ws_file.and_then(|wf| find_lang_override(wf, key, &params.language))
                } else {
                    None
                };
                let current_val = ov.map(|o| o.value.as_str()).unwrap_or(base_val);

                let score = if has_query {
                    let Some(s) = score_row_parsed(
                        &parsed_query,
                        file_matches_query,
                        key,
                        base_val,
                        current_val,
                    ) else {
                        continue;
                    };
                    s
                } else {
                    0
                };

                total_matched += 1;
                let is_modified = ov.is_some();
                let handle = LocRowHandle {
                    row_ref: LocRowRef::Base {
                        file_idx: fi,
                        row_idx: row_idx as u32,
                    },
                    is_modified,
                    is_favorite: has_fav && fav_set.is_some_and(|s| s.contains(key)),
                    match_score: score,
                };
                if is_modified {
                    modified_handles.push(handle);
                } else {
                    base_handles.push(handle);
                }
            }
        }

        // Append any workspace added keys that do not exist in `base_file`.
        if let Some(ws_keys) = ws_file {
            for (key, langs) in ws_keys {
                if base_file.is_some_and(|bf| bf.key_index.contains_key(key)) {
                    continue;
                }
                let Some(ov) = find_lang_in_map(langs, &params.language) else {
                    continue;
                };
                let score = if has_query {
                    let Some(s) =
                        score_row_parsed(&parsed_query, file_matches_query, key, "", &ov.value)
                    else {
                        continue;
                    };
                    s
                } else {
                    0
                };
                total_matched += 1;
                modified_handles.push(LocRowHandle {
                    row_ref: LocRowRef::Added {
                        target_csv: target_csv.clone(),
                        key: key.clone(),
                    },
                    is_modified: true,
                    is_favorite: fav_set.is_some_and(|s| s.contains(key)),
                    match_score: score,
                });
            }
        }
    }

    // Combine modified-first + unmodified without O(N log N) string sorting when query is empty!
    let mut handles = modified_handles;
    handles.extend(base_handles);

    if has_query {
        handles.sort_by(|a, b| {
            b.match_score
                .cmp(&a.match_score)
                .then_with(|| b.is_modified.cmp(&a.is_modified))
        });
    }

    if let Some(limit) = params.limit
        && handles.len() > limit
    {
        handles.truncate(limit);
    }

    (handles, total_matched)
}

/// Materializes a single [`LocRowHandle`] into a [`LocRowView`] for viewport rendering.
pub fn materialize_row_handle(
    base_catalog: &LocBaseCatalog,
    workspace: &LocWorkspace,
    handle: &LocRowHandle,
    language: &str,
) -> LocRowView {
    match &handle.row_ref {
        LocRowRef::Base { file_idx, row_idx } => {
            let target_csv = base_catalog
                .file_names
                .get(*file_idx as usize)
                .cloned()
                .unwrap_or_default();
            let Some(bf) = base_catalog.files.get(&target_csv) else {
                return LocRowView {
                    target_csv,
                    key: String::new(),
                    language: language.to_string(),
                    base_value: String::new(),
                    english_reference: None,
                    current_value: String::new(),
                    is_modified: handle.is_modified,
                    is_favorite: handle.is_favorite,
                    is_added_key: false,
                    source_id: None,
                    source_label: None,
                    placeholder_warning: false,
                    has_special_chars: false,
                    match_score: handle.match_score,
                };
            };
            let row = &bf.table.rows[*row_idx as usize];
            let key = row.key();
            let lang_col = bf.table.find_column(language);
            let base_val = lang_col.and_then(|c| row.get(c)).unwrap_or("");
            let ov = workspace
                .overrides
                .get(&target_csv)
                .and_then(|wf| find_lang_override(wf, key, language));
            let current_val = ov.map(|o| o.value.as_str()).unwrap_or(base_val);
            let is_modified = ov.is_some();
            let placeholder_warning =
                is_modified && !detect_missing_placeholders(base_val, current_val).is_empty();
            let has_special_chars =
                has_special_loc_chars(base_val) || has_special_loc_chars(current_val);
            LocRowView {
                target_csv,
                key: key.to_string(),
                language: language.to_string(),
                base_value: base_val.to_string(),
                english_reference: None,
                current_value: current_val.to_string(),
                is_modified,
                is_favorite: handle.is_favorite,
                is_added_key: false,
                source_id: ov.map(|o| o.source_id.clone()),
                source_label: ov.map(|o| workspace.source_label(&o.source_id)),
                placeholder_warning,
                has_special_chars,
                match_score: handle.match_score,
            }
        }
        LocRowRef::Added { target_csv, key } => {
            let ov = workspace
                .overrides
                .get(target_csv)
                .and_then(|wf| find_lang_override(wf, key, language));
            let current_val = ov.map(|o| o.value.as_str()).unwrap_or("");
            LocRowView {
                target_csv: target_csv.clone(),
                key: key.clone(),
                language: language.to_string(),
                base_value: String::new(),
                english_reference: None,
                current_value: current_val.to_string(),
                is_modified: ov.is_some(),
                is_favorite: handle.is_favorite,
                is_added_key: true,
                source_id: ov.map(|o| o.source_id.clone()),
                source_label: ov.map(|o| workspace.source_label(&o.source_id)),
                placeholder_warning: false,
                has_special_chars: has_special_loc_chars(current_val),
                match_score: handle.match_score,
            }
        }
    }
}

/// Queries and fuzzy-searches entries across `base_catalog` overlaid by `workspace`.
pub fn query_workspace_rows(
    base_catalog: &LocBaseCatalog,
    workspace: &LocWorkspace,
    params: &LocQueryParams,
) -> (Vec<LocRowView>, usize) {
    let (handles, total) = query_workspace_handles(base_catalog, workspace, params);
    let rows = handles
        .iter()
        .map(|h| materialize_row_handle(base_catalog, workspace, h, &params.language))
        .collect();
    (rows, total)
}

#[inline]
fn find_lang_in_map<'a>(
    langs: &'a BTreeMap<String, LocOverrideEntry>,
    language: &str,
) -> Option<&'a LocOverrideEntry> {
    langs.get(language).or_else(|| {
        langs
            .iter()
            .find(|(l, _)| l.eq_ignore_ascii_case(language))
            .map(|(_, v)| v)
    })
}

#[inline]
fn find_lang_override<'a>(
    ws_file: &'a BTreeMap<String, BTreeMap<String, LocOverrideEntry>>,
    key: &str,
    language: &str,
) -> Option<&'a LocOverrideEntry> {
    ws_file
        .get(key)
        .and_then(|langs| find_lang_in_map(langs, language))
}

#[inline]
fn score_row_parsed(
    query: &ParsedQuery,
    file_score: Option<i32>,
    key: &str,
    base_val: &str,
    current_val: &str,
) -> Option<i32> {
    let mut best: Option<i32> = None;
    if let Some(s) = query.score_haystack(current_val) {
        best = Some(s + 20);
    }
    if base_val != current_val
        && let Some(s) = query.score_haystack(base_val)
    {
        best = Some(best.map_or(s + 10, |prev| prev.max(s + 10)));
    }
    if let Some(s) = query.score_haystack(key) {
        best = Some(best.map_or(s + 15, |prev| prev.max(s + 15)));
    }
    if best.is_none() {
        return file_score;
    }
    best
}

// ============================================================================
// 3-Way Pack Import Diff Engine (Base vs Current Workspace vs Incoming Pack)
// ============================================================================

/// Classification of a single diff item when importing a localization pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocDiffKind {
    /// Existing base key not currently overridden by this playset (clean addition).
    CleanOverride,
    /// Current playset already has a different override for this `(target_csv, key, language)`.
    Conflict,
    /// Key does not exist in the official base CSVs (added key).
    AddedKey,
}

/// Per-file summary counts inside a [`LocDiffPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LocDiffFileStat {
    pub file_name: String,
    pub total_count: usize,
    pub clean_count: usize,
    pub conflict_count: usize,
    pub added_count: usize,
}

/// Single reviewable diff item produced by comparing an incoming pack against official base and
/// the current playset workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocDiffEntry {
    /// Deterministic identifier `"{target_csv}\0{key}\0{language}"`.
    pub id: String,
    pub target_csv: String,
    pub key: String,
    pub language: String,
    pub kind: LocDiffKind,
    pub base_value: Option<String>,
    pub current_value: Option<String>,
    pub current_source_label: Option<String>,
    pub incoming_value: String,
    pub placeholder_warning: bool,
}

/// Structured 3-way diff plan for importing a localization pack into a playset workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocDiffPlan {
    pub pack_name: String,
    pub paradigm: LocParadigm,
    pub available_languages: Vec<String>,
    pub entries: Vec<LocDiffEntry>,
    pub file_stats: BTreeMap<String, LocDiffFileStat>,
    pub clean_count: usize,
    pub conflict_count: usize,
    pub added_count: usize,
    pub unchanged_count: usize,
}

/// Nested patch table mapping `target_csv -> key -> language -> text`.
pub type LocPatchMap = BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>;

/// Extracts raw `target_csv -> (key -> (language -> value))` patches from a [`DetectedLocPack`]
/// (selecting specific variant file names if provided, and optionally including unreferenced
/// Paradigm A modular CSVs).
pub fn extract_detected_pack_patches(
    detected: &DetectedLocPack,
    selected_file_names: Option<&BTreeSet<String>>,
    include_unreferenced: bool,
) -> Result<LocPatchMap, LocError> {
    match detected.paradigm {
        LocParadigm::ModularBlkOverlay => {
            let ov =
                extract_modular_overlay("diff-preview", "diff", detected, include_unreferenced)?;
            Ok(ov.patches)
        }
        LocParadigm::FullCsvReplacement
        | LocParadigm::MultiVariantCsv
        | LocParadigm::PackJsonBundle
        | LocParadigm::CustomOverlay => {
            let mut patches: LocPatchMap = BTreeMap::new();
            for cand in &detected.csv_candidates {
                if let Some(allowed) = selected_file_names
                    && !allowed.contains(&cand.file_name)
                {
                    continue;
                }
                let table = CsvTable::parse_file(&cand.path)?;
                let target_csv = if cand.inferred_target.is_empty() {
                    infer_target_csv_domain(&cand.file_name, &table)
                } else {
                    cand.inferred_target.clone()
                };
                let extracted = extract_table_entries(&table, None);
                let target_map = patches.entry(target_csv).or_default();
                for (key, langs) in extracted {
                    let slot = target_map.entry(key).or_default();
                    for (lang, val) in langs {
                        slot.insert(lang, val);
                    }
                }
            }
            Ok(patches)
        }
    }
}

/// Computes a 3-way [`LocDiffPlan`] comparing `incoming_patches` against `base_catalog` (official
/// `<WT_ROOT>/lang/*.csv`) and `current_workspace` (current playset overrides).
///
/// Identical entries (where incoming equals the effective current value, or equals base when not
/// overridden) are folded into `unchanged_count`.
pub fn compute_pack_diff(
    pack_name: impl Into<String>,
    paradigm: LocParadigm,
    incoming_patches: &BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
    base_catalog: Option<&LocBaseCatalog>,
    current_workspace: &LocWorkspace,
    language_filter: Option<&str>,
) -> LocDiffPlan {
    let mut lang_set: BTreeSet<String> = BTreeSet::new();
    for keys in incoming_patches.values() {
        for langs in keys.values() {
            for lang in langs.keys() {
                lang_set.insert(lang.clone());
            }
        }
    }
    let mut available_languages: Vec<String> = lang_set.into_iter().collect();
    available_languages.sort_by(|a, b| {
        let rank = |s: &str| match s.to_ascii_lowercase().as_str() {
            "chinese" => 0,
            "english" => 1,
            "tchinese" => 2,
            "russian" => 3,
            _ => 10,
        };
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });

    let mut entries = Vec::new();
    let mut file_stats: BTreeMap<String, LocDiffFileStat> = BTreeMap::new();
    let mut clean_count = 0usize;
    let mut conflict_count = 0usize;
    let mut added_count = 0usize;
    let mut unchanged_count = 0usize;

    for (target_csv, keys) in incoming_patches {
        let base_file = base_catalog.and_then(|c| c.files.get(target_csv));

        for (key, langs) in keys {
            let key_in_base = base_file.is_some_and(|bf| bf.key_index.contains_key(key));

            for (lang, incoming_val) in langs {
                if let Some(wanted) = language_filter
                    && !lang.eq_ignore_ascii_case(wanted)
                {
                    continue;
                }

                let base_val = base_file
                    .and_then(|bf| bf.get_value(key, lang))
                    .map(str::to_string);
                let current_ov = current_workspace.get_override(target_csv, key, lang);

                // Determine whether incoming actually changes anything.
                if let Some(ov) = current_ov {
                    if ov.value == *incoming_val {
                        unchanged_count += 1;
                        continue;
                    }
                    let id = make_diff_entry_id(target_csv, key, lang);
                    let placeholder_warning = base_val
                        .as_deref()
                        .is_some_and(|b| !detect_missing_placeholders(b, incoming_val).is_empty());
                    conflict_count += 1;
                    let stat =
                        file_stats
                            .entry(target_csv.clone())
                            .or_insert_with(|| LocDiffFileStat {
                                file_name: target_csv.clone(),
                                ..Default::default()
                            });
                    stat.total_count += 1;
                    stat.conflict_count += 1;
                    entries.push(LocDiffEntry {
                        id,
                        target_csv: target_csv.clone(),
                        key: key.clone(),
                        language: lang.clone(),
                        kind: LocDiffKind::Conflict,
                        base_value: base_val,
                        current_value: Some(ov.value.clone()),
                        current_source_label: Some(current_workspace.source_label(&ov.source_id)),
                        incoming_value: incoming_val.clone(),
                        placeholder_warning,
                    });
                } else if key_in_base {
                    if base_val.as_deref() == Some(incoming_val.as_str()) {
                        unchanged_count += 1;
                        continue;
                    }
                    let id = make_diff_entry_id(target_csv, key, lang);
                    let placeholder_warning = base_val
                        .as_deref()
                        .is_some_and(|b| !detect_missing_placeholders(b, incoming_val).is_empty());
                    clean_count += 1;
                    let stat =
                        file_stats
                            .entry(target_csv.clone())
                            .or_insert_with(|| LocDiffFileStat {
                                file_name: target_csv.clone(),
                                ..Default::default()
                            });
                    stat.total_count += 1;
                    stat.clean_count += 1;
                    entries.push(LocDiffEntry {
                        id,
                        target_csv: target_csv.clone(),
                        key: key.clone(),
                        language: lang.clone(),
                        kind: LocDiffKind::CleanOverride,
                        base_value: base_val,
                        current_value: None,
                        current_source_label: None,
                        incoming_value: incoming_val.clone(),
                        placeholder_warning,
                    });
                } else {
                    // Key not present in base (or base catalog unavailable).
                    if incoming_val.is_empty() {
                        unchanged_count += 1;
                        continue;
                    }
                    let kind = if base_catalog.is_some_and(|c| !c.files.is_empty()) {
                        LocDiffKind::AddedKey
                    } else {
                        LocDiffKind::CleanOverride
                    };
                    let id = make_diff_entry_id(target_csv, key, lang);
                    let stat =
                        file_stats
                            .entry(target_csv.clone())
                            .or_insert_with(|| LocDiffFileStat {
                                file_name: target_csv.clone(),
                                ..Default::default()
                            });
                    stat.total_count += 1;
                    match kind {
                        LocDiffKind::AddedKey => {
                            added_count += 1;
                            stat.added_count += 1;
                        }
                        LocDiffKind::CleanOverride => {
                            clean_count += 1;
                            stat.clean_count += 1;
                        }
                        LocDiffKind::Conflict => {}
                    }
                    entries.push(LocDiffEntry {
                        id,
                        target_csv: target_csv.clone(),
                        key: key.clone(),
                        language: lang.clone(),
                        kind,
                        base_value: None,
                        current_value: None,
                        current_source_label: None,
                        incoming_value: incoming_val.clone(),
                        placeholder_warning: false,
                    });
                }
            }
        }
    }

    // Order Conflicts first, then CleanOverride, then AddedKey, sorted by file & key.
    entries.sort_by(|a, b| {
        let kind_rank = |k: LocDiffKind| match k {
            LocDiffKind::Conflict => 0,
            LocDiffKind::CleanOverride => 1,
            LocDiffKind::AddedKey => 2,
        };
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.target_csv.cmp(&b.target_csv))
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| a.language.cmp(&b.language))
    });

    LocDiffPlan {
        pack_name: pack_name.into(),
        paradigm,
        available_languages,
        entries,
        file_stats,
        clean_count,
        conflict_count,
        added_count,
        unchanged_count,
    }
}

/// Single chosen diff item to merge into a [`LocWorkspace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocDiffApplyItem {
    pub target_csv: String,
    pub key: String,
    pub language: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_value: Option<String>,
}

/// Applies selected diff items into `workspace` under a new imported-pack source batch.
///
/// Returns `(source_id, applied_count)`.
pub fn apply_diff_items_to_workspace(
    workspace: &mut LocWorkspace,
    pack_name: &str,
    paradigm: LocParadigm,
    items: &[LocDiffApplyItem],
    timestamp_secs: u64,
) -> (String, usize) {
    let source_id = generate_import_source_id(pack_name, timestamp_secs, &workspace.sources);
    let source = LocSourceRecord {
        id: source_id.clone(),
        label: pack_name.to_string(),
        kind: LocSourceKind::ImportedPack,
        created_at: timestamp_secs,
        paradigm: Some(paradigm),
    };

    let mut applied = 0usize;
    for item in items {
        if workspace.set_override_inner(
            &item.target_csv,
            &item.key,
            &item.language,
            item.value.clone(),
            item.base_value.as_deref(),
            &source,
            false,
        ) {
            applied += 1;
        }
    }
    workspace.prune_unused_sources();
    (source_id, applied)
}

/// Builds a deterministic diff entry ID from `(target_csv, key, language)`.
pub fn make_diff_entry_id(target_csv: &str, key: &str, language: &str) -> String {
    format!("{target_csv}\0{key}\0{language}")
}

fn generate_import_source_id(
    pack_name: &str,
    timestamp_secs: u64,
    existing: &BTreeMap<String, LocSourceRecord>,
) -> String {
    let slug: String = pack_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join("-");
    let base = if slug.is_empty() {
        format!("import-{timestamp_secs}")
    } else {
        format!("import-{slug}-{timestamp_secs}")
    };
    if !existing.contains_key(&base) {
        return base;
    }
    for n in 2u32.. {
        let cand = format!("{base}-{n}");
        if !existing.contains_key(&cand) {
            return cand;
        }
    }
    unreachable!("infinite counter")
}

fn default_workspace_schema_version() -> u32 {
    WORKSPACE_SCHEMA_VERSION
}

fn default_manual_source_id() -> String {
    MANUAL_SOURCE_ID.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_lang_dir() -> TempDir {
        let dir = TempDir::new().unwrap();
        let lang = dir.path();
        fs::write(
            lang.join("localization.blk"),
            "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/units.csv\"\r\n}\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("menu.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
             exp_reasons/kill;Target destroyed;摧毁目标\r\n\
             exp_reasons/critical_hit;Critical hit;致命伤\r\n\
             mainmenu/welcome;Welcome {player};欢迎 {player}\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("units.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
             us_m1a2_abrams_shop;M1A2 Abrams;M1A2 艾布拉姆斯\r\n\
             us_m1a2_abrams_0;M1A2 Abrams;M1A2 艾布拉姆斯\r\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn workspace_edit_revert_and_pure_overlay_export() {
        let dir = sample_lang_dir();
        let catalog = LocBaseCatalog::load_from_lang_dir(dir.path()).unwrap();
        assert_eq!(catalog.files.len(), 2);
        assert_eq!(catalog.languages, vec!["Chinese", "English"]);

        let mut ws = LocWorkspace::new("ps-daily");
        let manual = LocSourceRecord {
            id: MANUAL_SOURCE_ID.into(),
            label: "手动编辑".into(),
            kind: LocSourceKind::Manual,
            created_at: 100,
            paradigm: None,
        };

        // Edit kill message preserving \t and U+200B
        assert!(ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "一\u{200B}发\\t入魂".into(),
            catalog.get_base_value("menu.csv", "exp_reasons/kill", "Chinese"),
            manual.clone(),
        ));
        assert_eq!(ws.cell_count(), 1);

        // Editing back to exact base value automatically removes the override!
        assert!(ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "摧毁目标".into(),
            catalog.get_base_value("menu.csv", "exp_reasons/kill", "Chinese"),
            manual.clone(),
        ));
        assert!(ws.is_empty());
        assert!(ws.sources.is_empty());

        // Re-apply manual edit + an imported batch, verify source revert & pure overlay
        ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "一发入魂".into(),
            Some("摧毁目标"),
            manual,
        );
        let (batch_id, applied) = apply_diff_items_to_workspace(
            &mut ws,
            "NewZh",
            LocParadigm::ModularBlkOverlay,
            &[LocDiffApplyItem {
                target_csv: "units.csv".into(),
                key: "us_m1a2_abrams_shop".into(),
                language: "Chinese".into(),
                value: "M1A2 艾布拉姆斯 (历史名)".into(),
                base_value: Some("M1A2 艾布拉姆斯".into()),
            }],
            200,
        );
        assert_eq!(applied, 1);
        assert_eq!(ws.cell_count(), 2);
        assert_eq!(ws.source_summaries().len(), 2);

        // Pure overlay strips all source metadata
        let pure = ws.to_pure_overlay();
        assert_eq!(pure.entry_count(), 2);
        assert_eq!(
            pure.patches["menu.csv"]["exp_reasons/kill"]["Chinese"],
            "一发入魂"
        );

        // Revert only the imported batch -> manual edit survives!
        assert_eq!(ws.revert_source(&batch_id), 1);
        assert_eq!(ws.cell_count(), 1);
        assert!(
            ws.get_override("menu.csv", "exp_reasons/kill", "Chinese")
                .is_some()
        );
        assert!(
            ws.get_override("units.csv", "us_m1a2_abrams_shop", "Chinese")
                .is_none()
        );

        // Favorites toggle, survive revert_all, and are excluded from to_pure_overlay
        assert!(ws.toggle_favorite("menu.csv", "exp_reasons/kill"));
        assert!(ws.is_favorite("menu.csv", "exp_reasons/kill"));
        assert_eq!(ws.favorite_count(), 1);

        // Global revert clears overrides & sources while preserving favorites
        assert_eq!(ws.revert_all(), 1);
        assert!(ws.is_empty());
        assert!(ws.is_favorite("menu.csv", "exp_reasons/kill"));
        assert!(!ws.toggle_favorite("menu.csv", "exp_reasons/kill"));
        assert_eq!(ws.favorite_count(), 0);
    }

    #[test]
    fn fuzzy_search_and_three_way_diff() {
        let dir = sample_lang_dir();
        let catalog = LocBaseCatalog::load_from_lang_dir(dir.path()).unwrap();
        let mut ws = LocWorkspace::new("ps-daily");
        ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "一发入魂".into(),
            Some("摧毁目标"),
            LocSourceRecord {
                id: MANUAL_SOURCE_ID.into(),
                label: "手动编辑".into(),
                kind: LocSourceKind::Manual,
                created_at: 100,
                paradigm: None,
            },
        );

        // Fuzzy subsequence search in Chinese & English keys
        assert!(fuzzy_match_score("摧目标", "摧毁目标").is_some());
        assert!(fuzzy_match_score("m1ab", "us_m1a2_abrams_shop").is_some());
        assert!(fuzzy_match_score("zzz", "摧毁目标").is_none());

        let (rows, total) = query_workspace_rows(
            &catalog,
            &ws,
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
        assert!(rows[0].is_modified);

        // Placeholder detection
        assert_eq!(
            detect_missing_placeholders("欢迎 {player}", "欢迎来到游戏"),
            vec!["{player}".to_string()]
        );

        // 3-way diff: 1 conflict (exp_reasons/kill), 1 clean override (us_m1a2_abrams_shop), 1 unchanged, 1 added key
        let mut incoming: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>> =
            BTreeMap::new();
        incoming
            .entry("menu.csv".into())
            .or_default()
            .entry("exp_reasons/kill".into())
            .or_default()
            .insert("Chinese".into(), "敌方载具已摧毁".into());
        incoming
            .entry("menu.csv".into())
            .or_default()
            .entry("exp_reasons/critical_hit".into())
            .or_default()
            .insert("Chinese".into(), "致命伤".into()); // identical to base -> skipped
        incoming
            .entry("menu.csv".into())
            .or_default()
            .entry("custom/extra_key".into())
            .or_default()
            .insert("Chinese".into(), "新增词条".into());
        incoming
            .entry("units.csv".into())
            .or_default()
            .entry("us_m1a2_abrams_shop".into())
            .or_default()
            .insert("Chinese".into(), "M1A2 艾布拉姆斯 (美)".into());

        let plan = compute_pack_diff(
            "CommunityPack",
            LocParadigm::FullCsvReplacement,
            &incoming,
            Some(&catalog),
            &ws,
            Some("Chinese"),
        );
        assert_eq!(plan.conflict_count, 1);
        assert_eq!(plan.clean_count, 1);
        assert_eq!(plan.added_count, 1);
        assert_eq!(plan.unchanged_count, 1);
        assert_eq!(plan.entries[0].kind, LocDiffKind::Conflict);
        assert_eq!(plan.entries[0].current_value.as_deref(), Some("一发入魂"));
        assert_eq!(plan.entries[0].incoming_value, "敌方载具已摧毁");
    }

    #[test]
    fn bulk_apply_10k_diff_items_is_linear_and_compact_json_roundtrips() {
        let mut ws = LocWorkspace::new("ps-bulk");
        let items: Vec<LocDiffApplyItem> = (0..10_000)
            .map(|i| LocDiffApplyItem {
                target_csv: if i % 2 == 0 {
                    "units.csv".into()
                } else {
                    "menu.csv".into()
                },
                key: format!("key_{i:05}"),
                language: "Chinese".into(),
                value: format!("自定义\u{200B}词条\\t{i}"),
                base_value: Some(format!("原始词条{i}")),
            })
            .collect();

        let started = std::time::Instant::now();
        let (source_id, applied) = apply_diff_items_to_workspace(
            &mut ws,
            "BulkPack",
            LocParadigm::FullCsvReplacement,
            &items,
            1_700_000_000,
        );
        let elapsed = started.elapsed();

        assert_eq!(applied, 10_000);
        assert_eq!(ws.cell_count(), 10_000);
        assert_eq!(ws.sources.len(), 1);
        assert!(ws.sources.contains_key(&source_id));
        assert!(
            elapsed.as_secs() < 5,
            "10k apply_diff_items_to_workspace should be O(N), took {elapsed:?}"
        );

        // Compact JSON persistence round-trips cleanly and contains no pretty-print newlines.
        let dir = TempDir::new().unwrap();
        let json_path = dir.path().join("ps-bulk.json");
        ws.save_json(&json_path).unwrap();
        let raw_json = fs::read(&json_path).unwrap();
        assert!(
            !raw_json.contains(&b'\n'),
            "compact workspace JSON should not contain formatting newlines"
        );
        let reloaded = LocWorkspace::load_or_default(&json_path, "ps-bulk").unwrap();
        assert_eq!(reloaded, ws);
    }

    #[test]
    fn overrides_fingerprint_ignores_favorites_and_sources_but_tracks_override_changes() {
        let mut ws = LocWorkspace::new("ps-fp");
        let fp_empty = ws.overrides_fingerprint();

        // Toggling favorites on empty workspace does not change fingerprint.
        ws.toggle_favorite("menu.csv", "exp_reasons/kill");
        assert_eq!(ws.overrides_fingerprint(), fp_empty);

        let src_a = LocSourceRecord {
            id: "src-a".into(),
            label: "Label A".into(),
            kind: LocSourceKind::ImportedPack,
            created_at: 100,
            paradigm: Some(LocParadigm::ModularBlkOverlay),
        };
        ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "一发入魂".into(),
            Some("摧毁目标"),
            src_a,
        );
        let fp_one = ws.overrides_fingerprint();
        assert_ne!(fp_one, fp_empty);

        // Toggling favorites never changes fingerprint.
        ws.toggle_favorite("units.csv", "us_m1a2_abrams_shop");
        ws.toggle_favorite("menu.csv", "exp_reasons/kill");
        assert_eq!(ws.overrides_fingerprint(), fp_one);

        // Replacing only source metadata (same override value) keeps fingerprint identical.
        let src_b = LocSourceRecord {
            id: "src-b".into(),
            label: "Renamed Label B".into(),
            kind: LocSourceKind::Manual,
            created_at: 999,
            paradigm: None,
        };
        ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "一发入魂".into(),
            Some("摧毁目标"),
            src_b.clone(),
        );
        assert_eq!(ws.overrides_fingerprint(), fp_one);

        // Changing override value DOES change fingerprint.
        ws.set_override(
            "menu.csv",
            "exp_reasons/kill",
            "Chinese",
            "击毁目标".into(),
            Some("摧毁目标"),
            src_b,
        );
        assert_ne!(ws.overrides_fingerprint(), fp_one);
    }

    #[test]
    fn extract_vehicle_names_and_parallel_base_catalog_load() {
        let dir = TempDir::new().unwrap();
        let lang = dir.path();
        fs::write(
            lang.join("localization.blk"),
            "locTable{\r\n\
               file:t=\"%lang/menu.csv\"\r\n\
               file:t=\"%lang/units.csv\"\r\n\
               file:t=\"%lang/ui.csv\"\r\n\
               file:t=\"%lang/shop.csv\"\r\n\
             }\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("menu.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\nmenu/ok;OK;确定\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("ui.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\nui/back;Back;返回\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("shop.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\nshop/buy;Buy;购买\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("units.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\n\
             US_M1A2_2;M1A2 (2);艾布拉姆斯2\r\n\
             US_M1A2_1;M1A2 (1);艾布拉姆斯1\r\n\
             US_M1A2_0;M1A2 (0);艾布拉姆斯0\r\n\
             US_M1A2_shop;  M1A2\u{200B} Abrams  ; M1A2\u{200B} 艾布拉姆斯 \r\n\
             su_27_1;Su-27 (1);苏-27 (1)\r\n\
             su_27_0;Su-27;苏\u{200B}-27\r\n\
             su_27_shop;;苏-27 商店\r\n\
             leopard_2a7_2;Leopard 2A7;豹2A7\r\n\
             non_vehicle_key;Ignored;忽略\r\n",
        )
        .unwrap();

        let catalog = LocBaseCatalog::load_from_lang_dir(lang).unwrap();
        assert_eq!(
            catalog.file_names,
            vec!["menu.csv", "shop.csv", "ui.csv", "units.csv"]
        );
        assert_eq!(catalog.languages, vec!["Chinese", "English"]);

        let names = catalog.extract_vehicle_names();
        assert_eq!(
            names.get("us_m1a2"),
            Some(&(Some("M1A2 艾布拉姆斯".into()), Some("M1A2 Abrams".into())))
        );
        // For su_27: `_shop` has Chinese only (prio 4), English falls back to `_0` (prio 3).
        assert_eq!(
            names.get("su_27"),
            Some(&(Some("苏-27 商店".into()), Some("Su-27".into())))
        );
        assert_eq!(
            names.get("leopard_2a7"),
            Some(&(Some("豹2A7".into()), Some("Leopard 2A7".into())))
        );
        assert!(!names.contains_key("non_vehicle_key"));
    }

    #[test]
    fn base_fingerprint_detects_version_file_count_and_size_changes() {
        let dir = TempDir::new().unwrap();
        let lang = dir.path();
        fs::write(
            lang.join("localization.blk"),
            "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/units.csv\"\r\n}\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("menu.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\nmenu/ok;OK;确定\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("units.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\nu/1;Tank;坦克\r\n",
        )
        .unwrap();
        // Mission CSVs must be ignored by the official base fingerprint.
        fs::write(lang.join("usr_mission.csv"), "k;v\r\n").unwrap();

        let fp = LocBaseFingerprint::compute(lang, Some("2.43.0.15")).unwrap();
        assert_eq!(fp.game_version.as_deref(), Some("2.43.0.15"));
        assert_eq!(fp.file_count, 2);

        // Unchanged dir & version -> not stale.
        assert!(!is_base_stale(Some("2.43.0.15"), Some(&fp), lang));
        // Missing cached fingerprint -> stale.
        assert!(is_base_stale(Some("2.43.0.15"), None, lang));
        // Game version bump -> stale immediately.
        assert!(is_base_stale(Some("2.43.0.20"), Some(&fp), lang));
        // Mutating an official CSV size -> stale.
        fs::write(
            lang.join("menu.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\nmenu/ok;OK;确定\r\nmenu/new;New;新增\r\n",
        )
        .unwrap();
        assert!(is_base_stale(Some("2.43.0.15"), Some(&fp), lang));

        // Recomputing fingerprint makes it fresh again; adding another official CSV makes it stale.
        let fp2 = LocBaseFingerprint::compute(lang, Some("2.43.0.15")).unwrap();
        assert!(!is_base_stale(Some("2.43.0.15"), Some(&fp2), lang));
        fs::write(
            lang.join("ui.csv"),
            "<ID|readonly|noverify>;<English>;<Chinese>\r\nui/a;A;甲\r\n",
        )
        .unwrap();
        assert!(is_base_stale(Some("2.43.0.15"), Some(&fp2), lang));
    }

    #[test]
    fn copy_language_column_respects_only_empty_preserves_special_chars_and_tracks_source() {
        let mut ws = LocWorkspace::new("ps-copy");
        let manual = LocSourceRecord {
            id: MANUAL_SOURCE_ID.into(),
            label: "Manual".into(),
            kind: LocSourceKind::Manual,
            created_at: 10,
            paradigm: None,
        };
        ws.set_override(
            "menu.csv",
            "kill/air",
            "Chinese",
            "击\u{200B}落\\t敌\t机".into(),
            None,
            manual.clone(),
        );
        ws.set_override(
            "menu.csv",
            "kill/ground",
            "Chinese",
            "摧毁地面".into(),
            None,
            manual.clone(),
        );
        ws.set_override(
            "menu.csv",
            "kill/ground",
            "HChinese",
            "已有繁体".into(),
            None,
            manual,
        );

        // Same language is a no-op.
        assert_eq!(
            ws.copy_language_column("Chinese", "chinese", false, "copy_batch"),
            0
        );

        // only_empty = true copies only `kill/air` and preserves existing `kill/ground` HChinese.
        let copied_empty = ws.copy_language_column("Chinese", "HChinese", true, "copy_zh_to_hzh");
        assert_eq!(copied_empty, 1);
        assert_eq!(
            ws.get_override("menu.csv", "kill/air", "HChinese")
                .map(|e| (e.value.as_str(), e.source_id.as_str())),
            Some(("击\u{200B}落\\t敌\t机", "copy_zh_to_hzh"))
        );
        assert_eq!(
            ws.get_override("menu.csv", "kill/ground", "HChinese")
                .map(|e| (e.value.as_str(), e.source_id.as_str())),
            Some(("已有繁体", MANUAL_SOURCE_ID))
        );
        assert!(ws.sources.contains_key("copy_zh_to_hzh"));

        // only_empty = false overwrites `kill/ground` too (and skips already-identical `kill/air`).
        let copied_overwrite =
            ws.copy_language_column("Chinese", "HChinese", false, "copy_zh_to_hzh");
        assert_eq!(copied_overwrite, 1);
        assert_eq!(
            ws.get_override("menu.csv", "kill/ground", "HChinese")
                .map(|e| (e.value.as_str(), e.source_id.as_str())),
            Some(("摧毁地面", "copy_zh_to_hzh"))
        );
    }
}
