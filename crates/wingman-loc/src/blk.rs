use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::LocError;

/// Known official War Thunder `lang/*.csv` filenames shipped by Gaijin in `localization.blk`.
pub const OFFICIAL_LANG_CSV_FILES: &[&str] = &[
    "_common_languages.csv",
    "_keyboard.csv",
    "_legal.csv",
    "_missing.csv",
    "_online.csv",
    "benchmark.csv",
    "controls.csv",
    "encyclopedia.csv",
    "encyclopedia_tips.csv",
    "inf.csv",
    "matching.csv",
    "menu.csv",
    "menu_chat.csv",
    "menu_clan.csv",
    "menu_debriefing.csv",
    "menu_discount_description.csv",
    "menu_events.csv",
    "menu_multiplayer.csv",
    "menu_options.csv",
    "missions_briefing.csv",
    "missions_campaign.csv",
    "missions_chapters.csv",
    "missions_debriefings.csv",
    "missions_dynamic.csv",
    "missions_fails.csv",
    "missions_hints.csv",
    "missions_locations.csv",
    "missions_objectives.csv",
    "missions_pilots.csv",
    "missions_single.csv",
    "missions_training.csv",
    "missions_tutorial.csv",
    "missions_versus.csv",
    "pc_UiMessages.csv",
    "ps4_specific.csv",
    "ps5_specific.csv",
    "shop.csv",
    "speech_coral_sea.csv",
    "speech_guadalcanal.csv",
    "speech_honolulu.csv",
    "speech_midway.csv",
    "speech_tutorial.csv",
    "speech_video.csv",
    "speech_wake_island.csv",
    "ui.csv",
    "units.csv",
    "units_modifications.csv",
    "units_weaponry.csv",
    "unlocks_achievements.csv",
    "unlocks_attachables.csv",
    "unlocks_challenges.csv",
    "unlocks_conditions.csv",
    "unlocks_decals.csv",
    "unlocks_medals.csv",
    "unlocks_skins.csv",
    "unlocks_streaks.csv",
    "worldwar.csv",
    "xboxOne_specific.csv",
];

/// Returns `true` if `file_name` matches a known official War Thunder `lang/*.csv` file.
pub fn is_official_lang_csv_name(file_name: &str) -> bool {
    OFFICIAL_LANG_CSV_FILES
        .iter()
        .any(|official| official.eq_ignore_ascii_case(file_name))
}

/// Parsed view of `<WT_ROOT>/lang/localization.blk`'s `locTable` and `locTableFull` blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalizationBlk {
    /// Raw `file:t="..."` values inside `locTable{ ... }`, in order.
    pub loc_table: Vec<String>,
    /// Raw `file:t="..."` values inside `locTableFull{ ... }`, in order.
    pub loc_table_full: Vec<String>,
}

impl LocalizationBlk {
    /// Reads and parses a `localization.blk` file from disk.
    pub fn parse_file(path: &Path) -> Result<Self, LocError> {
        let content = fs::read_to_string(path).map_err(|e| LocError::io(path, e))?;
        Self::parse(&content)
    }

    /// Parses `locTable` and `locTableFull` entries from a `localization.blk` text string.
    pub fn parse(content: &str) -> Result<Self, LocError> {
        let (_, _, loc_table_body) = find_named_block(content, "locTable")
            .ok_or_else(|| LocError::InvalidBlk("missing `locTable{ ... }` block".to_string()))?;

        let loc_table = extract_file_entries(loc_table_body);
        let loc_table_full = find_named_block(content, "locTableFull")
            .map(|(_, _, body)| extract_file_entries(body))
            .unwrap_or_default();

        Ok(Self {
            loc_table,
            loc_table_full,
        })
    }

