use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{BlkDocument, BlkItem, BlkKind, classify_blk_bytes, decode_blk_bytes, parse_blk};
use wingman_config::{HangarRecord, MissionRecord, ModKind};

use crate::error::ModsError;

/// Parses the `(major, minor)` pair from a War Thunder client version string (e.g. `"2.63.0.21"`
/// -> `Some((2, 63))`, `"v2.65.1"` -> `Some((2, 65))`).
#[must_use]
pub fn major_minor_version(raw: &str) -> Option<(u32, u32)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let mut parts = trimmed.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Returns `true` when `current_game_version` has advanced to a newer War Thunder major.minor
/// release than `verified_game_version`, signaling that FMOD `.bank` mods should be checked.
#[must_use]
pub fn is_sound_version_stale(verified: Option<&str>, current: Option<&str>) -> bool {
    let (Some(v), Some(c)) = (verified, current) else {
        return false;
    };
    match (major_minor_version(v), major_minor_version(c)) {
        (Some(v_mm), Some(c_mm)) => c_mm > v_mm,
        _ => false,
    }
}

/// Overlapping `content/` (or mission) file deployed by another enabled Hangar or Mission mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentOverlap {
    /// Relative path under `<WT_ROOT>` that overlaps (e.g. `content/pkg_local/levels/foo.bin`).
    pub relative_path: String,
    /// Library ID of the other enabled mod writing the same path.
    pub other_mod_id: String,
    /// Display name of the other enabled mod.
    pub other_display_name: String,
    /// Category of the other enabled mod (`Hangar` or `Mission`).
    pub other_kind: ModKind,
}

/// Authoritative on-disk inspection snapshot of a managed [`HangarRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HangarDetails {
    pub entry_blk: String,
    pub mission_blk: Option<String>,
    pub has_custom_content: bool,
    /// Sorted relative payload paths inside the hangar library folder.
    pub files: Vec<String>,
    /// Overlapping `content/` files shared with currently enabled missions.
    pub content_overlaps: Vec<ContentOverlap>,
    /// Referenced `level:t=...` extracted from the entry `.blk`, if present.
    #[serde(default)]
    pub level: Option<String>,
    /// Referenced `customLevelMap:t=...` extracted from the entry `.blk`, if present.
    #[serde(default)]
    pub custom_level_map: Option<String>,
    /// Missing referenced assets (`hangarMission`, custom `content/pkg_local/` `level`, or
    /// `customLevelMap`) not found inside `hangar.stored_path`.
    #[serde(default)]
    pub missing_assets: Vec<String>,
}

/// Authoritative on-disk inspection snapshot of a managed [`MissionRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionDetails {
    pub mission_blks: Vec<String>,
    pub has_loc_csv: bool,
    pub has_custom_content: bool,
    /// Sorted relative payload paths inside the mission library folder.
    pub files: Vec<String>,
    /// Overlapping `content/` or `UserMissions/` files shared with other enabled mods.
    pub content_overlaps: Vec<ContentOverlap>,
    /// Mission type extracted from the primary mission `.blk`, if present.
    #[serde(default)]
    pub mission_type: Option<String>,
    /// Mission level extracted from the primary mission `.blk`, if present.
    #[serde(default)]
    pub level: Option<String>,
    /// Localized mission title extracted from a companion `usr_*.csv`, if present.
    #[serde(default)]
    pub localized_title: Option<String>,
    /// Player unit class (`unit_class:t=...`) extracted from the primary mission `.blk`, if present.
    #[serde(default)]
    pub player_unit_class: Option<String>,
    /// Missing referenced `content/` or imported sub-`.blk` assets not found inside
    /// `mission.stored_path`.
    #[serde(default)]
    pub missing_assets: Vec<String>,
}

