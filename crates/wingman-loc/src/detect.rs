use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_config::LocParadigm;

use crate::LocError;
use crate::blk::{LocalizationBlk, is_official_lang_csv_name};
use crate::csv::CsvTable;

/// Real metadata extracted from a NaoFu WT Hub `pack.json` file (Paradigm D, e.g. `#9603`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PackJsonMetadata {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub purpose: Option<String>,
    #[serde(default, rename = "type")]
    pub pack_type: Option<String>,
    #[serde(default)]
    pub rating: Vec<String>,
}

/// Classification of an individual CSV file discovered inside a mod package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvClassification {
    /// Standard official War Thunder `lang/*.csv` file (e.g. `menu.csv`, `units.csv`).
    OfficialLangCsv(String),
    /// Modular overlay CSV referenced by or co-located with `localization.blk`.
    ModularOverlayCsv { inferred_target: String },
    /// Non-standard / community variant CSV (e.g. `units战局无绰号.csv`).
    CustomVariantCsv { inferred_target: String },
    /// Mission or test-drive localization CSV (`usr_*.csv`, keys starting with `missions/`, `campaigns/`, `chapters/`).
    MissionOrTestDrive,
}

/// Metadata for a candidate localization CSV file discovered during inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocCsvCandidate {
    pub path: PathBuf,
    pub file_name: String,
    pub inferred_target: String,
    pub languages: Vec<String>,
    pub entry_count: usize,
    pub is_official_name: bool,
}

/// Structured result of inspecting an extracted localization package directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedLocPack {
    /// Detected community packaging paradigm (A / B / C / D).
    pub paradigm: LocParadigm,
    /// Effective root directory containing the localization payload (unwrapped past wrapper folders).
    pub root_dir: PathBuf,
    /// Path to `localization.blk` if present (Paradigm A).
    pub localization_blk: Option<PathBuf>,
    /// Modular CSV files referenced by `localization.blk` (`(relative_lang_path, disk_path)`).
    pub modular_csv_files: Vec<(String, PathBuf)>,
    /// Additional modular CSV files present in the same folder(s) on disk but not listed in `localization.blk`.
    pub unreferenced_modular_csvs: Vec<(String, PathBuf)>,
    /// Additional Paradigm A `localization.blk` variants discovered in sibling subdirectories
    /// (e.g. Simplified vs Traditional Chinese variants in one archive).
    pub extra_modular_blks: Vec<(PathBuf, Vec<(String, PathBuf)>)>,
    /// Candidate localization CSVs (Paradigms B, C, D).
    pub csv_candidates: Vec<LocCsvCandidate>,
    /// Multi-variant groups where 2+ non-standard CSVs target the same inferred domain (Paradigm C).
    pub multi_variant_groups: BTreeMap<String, Vec<LocCsvCandidate>>,
    /// Real metadata parsed from `pack.json` if present (Paradigm D).
    pub pack_json: Option<PackJsonMetadata>,
    /// Mission/testdrive CSVs (`usr_*.csv`) intentionally skipped.
    pub skipped_mission_csvs: Vec<PathBuf>,
}

/// Returns `true` when `table` looks like a valid War Thunder localization CSV
/// (at least one recognized language column and at least one non-empty key row).
#[must_use]
pub fn is_valid_wt_loc_csv(table: &CsvTable) -> bool {
    let lang_cols = table.language_columns();
    if lang_cols.is_empty() {
        return false;
    }
    let lang_indices: Vec<usize> = lang_cols.into_iter().map(|(i, _)| i).collect();
    table.rows.iter().any(|row| {
        let key = row.key().trim();
        !key.is_empty() && !row.is_blank_or_divider(&lang_indices)
    })
}

/// Returns `true` if `file_name` and `table` represent a user mission or test-drive CSV
/// (`usr_*.csv`, or non-official CSV whose keys start predominantly with `missions/`,
/// `campaigns/`, or `chapters/`).
pub fn is_mission_or_testdrive_csv(file_name: &str, table: &CsvTable) -> bool {
    let lower_name = file_name.to_ascii_lowercase();
    if lower_name.starts_with("usr_") && lower_name.ends_with(".csv") {
        return true;
    }
    if is_official_lang_csv_name(file_name) {
        return false;
    }

    let mut total_keys = 0usize;
    let mut mission_keys = 0usize;
    for row in &table.rows {
        let key = row.key().trim();
        if key.is_empty() || (key.starts_with('<') && key.ends_with('>')) {
            continue;
        }
        total_keys += 1;
        let lower_key = key.to_ascii_lowercase();
        if lower_key.starts_with("missions/")
            || lower_key.starts_with("campaigns/")
            || lower_key.starts_with("chapters/")
        {
            mission_keys += 1;
        }
        if total_keys >= 200 {
            break;
        }
    }

    total_keys > 0 && mission_keys * 2 >= total_keys
}