    /// Returns relative paths under `lang/` for custom modular overlay CSV entries in `locTable`
    /// (for example `NewZh/NewZh_units.csv` or `cnmod/cnmod_units.csv`).
    ///
    /// An entry is considered a custom overlay if it starts with `%lang/` and either resides in
    /// a subdirectory (contains `/`) or its filename is not in [`OFFICIAL_LANG_CSV_FILES`].
    pub fn custom_overlay_entries(&self) -> Vec<String> {
        self.loc_table
            .iter()
            .filter_map(|raw| {
                let rel = strip_lang_prefix(raw)?;
                let is_custom = rel.contains('/') || !is_official_lang_csv_name(rel);
                is_custom.then(|| rel.to_string())
            })
            .collect()
    }

    /// Returns relative paths under `lang/` for official CSV entries in `locTable`.
    pub fn official_entries(&self) -> Vec<String> {
        self.loc_table
            .iter()
            .filter_map(|raw| {
                let rel = strip_lang_prefix(raw)?;
                let is_official = !rel.contains('/') && is_official_lang_csv_name(rel);
                is_official.then(|| rel.to_string())
            })
            .collect()
    }

    /// Diagnoses consistency between `locTable` and `locTableFull` and verifies whether
    /// referenced custom (and official) CSV files exist on disk under `lang_dir`.
    pub fn diagnose_tables(&self, lang_dir: &Path) -> LocBlkDiagnostics {
        let mut diag = LocBlkDiagnostics {
            has_loc_table_full: !self.loc_table_full.is_empty(),
            loc_table_count: self.loc_table.len(),
            loc_table_full_count: self.loc_table_full.len(),
            ..LocBlkDiagnostics::default()
        };

        let mut seen_loc_table: BTreeSet<String> = BTreeSet::new();
        let mut seen_loc_table_full: BTreeSet<String> = BTreeSet::new();
        let mut checked_missing_custom: BTreeSet<String> = BTreeSet::new();
        let mut checked_missing_official: BTreeSet<String> = BTreeSet::new();
        let mut checked_unsafe: BTreeSet<String> = BTreeSet::new();

        for raw in &self.loc_table {
            let norm = normalize_blk_lang_entry(raw);
            let norm_lower = norm.to_ascii_lowercase();
            if !seen_loc_table.insert(norm_lower.clone()) {
                diag.duplicate_loc_table_entries.push(raw.clone());
            }

            if let Some(rel) = strip_lang_prefix(raw) {
                if validate_lang_relative_entry(rel).is_err() {
                    if checked_unsafe.insert(norm_lower) {
                        diag.unsafe_entries.push(raw.clone());
                    }
                    continue;
                }
                let is_custom = rel.contains('/') || !is_official_lang_csv_name(rel);
                let disk_path = lang_dir.join(rel);
                if !disk_path.is_file() {
                    if is_custom {
                        if checked_missing_custom.insert(norm_lower) {
                            diag.missing_custom_csvs.push(rel.to_string());
                        }
                    } else if checked_missing_official.insert(norm_lower) {
                        diag.missing_official_csvs.push(rel.to_string());
                    }
                }
            }
        }

        for raw in &self.loc_table_full {
            let norm = normalize_blk_lang_entry(raw);
            let norm_lower = norm.to_ascii_lowercase();
            if !seen_loc_table_full.insert(norm_lower.clone()) {
                diag.duplicate_loc_table_full_entries.push(raw.clone());
            }

            if !seen_loc_table.contains(&norm_lower) {
                diag.only_in_loc_table_full.push(raw.clone());
            }

            if let Some(rel) = strip_lang_prefix(raw) {
                if validate_lang_relative_entry(rel).is_err() {
                    if checked_unsafe.insert(norm_lower) {
                        diag.unsafe_entries.push(raw.clone());
                    }
                    continue;
                }
                let is_custom = rel.contains('/') || !is_official_lang_csv_name(rel);
                if is_custom
                    && !lang_dir.join(rel).is_file()
                    && checked_missing_custom.insert(norm_lower)
                {
                    diag.missing_custom_csvs.push(rel.to_string());
                }
            }
        }

        if diag.has_loc_table_full {
            let mut reported_custom: BTreeSet<String> = BTreeSet::new();
            for rel in self.custom_overlay_entries() {
                let norm_lower = normalize_blk_lang_entry(&rel).to_ascii_lowercase();
                if !seen_loc_table_full.contains(&norm_lower) && reported_custom.insert(norm_lower)
                {
                    diag.custom_missing_from_loc_table_full.push(rel);
                }
            }
        }

        diag
    }
}