/// Inspects a managed [`HangarRecord`] on disk and detects any `content/` file overlaps against
/// `enabled_missions`.
pub fn inspect_hangar_record(
    hangar: &HangarRecord,
    enabled_missions: &[&MissionRecord],
) -> Result<HangarDetails, ModsError> {
    let files = collect_relative_files(&hangar.stored_path)?;
    let my_content: BTreeSet<String> = files
        .iter()
        .filter(|f| is_content_rel_path(f))
        .map(|f| f.to_ascii_lowercase())
        .collect();

    let mut content_overlaps = Vec::new();
    if !my_content.is_empty() {
        for mission in enabled_missions {
            let Ok(other_files) = collect_relative_files(&mission.stored_path) else {
                continue;
            };
            for f in other_files {
                if is_content_rel_path(&f) && my_content.contains(&f.to_ascii_lowercase()) {
                    content_overlaps.push(ContentOverlap {
                        relative_path: f,
                        other_mod_id: mission.id.clone(),
                        other_display_name: mission.display_name.clone(),
                        other_kind: ModKind::Mission,
                    });
                }
            }
        }
    }
    content_overlaps.sort_by(|a, b| {
        a.relative_path
            .cmp(&b.relative_path)
            .then_with(|| a.other_mod_id.cmp(&b.other_mod_id))
    });

    let files_lower: BTreeSet<String> = files.iter().map(|f| f.to_ascii_lowercase()).collect();
    let mut level = None;
    let mut custom_level_map = None;
    let mut mission_blk = hangar.mission_blk.clone();
    let mut missing_set: BTreeSet<String> = BTreeSet::new();

    let entry_norm = normalize_rel_ref(&hangar.entry_blk);
    let entry_path = hangar
        .stored_path
        .join(entry_norm.replace('/', std::path::MAIN_SEPARATOR_STR));
    if entry_path.is_file() {
        if let Ok(bytes) = fs::read(&entry_path)
            && let BlkKind::Hangar(info) = classify_blk_bytes(&bytes, Some(&hangar.entry_blk))
        {
            if let Some(ref hm) = info.hangar_mission {
                if mission_blk.is_none() {
                    mission_blk = Some(hm.clone());
                }
                let hm_norm = normalize_rel_ref(hm);
                if !hm_norm.is_empty() && !files_lower.contains(&hm_norm.to_ascii_lowercase()) {
                    missing_set.insert(hm_norm);
                }
            }
            if let Some(ref lvl) = info.level {
                let lvl_norm = normalize_rel_ref(lvl);
                if lvl_norm
                    .to_ascii_lowercase()
                    .starts_with("content/pkg_local/")
                    && !files_lower.contains(&lvl_norm.to_ascii_lowercase())
                {
                    missing_set.insert(lvl_norm);
                }
            }
            if let Some(ref map_ref) = info.custom_level_map {
                let map_norm = normalize_rel_ref(map_ref.trim_end_matches('*'));
                if !map_norm.is_empty() && !files_lower.contains(&map_norm.to_ascii_lowercase()) {
                    missing_set.insert(map_norm);
                }
            }
            level = info.level;
            custom_level_map = info.custom_level_map;
        }
    } else if !entry_norm.is_empty() {
        missing_set.insert(entry_norm);
    }

    Ok(HangarDetails {
        entry_blk: hangar.entry_blk.clone(),
        mission_blk,
        has_custom_content: hangar.has_custom_content || !my_content.is_empty(),
        files,
        content_overlaps,
        level,
        custom_level_map,
        missing_assets: missing_set.into_iter().collect(),
    })
}

