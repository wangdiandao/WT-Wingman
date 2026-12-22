use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{
    BlkKind, SightGeometry, classify_blk_bytes, decode_blk_bytes, ensure_sight_match_exp_class,
    parse_sight_geometry_from_bytes,
};
use wingman_config::{
    ModLibrary, SightRecord, SightScope, atomic_write_raw, validate_relative_path,
};

use crate::error::ModsError;

/// Real on-disk layout and target metadata inspected from a managed [`SightRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightDetails {
    /// `true` when the sight directory contains author-defined `UserSights/<target>/`
    /// subdirectories deployed verbatim; `false` when it contains flat bare `.blk` files deployed
    /// according to [`SightRecord::scope`].
    pub has_subdir_layout: bool,
    /// Effective deployment target directories (either real subdirectories for structured packs or
    /// normalized targets from [`SightRecord::scope`] for bare sights).
    pub target_dirs: Vec<String>,
    /// Sorted relative `.blk` file paths inside the managed sight directory.
    pub blk_files: Vec<String>,
    /// Number of flat `.blk` files currently lacking an enabled `matchExpClass` entry. Always `0`
    /// for structured subdirectory packs.
    pub missing_match_exp_class_count: usize,
}

/// Summary returned after patching missing `matchExpClass` declarations on a bare sight package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightPatchReport {
    /// Number of `.blk` files modified in the managed sight library directory.
    pub patched_files: usize,
    /// Updated total byte size of the managed sight directory.
    pub total_bytes: u64,
}

/// Structured conflict record when 2+ enabled sight mods deploy the same `.blk` file into the
/// same `UserSights/<target_dir>/` directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightConflict {
    /// Target directory under `UserSights/` (e.g. `"all_tanks"` or `"ussr_t_80bvm"`).
    pub target_dir: String,
    /// Conflicting `.blk` relative filename inside `target_dir` (e.g. `"custom.blk"`).
    pub blk_name: String,
    /// Winning (highest-priority / earliest in `enabled_sight_ids`) sight mod ID.
    pub winner_mod_id: String,
    /// Display name of the winning sight mod.
    pub winner_display_name: String,
    /// Lower-priority sight mod IDs overridden at `(target_dir, blk_name)`.
    pub overridden_mod_ids: Vec<String>,
}

/// Computes deterministic `(target_dir, blk_name)` conflicts across `enabled_sight_ids`
/// (index `0` = highest priority, matching `plan_all_sights` precedence).
#[must_use]
pub fn compute_sight_conflicts(
    enabled_sight_ids: &[String],
    library: &ModLibrary,
) -> Vec<SightConflict> {
    struct SightSlot {
        target_dir: String,
        blk_name: String,
        winner_mod_id: String,
        winner_display_name: String,
        overridden_mod_ids: Vec<String>,
    }

    let lookup = library.lookup();
    let mut slots: BTreeMap<(String, String), SightSlot> = BTreeMap::new();

    for sight_id in enabled_sight_ids {
        let Some(sight) = lookup.get_sight(sight_id) else {
            continue;
        };
        let deployed_pairs = collect_sight_deployed_pairs(sight);
        let mut seen_in_mod: BTreeSet<(String, String)> = BTreeSet::new();

        for (target_dir, blk_name) in deployed_pairs {
            let key = (
                target_dir.to_ascii_lowercase(),
                blk_name.to_ascii_lowercase(),
            );
            if !seen_in_mod.insert(key.clone()) {
                continue;
            }
            if let Some(slot) = slots.get_mut(&key) {
                if slot.winner_mod_id != sight.id
                    && !slot.overridden_mod_ids.iter().any(|id| id == &sight.id)
                {
                    slot.overridden_mod_ids.push(sight.id.clone());
                }
            } else {
                slots.insert(
                    key,
                    SightSlot {
                        target_dir,
                        blk_name,
                        winner_mod_id: sight.id.clone(),
                        winner_display_name: sight.display_name.clone(),
                        overridden_mod_ids: Vec::new(),
                    },
                );
            }
        }
    }

    slots
        .into_values()
        .filter(|slot| !slot.overridden_mod_ids.is_empty())
        .map(|slot| SightConflict {
            target_dir: slot.target_dir,
            blk_name: slot.blk_name,
            winner_mod_id: slot.winner_mod_id,
            winner_display_name: slot.winner_display_name,
            overridden_mod_ids: slot.overridden_mod_ids,
        })
        .collect()
}