/// Structured diagnostics for `<WT_ROOT>/lang/localization.blk` `locTable` & `locTableFull`
/// consistency and referenced CSV presence on disk.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LocBlkDiagnostics {
    /// Whether `locTableFull` contained at least one entry.
    pub has_loc_table_full: bool,
    /// Total entries in `locTable`.
    pub loc_table_count: usize,
    /// Total entries in `locTableFull`.
    pub loc_table_full_count: usize,
    /// Custom overlay CSV relative paths referenced in `locTable` or `locTableFull` that do not
    /// exist under `lang_dir`.
    pub missing_custom_csvs: Vec<String>,
    /// Official CSV relative paths referenced in `locTable` that do not exist under `lang_dir`.
    pub missing_official_csvs: Vec<String>,
    /// Raw entries present in `locTableFull` that are absent from `locTable`.
    pub only_in_loc_table_full: Vec<String>,
    /// Custom overlay relative paths present in `locTable` that are absent from `locTableFull`
    /// (populated only when `locTableFull` is non-empty).
    pub custom_missing_from_loc_table_full: Vec<String>,
    /// Duplicate entries found within `locTable`.
    pub duplicate_loc_table_entries: Vec<String>,
    /// Duplicate entries found within `locTableFull`.
    pub duplicate_loc_table_full_entries: Vec<String>,
    /// Entries failing [`validate_lang_relative_entry`] (e.g. `..` traversal).
    pub unsafe_entries: Vec<String>,
}

impl LocBlkDiagnostics {
    /// Returns `true` when there are no missing custom CSVs, table inconsistencies, duplicates,
    /// or unsafe relative paths.
    pub fn is_healthy(&self) -> bool {
        self.missing_custom_csvs.is_empty()
            && self.only_in_loc_table_full.is_empty()
            && self.custom_missing_from_loc_table_full.is_empty()
            && self.duplicate_loc_table_entries.is_empty()
            && self.duplicate_loc_table_full_entries.is_empty()
            && self.unsafe_entries.is_empty()
    }
}

/// Losslessly mounts WT-Wingman overlay entries into `localization.blk`'s `locTable{ ... }` block.
///
/// - Removes only entries listed in `previously_managed` (leaving all official and third-party
///   entries intact).
/// - Appends `new_entries` (normalized to `%lang/<rel_path>`) before the closing `}` of
///   `locTable{ ... }`, skipping duplicates already present.
/// - Preserves original line endings (`\r\n` vs `\n`), indentation, comments, and every other
///   block in `localization.blk` byte-for-byte.
pub fn mount_overlay_entries(
    blk_content: &str,
    previously_managed: &[String],
    new_entries: &[String],
) -> Result<String, LocError> {
    let (body_start, body_end, body) = find_named_block(blk_content, "locTable")
        .ok_or_else(|| LocError::InvalidBlk("missing `locTable{ ... }` block".to_string()))?;

    let eol = if blk_content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    let remove_set: BTreeSet<String> = previously_managed
        .iter()
        .map(|e| normalize_blk_lang_entry(e).to_ascii_lowercase())
        .collect();

    let mut indent = "  ".to_string();
    let mut kept_lines: Vec<String> = Vec::new();
    let mut existing_lower: BTreeSet<String> = BTreeSet::new();

    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if let Some(val) = parse_file_t_line(trimmed) {
            if let Some(leading) = raw_line.find("file:t") {
                indent = raw_line[..leading].to_string();
            }
            let norm_lower = normalize_blk_lang_entry(val).to_ascii_lowercase();
            if remove_set.contains(&norm_lower) {
                continue;
            }
            existing_lower.insert(norm_lower);
        }
        kept_lines.push(raw_line.to_string());
    }

    // Trim trailing blank lines inside the block body so inserted entries sit neatly at the bottom.
    while kept_lines.last().is_some_and(|l| l.trim().is_empty()) {
        kept_lines.pop();
    }

    for entry in new_entries {
        let clean = normalize_blk_lang_entry(entry);
        let rel = strip_lang_prefix(&clean).unwrap_or(&clean);
        validate_lang_relative_entry(rel)?;
        let norm_lower = clean.to_ascii_lowercase();
        if existing_lower.insert(norm_lower) {
            kept_lines.push(format!("{indent}file:t=\"{clean}\""));
        }
    }

    let mut new_body = String::new();
    if !kept_lines.is_empty() {
        // If original body began with a newline right after `{`, preserve that leading newline.
        if (body.starts_with("\r\n") || body.starts_with('\n')) && !kept_lines[0].is_empty() {
            new_body.push_str(eol);
        }
        for (idx, line) in kept_lines.iter().enumerate() {
            if idx == 0 && line.is_empty() {
                new_body.push_str(eol);
                continue;
            }
            new_body.push_str(line);
            new_body.push_str(eol);
        }
    }

    let mut out = String::with_capacity(blk_content.len() + new_entries.len() * 48);
    out.push_str(&blk_content[..body_start]);
    out.push_str(&new_body);
    out.push_str(&blk_content[body_end..]);
    Ok(out)
}

