use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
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

    Ok(HangarDetails {
        entry_blk: hangar.entry_blk.clone(),
        mission_blk: hangar.mission_blk.clone(),
        has_custom_content: hangar.has_custom_content || !my_content.is_empty(),
        files,
        content_overlaps,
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
    Ok(MissionDetails {
        mission_blks: mission.mission_blks.clone(),
        has_loc_csv: mission.has_loc_csv,
        has_custom_content: mission.has_custom_content || has_content,
        files,
        content_overlaps,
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