fn collect_sight_deployed_pairs(sight: &SightRecord) -> Vec<(String, String)> {
    let selected_filter: Option<BTreeSet<String>> = sight.selected_targets.as_ref().map(|vs| {
        vs.iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    });

    let mut pairs = Vec::new();

    if sight.stored_path.is_dir() {
        let mut blk_paths = Vec::new();
        if collect_blk_files(&sight.stored_path, &mut blk_paths).is_ok() {
            blk_paths.sort();
            let mut rel_parts: Vec<Vec<String>> = Vec::with_capacity(blk_paths.len());
            let mut has_subdir_layout = false;
            for full in &blk_paths {
                let Ok(rel) = full.strip_prefix(&sight.stored_path) else {
                    continue;
                };
                let parts: Vec<String> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                if parts.len() >= 2 {
                    has_subdir_layout = true;
                }
                if !parts.is_empty() {
                    rel_parts.push(parts);
                }
            }

            if has_subdir_layout {
                for parts in rel_parts {
                    if parts.len() >= 2 {
                        let target_dir = parts[0].clone();
                        if selected_filter.as_ref().is_some_and(|allowed| {
                            !allowed.contains(&target_dir.to_ascii_lowercase())
                        }) {
                            continue;
                        }
                        let blk_name = parts[1..].join("/");
                        pairs.push((target_dir, blk_name));
                    } else if selected_filter.is_none() {
                        pairs.push((String::new(), parts[0].clone()));
                    }
                }
            } else {
                let targets = scope_to_target_dirs(&sight.scope);
                for target_dir in targets {
                    for parts in &rel_parts {
                        if let Some(fname) = parts.last() {
                            pairs.push((target_dir.clone(), fname.clone()));
                        }
                    }
                }
            }
            return pairs;
        }
    }

    // Fallback to SightRecord metadata when stored_path is unavailable on disk.
    let mut sorted_blks = sight.blk_files.clone();
    sorted_blks.sort_by_key(|b| b.to_ascii_lowercase());

    if sight.has_usersights_structure {
        for raw in sorted_blks {
            let norm = raw.replace('\\', "/");
            if let Some((target, rest)) = norm.split_once('/') {
                if selected_filter
                    .as_ref()
                    .is_some_and(|allowed| !allowed.contains(&target.to_ascii_lowercase()))
                {
                    continue;
                }
                pairs.push((target.to_owned(), rest.to_owned()));
            } else if selected_filter.is_none() {
                pairs.push((String::new(), norm));
            }
        }
    } else {
        let targets = scope_to_target_dirs(&sight.scope);
        for target_dir in targets {
            for raw in &sorted_blks {
                let fname = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
                pairs.push((target_dir.clone(), fname.to_owned()));
            }
        }
    }

    pairs
}

/// Normalizes a [`SightScope`] by trimming whitespace, stripping unsafe path segments, and
/// deduplicating vehicle IDs case-insensitively. Empty or `all_tanks`-only lists collapse to
/// [`SightScope::AllTanks`].
#[must_use]
pub fn normalize_sight_scope(scope: SightScope) -> SightScope {
    match scope {
        SightScope::AllTanks => SightScope::AllTanks,
        SightScope::Vehicles(raw_list) => {
            let mut seen_lower: BTreeSet<String> = BTreeSet::new();
            let mut cleaned = Vec::new();
            for raw in raw_list {
                let trimmed = raw.trim();
                if trimmed.is_empty()
                    || trimmed == "."
                    || trimmed == ".."
                    || trimmed.contains('/')
                    || trimmed.contains('\\')
                    || trimmed.contains(':')
                {
                    continue;
                }
                let lower = trimmed.to_ascii_lowercase();
                if seen_lower.insert(lower) {
                    cleaned.push(trimmed.to_owned());
                }
            }
            if cleaned.is_empty()
                || (cleaned.len() == 1 && cleaned[0].eq_ignore_ascii_case("all_tanks"))
            {
                SightScope::AllTanks
            } else {
                SightScope::Vehicles(cleaned)
            }
        }
    }
}