/// Classifies a single CSV file and infers its target official domain.
pub fn classify_csv(file_name: &str, table: &CsvTable) -> CsvClassification {
    if is_mission_or_testdrive_csv(file_name, table) {
        return CsvClassification::MissionOrTestDrive;
    }
    if is_official_lang_csv_name(file_name) {
        return CsvClassification::OfficialLangCsv(file_name.to_string());
    }
    let inferred = infer_target_csv_domain(file_name, table);
    CsvClassification::CustomVariantCsv {
        inferred_target: inferred,
    }
}

/// Infers the target official War Thunder CSV domain (e.g. `units.csv`, `menu.csv`,
/// `units_weaponry.csv`) from filename hints and actual localization key patterns.
pub fn infer_target_csv_domain(file_name: &str, table: &CsvTable) -> String {
    if is_official_lang_csv_name(file_name) {
        return file_name.to_string();
    }

    // 1. Check exact key pattern signatures (strongest signal for non-standard filenames like `#8640`).
    let mut scores: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut sampled = 0usize;

    for row in &table.rows {
        let key = row.key().trim();
        if key.is_empty() || (key.starts_with('<') && key.ends_with('>')) {
            continue;
        }
        sampled += 1;

        if key.ends_with("_shop")
            || key.ends_with("_0")
            || key.ends_with("_1")
            || key.ends_with("_2")
            || key.starts_with("ships/")
            || key.starts_with("infantry/")
        {
            *scores.entry("units.csv").or_default() += 2;
        } else if key.starts_with("weapons/") || key.contains("_ammo") {
            *scores.entry("units_weaponry.csv").or_default() += 2;
        } else if key.starts_with("modification/") {
            *scores.entry("units_modifications.csv").or_default() += 2;
        } else if key.starts_with("mainmenu/")
            || key.starts_with("hud/")
            || key.starts_with("guiHints/")
            || key.starts_with("multiplayer/")
            || key == "window_header"
            || key == "demo"
        {
            *scores.entry("menu.csv").or_default() += 2;
        } else if key.starts_with("controls/") || key.starts_with("hotkeys/") {
            *scores.entry("controls.csv").or_default() += 2;
        } else if key.starts_with("attachables/") || key.starts_with("attachable/") {
            *scores.entry("unlocks_attachables.csv").or_default() += 2;
        } else if key.starts_with("location/") || key.starts_with("locations/") {
            *scores.entry("missions_locations.csv").or_default() += 2;
        } else if key.starts_with("decals/") || key.starts_with("decal/") {
            *scores.entry("unlocks_decals.csv").or_default() += 2;
        } else if key.starts_with("streaks/") || key.starts_with("streak/") {
            *scores.entry("unlocks_streaks.csv").or_default() += 2;
        } else if key.starts_with("encyclopedia/") {
            *scores.entry("encyclopedia.csv").or_default() += 2;
        } else if key.starts_with("charServer/") || key.starts_with("award/") {
            *scores.entry("menu.csv").or_default() += 2;
        } else if key.starts_with("country_") {
            *scores.entry("menu.csv").or_default() += 1;
        }

        if sampled >= 300 {
            break;
        }
    }

    // 2. Add filename suffix/substring hints (handles modular naming like NewZh_units_weaponry.csv,
    //    cnmod_units.csv, units战局无绰号.csv).
    let lower_stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name)
        .to_ascii_lowercase();

    let filename_hints: &[(&str, &str)] = &[
        ("units_modifications", "units_modifications.csv"),
        ("units_weaponry", "units_weaponry.csv"),
        ("unlocks_attachables", "unlocks_attachables.csv"),
        ("unlocks_achievements", "unlocks_achievements.csv"),
        ("unlocks_decals", "unlocks_decals.csv"),
        ("unlocks_skins", "unlocks_skins.csv"),
        ("menu_options", "menu_options.csv"),
        ("menu_chat", "menu_chat.csv"),
        ("missions_locations", "missions_locations.csv"),
        ("locations", "missions_locations.csv"),
        ("controls", "controls.csv"),
        ("units", "units.csv"),
        ("menu", "menu.csv"),
        ("shop", "shop.csv"),
        ("ui", "ui.csv"),
    ];

    for &(needle, target) in filename_hints {
        if lower_stem.contains(needle) {
            *scores.entry(target).or_default() += 25;
            break;
        }
    }

    scores
        .into_iter()
        .max_by_key(|&(_, score)| score)
        .map(|(domain, _)| domain.to_string())
        .unwrap_or_else(|| file_name.to_string())
}