/// Losslessly removes WT-Wingman-managed entries from `localization.blk`'s `locTable{ ... }` block.
pub fn unmount_overlay_entries(
    blk_content: &str,
    managed_entries: &[String],
) -> Result<String, LocError> {
    mount_overlay_entries(blk_content, managed_entries, &[])
}

/// Normalizes a relative lang path (`NewZh/NewZh_units.csv`) or `%lang/...` string into
/// `%lang/<forward-slash-path>`.
pub fn normalize_blk_lang_entry(entry: &str) -> String {
    let trimmed = entry.trim().replace('\\', "/");
    let stripped = trimmed
        .strip_prefix("%lang/")
        .or_else(|| trimmed.strip_prefix("lang/"))
        .unwrap_or(&trimmed)
        .trim_start_matches('/');
    format!("%lang/{stripped}")
}

/// Strips `%lang/` prefix from a `localization.blk` file entry.
pub fn strip_lang_prefix(entry: &str) -> Option<&str> {
    entry.trim().strip_prefix("%lang/")
}

/// Validates that a relative path under `lang/` has no `..` traversal or absolute prefix.
pub fn validate_lang_relative_entry(rel: &str) -> Result<(), LocError> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains(':') {
        return Err(LocError::UnsafePath(rel.to_string()));
    }
    for seg in rel.split(['/', '\\']) {
        if seg == ".." {
            return Err(LocError::UnsafePath(rel.to_string()));
        }
    }
    Ok(())
}