/// Inspects a managed [`MissionRecord`] on disk and detects any `UserMissions/` or `content/`
/// file overlaps against `enabled_hangar` and `other_enabled_missions`.
pub fn inspect_mission_record(
    mission: &MissionRecord,
    enabled_hangar: Option<&HangarRecord>,
    other_enabled_missions: &[&MissionRecord],
) -> Result<MissionDetails, ModsError> {
    let files = collect_relative_files(&mission.stored_path)?;
    let my_deployed: BTreeSet<String> = files
        .iter()
        .map(|f| mission_deployed_rel(f).to_ascii_lowercase())
        .collect();

    let mut content_overlaps = Vec::new();

    if let Some(hangar) = enabled_hangar
        && let Ok(hangar_files) = collect_relative_files(&hangar.stored_path)
    {
        for f in hangar_files {
            if is_content_rel_path(&f) && my_deployed.contains(&f.to_ascii_lowercase()) {
                content_overlaps.push(ContentOverlap {
                    relative_path: f,
                    other_mod_id: hangar.id.clone(),
                    other_display_name: hangar.display_name.clone(),
                    other_kind: ModKind::Hangar,
                });
            }
        }
    }

    for other in other_enabled_missions {
        if other.id == mission.id {
            continue;
        }
        let Ok(other_files) = collect_relative_files(&other.stored_path) else {
            continue;
        };
        for f in other_files {
            let dep = mission_deployed_rel(&f);
            if my_deployed.contains(&dep.to_ascii_lowercase()) {
                content_overlaps.push(ContentOverlap {
                    relative_path: dep,
                    other_mod_id: other.id.clone(),
                    other_display_name: other.display_name.clone(),
                    other_kind: ModKind::Mission,
                });
            }
        }
    }

    content_overlaps.sort_by(|a, b| {
        a.relative_path
            .cmp(&b.relative_path)
            .then_with(|| a.other_mod_id.cmp(&b.other_mod_id))
    });

    let has_content = files.iter().any(|f| is_content_rel_path(f));
    let files_lower: BTreeSet<String> = files.iter().map(|f| f.to_ascii_lowercase()).collect();

    let primary_blk = mission
        .mission_blks
        .first()
        .map(String::as_str)
        .or_else(|| {
            files
                .iter()
                .find(|f| f.to_ascii_lowercase().ends_with(".blk"))
                .map(String::as_str)
        });

    let mut mission_type = None;
    let mut level = None;
    let mut player_unit_class = None;
    let mut mission_name_hint: Option<String> = None;
    let mut mission_loc_name_hint: Option<String> = None;
    let mut missing_set: BTreeSet<String> = BTreeSet::new();

    if let Some(primary) = primary_blk {
        let primary_norm = normalize_rel_ref(primary);
        let primary_parent = primary_norm
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .unwrap_or("");
        let primary_path = mission
            .stored_path
            .join(primary_norm.replace('/', std::path::MAIN_SEPARATOR_STR));
        if primary_path.is_file()
            && let Ok(bytes) = fs::read(&primary_path)
        {
            if let BlkKind::Mission(info) = classify_blk_bytes(&bytes, Some(primary)) {
                mission_type = info.mission_type;
                level = info.level;
                player_unit_class = info.player_unit_class;
                if info.loc_name.is_some() {
                    mission_loc_name_hint = info.loc_name;
                }
                check_mission_imports(
                    &info.imports,
                    primary_parent,
                    &files_lower,
                    &mut missing_set,
                );
            }
            if let Ok(decoded) = decode_blk_bytes(&bytes)
                && let Ok(doc) = parse_blk(&decoded.text)
            {
                if let Some(mblock) = doc
                    .get_block_ci("mission_settings")
                    .and_then(|ms| ms.get_block_ci("mission"))
                {
                    mission_name_hint = mblock
                        .get_property_ci("name")
                        .and_then(|p| p.value.as_str())
                        .map(str::to_owned);
                    if mission_loc_name_hint.is_none() {
                        mission_loc_name_hint = mblock
                            .get_property_ci("locName")
                            .and_then(|p| p.value.as_str())
                            .map(str::to_owned);
                    }
                }
                let mut referenced_content = BTreeSet::new();
                collect_content_refs_in_doc(&doc, &mut referenced_content);
                for asset_ref in referenced_content {
                    if !files_lower.contains(&asset_ref.to_ascii_lowercase()) {
                        missing_set.insert(asset_ref);
                    }
                }
            }
        }
    }

    // Also validate `content/` references and sub-`.blk` imports across any additional mission `.blk` files.
    for blk_rel in mission.mission_blks.iter().skip(1) {
        let norm = normalize_rel_ref(blk_rel);
        let blk_parent = norm.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        let path = mission
            .stored_path
            .join(norm.replace('/', std::path::MAIN_SEPARATOR_STR));
        if path.is_file()
            && let Ok(bytes) = fs::read(&path)
        {
            if let BlkKind::Mission(info) = classify_blk_bytes(&bytes, Some(blk_rel)) {
                check_mission_imports(&info.imports, blk_parent, &files_lower, &mut missing_set);
            }
            if let Ok(decoded) = decode_blk_bytes(&bytes)
                && let Ok(doc) = parse_blk(&decoded.text)
            {
                let mut referenced_content = BTreeSet::new();
                collect_content_refs_in_doc(&doc, &mut referenced_content);
                for asset_ref in referenced_content {
                    if !files_lower.contains(&asset_ref.to_ascii_lowercase()) {
                        missing_set.insert(asset_ref);
                    }
                }
            }
        }
    }

    let localized_title = extract_mission_localized_title(
        &mission.stored_path,
        &files,
        mission_loc_name_hint.as_deref(),
        mission_name_hint.as_deref(),
    );

    Ok(MissionDetails {
        mission_blks: mission.mission_blks.clone(),
        has_loc_csv: mission.has_loc_csv || files.iter().any(|f| is_mission_usr_csv(f)),
        has_custom_content: mission.has_custom_content || has_content,
        files,
        content_overlaps,
        mission_type,
        level,
        localized_title,
        player_unit_class,
        missing_assets: missing_set.into_iter().collect(),
    })
}