/// Inspects an extracted directory and detects which of the 4 real War Thunder localization
/// paradigms it follows:
/// - **Paradigm A (`ModularBlkOverlay`)**: `localization.blk` referencing custom modular CSVs
/// - **Paradigm B (`FullCsvReplacement`)**: Full official `lang/*.csv` replacement(s)
/// - **Paradigm C (`MultiVariantCsv`)**: Multiple candidate non-standard CSV variants targeting the same domain
/// - **Paradigm D (`PackJsonBundle`)**: NaoFu WT Hub `pack.json` + CSV bundle
pub fn inspect_loc_directory(root: &Path) -> Result<DetectedLocPack, LocError> {
    if !root.exists() {
        return Err(LocError::NoLocalizationFiles(root.to_path_buf()));
    }

    let mut all_files = Vec::new();
    collect_files_recursive(root, &mut all_files)?;

    // Check for Paradigm D (`pack.json`) first.
    let pack_json_path = all_files.iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("pack.json"))
    });

    // Check for Paradigm A (`localization.blk`) — collect ALL matching files so sibling variants
    // (e.g. Simplified vs Traditional Chinese) are preserved instead of silently dropped.
    let blk_paths: Vec<&PathBuf> = all_files
        .iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("localization.blk"))
        })
        .collect();

    if !blk_paths.is_empty() {
        struct ParsedModularBlk {
            blk_file: PathBuf,
            blk_dir: PathBuf,
            modular_csv_files: Vec<(String, PathBuf)>,
            unreferenced_modular_csvs: Vec<(String, PathBuf)>,
        }
        let mut valid_blks: Vec<ParsedModularBlk> = Vec::new();

        for blk_file in blk_paths {
            let Ok(blk) = LocalizationBlk::parse_file(blk_file) else {
                continue;
            };
            let custom_entries = blk.custom_overlay_entries();
            if custom_entries.is_empty() {
                continue;
            }
            let blk_dir = blk_file.parent().unwrap_or(root).to_path_buf();
            let mut modular_csv_files = Vec::new();
            let mut referenced_lower: BTreeSet<String> = BTreeSet::new();
            let mut custom_subdirs: BTreeSet<String> = BTreeSet::new();

            for rel in &custom_entries {
                let disk_path = blk_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                if disk_path.is_file() {
                    modular_csv_files.push((rel.clone(), disk_path));
                    referenced_lower.insert(rel.to_ascii_lowercase());
                }
                if let Some((subdir, _)) = rel.split_once('/') {
                    custom_subdirs.insert(subdir.to_ascii_lowercase());
                }
            }

            if modular_csv_files.is_empty() {
                continue;
            }

            // Detect extra CSVs placed inside the custom modular subdirs (e.g. `cnmod_armour_class.csv` in #8730).
            let mut unreferenced_modular_csvs = Vec::new();
            for path in &all_files {
                if !is_csv_path(path) {
                    continue;
                }
                if let Ok(rel_path) = path.strip_prefix(&blk_dir) {
                    let rel_str = path_to_forward_slashes(rel_path);
                    let in_custom_subdir = rel_str
                        .split_once('/')
                        .is_some_and(|(sub, _)| custom_subdirs.contains(&sub.to_ascii_lowercase()));
                    if in_custom_subdir && !referenced_lower.contains(&rel_str.to_ascii_lowercase())
                    {
                        unreferenced_modular_csvs.push((rel_str, path.clone()));
                    }
                }
            }

            valid_blks.push(ParsedModularBlk {
                blk_file: blk_file.clone(),
                blk_dir,
                modular_csv_files,
                unreferenced_modular_csvs,
            });
        }

        if !valid_blks.is_empty() {
            let first = valid_blks.remove(0);
            let extra_modular_blks: Vec<(PathBuf, Vec<(String, PathBuf)>)> = valid_blks
                .into_iter()
                .map(|entry| (entry.blk_file, entry.modular_csv_files))
                .collect();
            return Ok(DetectedLocPack {
                paradigm: LocParadigm::ModularBlkOverlay,
                root_dir: first.blk_dir,
                localization_blk: Some(first.blk_file),
                modular_csv_files: first.modular_csv_files,
                unreferenced_modular_csvs: first.unreferenced_modular_csvs,
                extra_modular_blks,
                csv_candidates: Vec::new(),
                multi_variant_groups: BTreeMap::new(),
                pack_json: None,
                skipped_mission_csvs: Vec::new(),
            });
        }
    }

    // Parse pack.json if present (Paradigm D).
    let pack_json = if let Some(pj_path) = pack_json_path {
        let raw = fs::read(pj_path).map_err(|e| LocError::io(pj_path, e))?;
        let parsed: PackJsonMetadata =
            serde_json::from_slice(&raw).map_err(|e| LocError::Json {
                path: pj_path.clone(),
                source: e,
            })?;
        Some((pj_path.parent().unwrap_or(root).to_path_buf(), parsed))
    } else {
        None
    };

    // Inspect all CSV files.
    let mut csv_candidates = Vec::new();
    let mut skipped_mission_csvs = Vec::new();

    for path in &all_files {
        if !is_csv_path(path) {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let Ok(table) = CsvTable::parse_file(path) else {
            continue;
        };

        if is_mission_or_testdrive_csv(&file_name, &table) {
            skipped_mission_csvs.push(path.clone());
            continue;
        }
        if !is_valid_wt_loc_csv(&table) {
            continue;
        }

        let lang_cols = table.language_columns();
        let lang_indices: Vec<usize> = lang_cols.iter().map(|(i, _)| *i).collect();
        let languages: Vec<String> = lang_cols.into_iter().map(|(_, n)| n).collect();
        let entry_count = table
            .rows
            .iter()
            .filter(|r| !r.is_blank_or_divider(&lang_indices))
            .count();
        let is_official_name = is_official_lang_csv_name(&file_name);
        let inferred_target = infer_target_csv_domain(&file_name, &table);

        csv_candidates.push(LocCsvCandidate {
            path: path.clone(),
            file_name,
            inferred_target,
            languages,
            entry_count,
            is_official_name,
        });
    }

    if csv_candidates.is_empty() {
        if !skipped_mission_csvs.is_empty() {
            return Err(LocError::OnlyMissionCsvsFound {
                count: skipped_mission_csvs.len(),
            });
        }
        return Err(LocError::NoLocalizationFiles(root.to_path_buf()));
    }

    // Paradigm D: NaoFu WT Hub pack.json + CSV bundle
    if let Some((pj_root, metadata)) = pack_json {
        return Ok(DetectedLocPack {
            paradigm: LocParadigm::PackJsonBundle,
            root_dir: pj_root,
            localization_blk: None,
            modular_csv_files: Vec::new(),
            unreferenced_modular_csvs: Vec::new(),
            extra_modular_blks: Vec::new(),
            csv_candidates,
            multi_variant_groups: BTreeMap::new(),
            pack_json: Some(metadata),
            skipped_mission_csvs,
        });
    }

    // Group non-official CSVs by inferred target domain to detect Paradigm C (multi-variant CSVs).
    let mut by_domain: BTreeMap<String, Vec<LocCsvCandidate>> = BTreeMap::new();
    for cand in &csv_candidates {
        if !cand.is_official_name {
            by_domain
                .entry(cand.inferred_target.clone())
                .or_default()
                .push(cand.clone());
        }
    }
    let multi_variant_groups: BTreeMap<String, Vec<LocCsvCandidate>> = by_domain
        .into_iter()
        .filter(|(_, group)| group.len() > 1)
        .collect();

    let effective_root = csv_candidates
        .first()
        .and_then(|c| c.path.parent())
        .unwrap_or(root)
        .to_path_buf();

    let paradigm =
        if !multi_variant_groups.is_empty() || csv_candidates.iter().all(|c| !c.is_official_name) {
            LocParadigm::MultiVariantCsv
        } else {
            LocParadigm::FullCsvReplacement
        };

    Ok(DetectedLocPack {
        paradigm,
        root_dir: effective_root,
        localization_blk: None,
        modular_csv_files: Vec::new(),
        unreferenced_modular_csvs: Vec::new(),
        extra_modular_blks: Vec::new(),
        csv_candidates,
        multi_variant_groups,
        pack_json: None,
        skipped_mission_csvs,
    })
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), LocError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| LocError::io(dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_files_recursive(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn is_csv_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
}

fn path_to_forward_slashes(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}