/// Finds the byte range `(body_start, body_end, body_slice)` inside `<block_name>{ ... }`
/// at top-level depth (ignoring comments and quoted strings).
fn find_named_block<'a>(content: &'a str, block_name: &str) -> Option<(usize, usize, &'a str)> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;

    while i < len {
        // Skip line comments `// ...`
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Skip block comments `/* ... */`
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Skip quoted strings
        if bytes[i] == b'"' {
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        if bytes[i] == b'{' {
            depth += 1;
            i += 1;
            continue;
        }
        if bytes[i] == b'}' {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }

        if depth == 0 && bytes[i..].starts_with(block_name.as_bytes()) {
            let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let after_name = i + block_name.len();
            if prev_ok {
                let mut j = after_name;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < len && bytes[j] == b'{' {
                    let body_start = j + 1;
                    let mut inner_depth = 1usize;
                    let mut k = body_start;
                    while k < len && inner_depth > 0 {
                        if bytes[k] == b'"' {
                            k += 1;
                            while k < len {
                                if bytes[k] == b'\\' && k + 1 < len {
                                    k += 2;
                                    continue;
                                }
                                if bytes[k] == b'"' {
                                    k += 1;
                                    break;
                                }
                                k += 1;
                            }
                            continue;
                        }
                        if bytes[k] == b'{' {
                            inner_depth += 1;
                        } else if bytes[k] == b'}' {
                            inner_depth -= 1;
                            if inner_depth == 0 {
                                return Some((body_start, k, &content[body_start..k]));
                            }
                        }
                        k += 1;
                    }
                    return None;
                }
            }
        }
        i += 1;
    }

    None
}

fn extract_file_entries(body: &str) -> Vec<String> {
    let mut entries = Vec::new();
    for line in body.lines() {
        if let Some(val) = parse_file_t_line(line.trim()) {
            entries.push(val.to_string());
        }
    }
    entries
}

fn parse_file_t_line(trimmed: &str) -> Option<&str> {
    if trimmed.starts_with("//") {
        return None;
    }
    let rest = trimmed.strip_prefix("file:t")?.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn diagnose_tables_reports_healthy_when_consistent_and_files_exist() {
        let dir = TempDir::new().unwrap();
        let lang = dir.path();
        fs::create_dir_all(lang.join("custom_pack")).unwrap();
        fs::write(
            lang.join("menu.csv"),
            "<ID|readonly|noverify>;<Chinese>\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("units.csv"),
            "<ID|readonly|noverify>;<Chinese>\r\n",
        )
        .unwrap();
        fs::write(
            lang.join("custom_pack/mod_units.csv"),
            "<ID|readonly|noverify>;<Chinese>\r\n",
        )
        .unwrap();

        let blk_text = "locTable{\r\n\
                          file:t=\"%lang/menu.csv\"\r\n\
                          file:t=\"%lang/units.csv\"\r\n\
                          file:t=\"%lang/custom_pack/mod_units.csv\"\r\n\
                        }\r\n\
                        locTableFull{\r\n\
                          file:t=\"%lang/units.csv\"\r\n\
                          file:t=\"%lang/custom_pack/mod_units.csv\"\r\n\
                        }\r\n";
        let blk = LocalizationBlk::parse(blk_text).unwrap();
        let diag = blk.diagnose_tables(lang);
        assert!(
            diag.is_healthy(),
            "expected healthy diagnostics, got {diag:?}"
        );
        assert!(diag.has_loc_table_full);
        assert_eq!(diag.loc_table_count, 3);
        assert_eq!(diag.loc_table_full_count, 2);
        assert!(diag.missing_official_csvs.is_empty());
    }

    #[test]
    fn diagnose_tables_detects_missing_custom_csvs_mismatches_duplicates_and_unsafe_paths() {
        let dir = TempDir::new().unwrap();
        let lang = dir.path();
        fs::write(
            lang.join("menu.csv"),
            "<ID|readonly|noverify>;<Chinese>\r\n",
        )
        .unwrap();

        let blk_text = "locTable{\r\n\
                          file:t=\"%lang/menu.csv\"\r\n\
                          file:t=\"%lang/menu.csv\"\r\n\
                          file:t=\"%lang/custom/missing_a.csv\"\r\n\
                          file:t=\"%lang/../escape.csv\"\r\n\
                        }\r\n\
                        locTableFull{\r\n\
                          file:t=\"%lang/custom/only_full.csv\"\r\n\
                          file:t=\"%lang/custom/only_full.csv\"\r\n\
                        }\r\n";
        let blk = LocalizationBlk::parse(blk_text).unwrap();
        let diag = blk.diagnose_tables(lang);
        assert!(!diag.is_healthy());
        assert_eq!(
            diag.missing_custom_csvs,
            vec!["custom/missing_a.csv", "custom/only_full.csv"]
        );
        assert_eq!(
            diag.only_in_loc_table_full,
            vec!["%lang/custom/only_full.csv", "%lang/custom/only_full.csv"]
        );
        assert_eq!(
            diag.custom_missing_from_loc_table_full,
            vec!["custom/missing_a.csv", "../escape.csv"]
        );
        assert_eq!(diag.duplicate_loc_table_entries, vec!["%lang/menu.csv"]);
        assert_eq!(
            diag.duplicate_loc_table_full_entries,
            vec!["%lang/custom/only_full.csv"]
        );
        assert_eq!(diag.unsafe_entries, vec!["%lang/../escape.csv"]);
    }
}
