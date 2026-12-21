use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{
    BlkKind, SightGeometry, classify_blk_bytes, decode_blk_bytes, ensure_sight_match_exp_class,
    parse_sight_geometry_from_bytes,
};
use wingman_config::{SightRecord, SightScope, atomic_write_raw, validate_relative_path};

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