fn is_content_rel_path(rel: &str) -> bool {
    rel.to_ascii_lowercase().starts_with("content/")
}

fn mission_deployed_rel(rel: &str) -> String {
    if is_content_rel_path(rel) {
        rel.to_owned()
    } else {
        format!("UserMissions/{rel}")
    }
}

fn collect_relative_files(root: &Path) -> Result<Vec<String>, ModsError> {
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut fulls = Vec::new();
    collect_files_recursive(root, &mut fulls)?;
    let mut out: Vec<String> = fulls
        .into_iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(root).ok()?;
            Some(
                rel.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/"),
            )
        })
        .collect();
    out.sort();
    Ok(out)
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ModsError> {
    for entry in fs::read_dir(dir).map_err(|e| ModsError::io(dir, e))? {
        let entry = entry.map_err(|e| ModsError::io(dir, e))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| ModsError::io(&path, e))?;
        if ft.is_dir() {
            collect_files_recursive(&path, out)?;
        } else if ft.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn normalize_rel_ref(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./").or_else(|| s.strip_prefix('/')) {
        s = rest.to_owned();
    }
    s
}

fn check_mission_imports(
    imports: &[String],
    parent_dir: &str,
    files_lower: &BTreeSet<String>,
    missing_set: &mut BTreeSet<String>,
) {
    for raw_imp in imports {
        let norm = normalize_rel_ref(raw_imp);
        if norm.is_empty() {
            continue;
        }
        let lower = norm.to_ascii_lowercase();
        // Skip built-in game assets that live inside War Thunder's official VROMFS/content.
        if lower.starts_with("content/base/")
            || lower.starts_with("gamedata/")
            || lower.starts_with("levels/")
        {
            continue;
        }
        let stripped_um = lower.strip_prefix("usermissions/");
        let rel_to_parent = if parent_dir.is_empty() {
            None
        } else {
            Some(format!("{}/{lower}", parent_dir.to_ascii_lowercase()))
        };
        let exists = files_lower.contains(&lower)
            || stripped_um.is_some_and(|s| files_lower.contains(s))
            || rel_to_parent
                .as_deref()
                .is_some_and(|p| files_lower.contains(p));
        if !exists {
            missing_set.insert(norm);
        }
    }
}

fn collect_content_refs_in_doc(doc: &BlkDocument, out: &mut BTreeSet<String>) {
    collect_content_refs_in_items(&doc.items, out);
}

fn collect_content_refs_in_items(items: &[BlkItem], out: &mut BTreeSet<String>) {
    for item in items {
        match item {
            BlkItem::Property(prop) => {
                if let Some(val) = prop.value.as_str() {
                    let norm = normalize_rel_ref(val);
                    let lower = norm.to_ascii_lowercase();
                    if lower.starts_with("content/") && !lower.starts_with("content/base/") {
                        out.insert(norm);
                    }
                }
            }
            BlkItem::Block(block) => {
                collect_content_refs_in_items(&block.items, out);
            }
        }
    }
}

fn is_mission_usr_csv(rel_path: &str) -> bool {
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let lower = base.to_ascii_lowercase();
    lower.starts_with("usr_") && lower.ends_with(".csv")
}

fn extract_mission_localized_title(
    stored_path: &Path,
    files: &[String],
    loc_name_hint: Option<&str>,
    mission_name_hint: Option<&str>,
) -> Option<String> {
    let mut csv_files: Vec<&String> = files.iter().filter(|f| is_mission_usr_csv(f)).collect();
    csv_files.sort();

    for rel in csv_files {
        let full = stored_path.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let Ok(raw) = fs::read_to_string(&full) else {
            continue;
        };
        if let Some(title) = parse_usr_csv_title(&raw, loc_name_hint, mission_name_hint) {
            return Some(title);
        }
    }
    None
}