/// Inspects a managed [`SightRecord`] directly on disk to report its real layout, deployed target
/// directories, `.blk` files, and missing `matchExpClass` status.
pub fn inspect_sight_record(sight: &SightRecord) -> Result<SightDetails, ModsError> {
    if !sight.stored_path.is_dir() {
        return Ok(SightDetails {
            has_subdir_layout: sight.has_usersights_structure,
            target_dirs: scope_to_target_dirs(&sight.scope),
            blk_files: sight.blk_files.clone(),
            missing_match_exp_class_count: 0,
        });
    }

    let mut blk_paths = Vec::new();
    collect_blk_files(&sight.stored_path, &mut blk_paths)?;
    blk_paths.sort();

    let mut rel_blks = Vec::with_capacity(blk_paths.len());
    let mut subdir_targets: BTreeSet<String> = BTreeSet::new();
    let mut has_subdir_layout = false;

    for full in &blk_paths {
        let Ok(rel) = full.strip_prefix(&sight.stored_path) else {
            continue;
        };
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        if parts.len() >= 2 {
            has_subdir_layout = true;
            subdir_targets.insert(parts[0].clone());
        }
        rel_blks.push(parts.join("/"));
    }

    if has_subdir_layout {
        return Ok(SightDetails {
            has_subdir_layout: true,
            target_dirs: subdir_targets.into_iter().collect(),
            blk_files: rel_blks,
            missing_match_exp_class_count: 0,
        });
    }

    let mut missing_match_exp_class_count = 0usize;
    for full in &blk_paths {
        let Ok(bytes) = fs::read(full) else {
            continue;
        };
        let fname = full.file_name().and_then(|n| n.to_str());
        if let BlkKind::Sight(info) = classify_blk_bytes(&bytes, fname)
            && info.match_exp_classes.is_empty()
        {
            missing_match_exp_class_count += 1;
        }
    }

    Ok(SightDetails {
        has_subdir_layout: false,
        target_dirs: scope_to_target_dirs(&sight.scope),
        blk_files: rel_blks,
        missing_match_exp_class_count,
    })
}

/// Losslessly patches flat `.blk` sight files inside `sight_dir` that lack an enabled
/// `matchExpClass` entry so War Thunder surfaces them under `UserSights/all_tanks/`.
///
/// Only touches direct child `.blk` files in `sight_dir` (never mutates structured subdirectory
/// packs) and writes updated files atomically.
pub fn patch_sight_dir_match_exp_class(sight_dir: &Path) -> Result<SightPatchReport, ModsError> {
    if !sight_dir.is_dir() {
        return Ok(SightPatchReport {
            patched_files: 0,
            total_bytes: 0,
        });
    }

    let mut patched_files = 0usize;
    let mut entries: Vec<PathBuf> = fs::read_dir(sight_dir)
        .map_err(|e| ModsError::io(sight_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        if !path.is_file() {
            continue;
        }
        let is_blk = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("blk"));
        if !is_blk {
            continue;
        }

        let raw = fs::read(&path).map_err(|e| ModsError::io(&path, e))?;
        let Ok(decoded) = decode_blk_bytes(&raw) else {
            continue;
        };
        let Ok((patched, changed)) = ensure_sight_match_exp_class(&decoded.text) else {
            continue;
        };
        if changed {
            atomic_write_raw(&path, patched.as_bytes())?;
            patched_files += 1;
        }
    }

    let total_bytes = directory_total_bytes(sight_dir)?;
    Ok(SightPatchReport {
        patched_files,
        total_bytes,
    })
}