fn parse_usr_csv_title(
    raw: &str,
    loc_name_hint: Option<&str>,
    mission_name_hint: Option<&str>,
) -> Option<String> {
    let content = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();

    for line in content.lines() {
        let trimmed_line = line.trim();
        if trimmed_line.is_empty() {
            continue;
        }
        let fields = parse_semicolon_csv_row(trimmed_line);
        let Some(first) = fields.first() else {
            continue;
        };
        let key = first.trim().to_owned();
        if key.is_empty()
            || key.eq_ignore_ascii_case("id")
            || key.to_ascii_lowercase().starts_with("<id")
        {
            continue;
        }
        let values: Vec<String> = fields.into_iter().skip(1).collect();
        rows.push((key, values));
    }

    if rows.is_empty() {
        return None;
    }

    let first_non_empty = |vals: &[String]| -> Option<String> {
        vals.iter()
            .map(|v| v.trim())
            .find(|v| !v.is_empty())
            .map(str::to_owned)
    };

    // 1. Exact match on `locName` hint from mission_settings.mission.
    if let Some(loc_hint) = loc_name_hint.map(str::trim).filter(|s| !s.is_empty()) {
        for (key, vals) in &rows {
            if key.eq_ignore_ascii_case(loc_hint)
                && let Some(title) = first_non_empty(vals)
            {
                return Some(title);
            }
        }
    }

    // 2. Match `missions/<name>/name` or `<name>` from mission_settings.mission.name.
    if let Some(name_hint) = mission_name_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let expected = format!("missions/{name_hint}/name");
        for (key, vals) in &rows {
            if (key.eq_ignore_ascii_case(&expected) || key.eq_ignore_ascii_case(name_hint))
                && let Some(title) = first_non_empty(vals)
            {
                return Some(title);
            }
        }
    }

    // 3. Match any `.../name` or `name` / `title` row.
    for (key, vals) in &rows {
        let lower = key.to_ascii_lowercase();
        if (lower.ends_with("/name") || lower == "name" || lower == "title")
            && let Some(title) = first_non_empty(vals)
        {
            return Some(title);
        }
    }

    // 4. Fallback to first row with a non-empty localized value.
    for (_, vals) in &rows {
        if let Some(title) = first_non_empty(vals) {
            return Some(title);
        }
    }

    None
}

fn parse_semicolon_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                current.push(ch);
            }
        } else {
            match ch {
                ';' => {
                    fields.push(std::mem::take(&mut current));
                }
                '"' if current.is_empty() => {
                    in_quotes = true;
                }
                _ => current.push(ch),
            }
        }
    }
    fields.push(current);
    fields
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_hangar_record(stored_path: PathBuf, entry_blk: &str) -> HangarRecord {
        HangarRecord {
            id: "hangar-test".to_owned(),
            display_name: "Test Hangar".to_owned(),
            stored_path,
            byte_size: 128,
            imported_at: 1,
            entry_blk: entry_blk.to_owned(),
            mission_blk: None,
            has_custom_content: false,
            file_count: 1,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: Vec::new(),
            source_url: None,
        }
    }

    fn sample_mission_record(stored_path: PathBuf, blks: Vec<String>) -> MissionRecord {
        MissionRecord {
            id: "mission-test".to_owned(),
            display_name: "Test Mission".to_owned(),
            stored_path,
            byte_size: 128,
            imported_at: 1,
            mission_blks: blks,
            has_loc_csv: false,
            has_custom_content: false,
            file_count: 1,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: Vec::new(),
            source_url: None,
        }
    }

    #[test]
    fn hangar_inspect_extracts_metadata_and_detects_missing_assets() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("hangar");
        fs::create_dir_all(&dir).unwrap();

        let entry_blk = r#"