/// Loads and parses [`SightGeometry`] from a `.blk` file inside a managed [`SightRecord`].
///
/// When `blk_rel_path` is `None`, selects the first `.blk` file in `sight.blk_files` (falling
/// back to scanning `sight.stored_path`). Returns `(resolved_rel_path, geometry)`.
pub fn load_sight_geometry(
    sight: &SightRecord,
    blk_rel_path: Option<&str>,
) -> Result<(String, SightGeometry), ModsError> {
    if !sight.stored_path.is_dir() {
        return Err(ModsError::NotFound(sight.stored_path.display().to_string()));
    }

    let resolved_rel =
        if let Some(requested) = blk_rel_path.map(str::trim).filter(|s| !s.is_empty()) {
            let clean = validate_relative_path(Path::new(requested))?;
            clean
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        } else if let Some(first) = sight.blk_files.first() {
            let clean = validate_relative_path(Path::new(first))?;
            clean
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        } else {
            let mut blks = Vec::new();
            collect_blk_files(&sight.stored_path, &mut blks)?;
            blks.sort();
            let first = blks.first().ok_or_else(|| {
                ModsError::NotFound(format!("no .blk sight files found in {}", sight.id))
            })?;
            let rel = first
                .strip_prefix(&sight.stored_path)
                .map_err(|_| ModsError::NotFound(first.display().to_string()))?;
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        };

    let disk_path = sight
        .stored_path
        .join(resolved_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    if !disk_path.is_file() {
        return Err(ModsError::NotFound(disk_path.display().to_string()));
    }

    let raw = fs::read(&disk_path).map_err(|e| ModsError::io(&disk_path, e))?;
    let geom = parse_sight_geometry_from_bytes(&raw)?;
    Ok((resolved_rel, geom))
}

fn scope_to_target_dirs(scope: &SightScope) -> Vec<String> {
    match normalize_sight_scope(scope.clone()) {
        SightScope::AllTanks => vec!["all_tanks".to_owned()],
        SightScope::Vehicles(vs) => vs,
    }
}

fn collect_blk_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ModsError> {
    for entry in fs::read_dir(dir).map_err(|e| ModsError::io(dir, e))? {
        let entry = entry.map_err(|e| ModsError::io(dir, e))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| ModsError::io(&path, e))?;
        if ft.is_dir() {
            collect_blk_files(&path, out)?;
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("blk"))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn directory_total_bytes(dir: &Path) -> Result<u64, ModsError> {
    let mut total = 0u64;
    for entry in fs::read_dir(dir).map_err(|e| ModsError::io(dir, e))? {
        let entry = entry.map_err(|e| ModsError::io(dir, e))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| ModsError::io(&path, e))?;
        if ft.is_dir() {
            total = total.saturating_add(directory_total_bytes(&path)?);
        } else if ft.is_file() {
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            total = total.saturating_add(len);
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_sight(
        id: &str,
        display_name: &str,
        stored_path: PathBuf,
        blk_files: Vec<String>,
        scope: SightScope,
        has_usersights_structure: bool,
        selected_targets: Option<Vec<String>>,
    ) -> SightRecord {
        SightRecord {
            id: id.to_owned(),
            display_name: display_name.to_owned(),
            stored_path,
            byte_size: 64,
            imported_at: 1,
            blk_files,
            scope,
            has_usersights_structure,
            selected_targets,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: Vec::new(),
            source_url: None,
        }
    }

    #[test]
    fn compute_sight_conflicts_detects_bare_and_structured_overlaps_in_priority_order() {
        let tmp = TempDir::new().unwrap();
        let s1_dir = tmp.path().join("sight-1");
        let s2_dir = tmp.path().join("sight-2");
        let s3_dir = tmp.path().join("sight-3");
        fs::create_dir_all(&s1_dir).unwrap();
        fs::create_dir_all(s2_dir.join("all_tanks")).unwrap();
        fs::create_dir_all(s2_dir.join("ussr_t_80bvm")).unwrap();
        fs::create_dir_all(s3_dir.join("ussr_t_80bvm")).unwrap();

        fs::write(s1_dir.join("reticle.blk"), "thousandth:t=\"ussr\"").unwrap();
        fs::write(
            s2_dir.join("all_tanks/RETICLE.blk"),
            "thousandth:t=\"nato\"",
        )
        .unwrap();
        fs::write(s2_dir.join("ussr_t_80bvm/bvm.blk"), "thousandth:t=\"ussr\"").unwrap();
        fs::write(s3_dir.join("ussr_t_80bvm/bvm.blk"), "thousandth:t=\"real\"").unwrap();
        fs::write(
            s3_dir.join("ussr_t_80bvm/unique.blk"),
            "thousandth:t=\"real\"",
        )
        .unwrap();

        let mut lib = ModLibrary::default();
        lib.upsert_sight(make_sight(
            "sight-1",
            "Primary Bare Sight",
            s1_dir,
            vec!["reticle.blk".to_owned()],
            SightScope::AllTanks,
            false,
            None,
        ));
        lib.upsert_sight(make_sight(
            "sight-2",
            "Structured Pack A",
            s2_dir,
            vec![
                "all_tanks/RETICLE.blk".to_owned(),
                "ussr_t_80bvm/bvm.blk".to_owned(),
            ],
            SightScope::AllTanks,
            true,
            None,
        ));
        lib.upsert_sight(make_sight(
            "sight-3",
            "Structured Pack B",
            s3_dir,
            vec![
                "ussr_t_80bvm/bvm.blk".to_owned(),
                "ussr_t_80bvm/unique.blk".to_owned(),
            ],
            SightScope::AllTanks,
            true,
            None,
        ));

        let conflicts = compute_sight_conflicts(
            &[
                "sight-1".to_owned(),
                "sight-2".to_owned(),
                "sight-3".to_owned(),
            ],
            &lib,
        );

        assert_eq!(conflicts.len(), 2);
        assert_eq!(
            conflicts[0],
            SightConflict {
                target_dir: "all_tanks".to_owned(),
                blk_name: "reticle.blk".to_owned(),
                winner_mod_id: "sight-1".to_owned(),
                winner_display_name: "Primary Bare Sight".to_owned(),
                overridden_mod_ids: vec!["sight-2".to_owned()],
            }
        );
        assert_eq!(
            conflicts[1],
            SightConflict {
                target_dir: "ussr_t_80bvm".to_owned(),
                blk_name: "bvm.blk".to_owned(),
                winner_mod_id: "sight-2".to_owned(),
                winner_display_name: "Structured Pack A".to_owned(),
                overridden_mod_ids: vec!["sight-3".to_owned()],
            }
        );
    }

    #[test]
    fn compute_sight_conflicts_respects_selected_targets_filter() {
        let tmp = TempDir::new().unwrap();
        let s1_dir = tmp.path().join("sight-a");
        let s2_dir = tmp.path().join("sight-b");
        fs::create_dir_all(s1_dir.join("ussr_t_80bvm")).unwrap();
        fs::create_dir_all(s2_dir.join("ussr_t_80bvm")).unwrap();
        fs::write(
            s1_dir.join("ussr_t_80bvm/sight.blk"),
            "thousandth:t=\"ussr\"",
        )
        .unwrap();
        fs::write(
            s2_dir.join("ussr_t_80bvm/sight.blk"),
            "thousandth:t=\"nato\"",
        )
        .unwrap();

        let mut lib = ModLibrary::default();
        lib.upsert_sight(make_sight(
            "sight-a",
            "Pack A",
            s1_dir,
            vec!["ussr_t_80bvm/sight.blk".to_owned()],
            SightScope::AllTanks,
            true,
            Some(vec!["us_m1a2_abrams".to_owned()]), // ussr_t_80bvm deselected!
        ));
        lib.upsert_sight(make_sight(
            "sight-b",
            "Pack B",
            s2_dir,
            vec!["ussr_t_80bvm/sight.blk".to_owned()],
            SightScope::AllTanks,
            true,
            None,
        ));

        let conflicts =
            compute_sight_conflicts(&["sight-a".to_owned(), "sight-b".to_owned()], &lib);
        assert!(conflicts.is_empty());
    }
}