level:t = "content/pkg_local/levels/my_hangar.bin"
hangarMission:t = "my_hangar_mission.blk"
customLevelMap:t = "content/pkg_local/levels/my_hangar_map.dds"
cameraPlanes:p2 = 0.1, 1000.0
"#;
        fs::write(dir.join("my_hangar.blk"), entry_blk).unwrap();

        let rec = sample_hangar_record(dir.clone(), "my_hangar.blk");
        let details = inspect_hangar_record(&rec, &[]).unwrap();

        assert_eq!(
            details.level.as_deref(),
            Some("content/pkg_local/levels/my_hangar.bin")
        );
        assert_eq!(
            details.custom_level_map.as_deref(),
            Some("content/pkg_local/levels/my_hangar_map.dds")
        );
        assert_eq!(
            details.mission_blk.as_deref(),
            Some("my_hangar_mission.blk")
        );
        assert_eq!(
            details.missing_assets,
            vec![
                "content/pkg_local/levels/my_hangar.bin".to_owned(),
                "content/pkg_local/levels/my_hangar_map.dds".to_owned(),
                "my_hangar_mission.blk".to_owned(),
            ]
        );

        // Now create all referenced assets and verify missing_assets becomes empty.
        fs::create_dir_all(dir.join("content/pkg_local/levels")).unwrap();
        fs::write(dir.join("my_hangar_mission.blk"), "mission_settings {}").unwrap();
        fs::write(dir.join("content/pkg_local/levels/my_hangar.bin"), b"BIN").unwrap();
        fs::write(
            dir.join("content/pkg_local/levels/my_hangar_map.dds"),
            b"DDS",
        )
        .unwrap();

        let details_ok = inspect_hangar_record(&rec, &[]).unwrap();
        assert!(details_ok.missing_assets.is_empty());
        assert!(details_ok.has_custom_content);
    }

    #[test]
    fn hangar_inspect_ignores_builtin_level_paths() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("hangar");
        fs::create_dir_all(&dir).unwrap();

        let entry_blk = r#"
level:t = "levels/hangar_field.bin"
cameraPlanes:p2 = 0.1, 1000.0
"#;
        fs::write(dir.join("vanilla_ref.blk"), entry_blk).unwrap();

        let rec = sample_hangar_record(dir, "vanilla_ref.blk");
        let details = inspect_hangar_record(&rec, &[]).unwrap();

        assert_eq!(details.level.as_deref(), Some("levels/hangar_field.bin"));
        assert!(details.missing_assets.is_empty());
    }

    #[test]
    fn mission_inspect_extracts_metadata_usr_csv_bom_title_and_missing_content() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("mission");
        fs::create_dir_all(&dir).unwrap();

        let mission_blk = r#"
selected_tag:t = ""
mission_settings {
  mission {
    type:t = "singleMission"
    level:t = "content/pkg_local/levels/custom_arena.bin"
    name:t = "arena_test"
    locName:t = "missions/arena_test/name"
  }
}
imports {
  import_record {
    file:t = "content/pkg_local/missions/shared_units.blk"
  }
}
units {}
"#;
        fs::write(dir.join("arena_test.blk"), mission_blk).unwrap();
        // Write UTF-8 BOM + semicolon-delimited CSV with quoted UTF-8 title.
        let csv_content = "\u{feff}\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\"missions/arena_test/desc\";\"Desc text\";\"描述\"\r\n\"missions/arena_test/name\";\"Custom Arena \"\"Alpha\"\"\";\"自定义竞技场\"\r\n";
        fs::write(dir.join("usr_arena_test.csv"), csv_content.as_bytes()).unwrap();

        let rec = sample_mission_record(dir.clone(), vec!["arena_test.blk".to_owned()]);
        let details = inspect_mission_record(&rec, None, &[]).unwrap();

        assert_eq!(details.mission_type.as_deref(), Some("singleMission"));
        assert_eq!(
            details.level.as_deref(),
            Some("content/pkg_local/levels/custom_arena.bin")
        );
        assert_eq!(
            details.localized_title.as_deref(),
            Some("Custom Arena \"Alpha\"")
        );
        assert!(details.has_loc_csv);
        assert_eq!(
            details.missing_assets,
            vec![
                "content/pkg_local/levels/custom_arena.bin".to_owned(),
                "content/pkg_local/missions/shared_units.blk".to_owned(),
            ]
        );

        // Provide the missing content files and re-inspect.
        fs::create_dir_all(dir.join("content/pkg_local/levels")).unwrap();
        fs::create_dir_all(dir.join("content/pkg_local/missions")).unwrap();
        fs::write(
            dir.join("content/pkg_local/levels/custom_arena.bin"),
            b"BIN",
        )
        .unwrap();
        fs::write(
            dir.join("content/pkg_local/missions/shared_units.blk"),
            b"units {}",
        )
        .unwrap();

        let details_ok = inspect_mission_record(&rec, None, &[]).unwrap();
        assert!(details_ok.missing_assets.is_empty());
        assert!(details_ok.has_custom_content);
    }
}
