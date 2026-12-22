use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{BlkKind, classify_blk_bytes, decode_blk_bytes, patch_skin_texture_targets};
use wingman_config::{SkinRecord, atomic_write_raw};

use crate::error::{ModsError, SecurityViolation};

/// Reserved Windows device names disallowed as folder names.
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Metadata extracted directly from a `.dds` file header (first 148 bytes, zero pixel decoding).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DdsTextureInfo {
    /// Relative `.dds` filename inside the skin folder.
    pub file_name: String,
    /// Texture width in pixels.
    pub width: u32,
    /// Texture height in pixels.
    pub height: u32,
    /// Compression/pixel format label (e.g. `"DXT1"`, `"DXT5"`, `"BC7"`, `"RGBA"`).
    pub format: String,
    /// File size on disk in bytes.
    pub byte_size: u64,
    /// Number of mipmap levels declared in the DDS header (`dwMipMapCount`; `0` or `1` means no mipmaps).
    #[serde(default)]
    pub mipmap_count: u32,
}

/// Detected `.tga` ↔ `.dds` extension mismatch between a skin `.blk` reference and disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinExtensionMismatch {
    /// Relative `.blk` filename containing the mismatched `to:t="..."` entry.
    pub blk_file: String,
    /// Original `to:t="..."` target declared in the `.blk` (e.g. `body.tga`).
    pub referenced: String,
    /// Matching texture filename actually present on disk (e.g. `body.dds`).
    pub actual_on_disk: String,
}

/// Authoritative on-disk inspection snapshot of a managed [`SkinRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinDetails {
    /// Effective folder name deployed inside `<WT_ROOT>/UserSkins/` (shown in-game).
    pub deploy_folder_name: String,
    /// Vehicle IDs extracted from skin `.blk` files.
    pub vehicle_ids: Vec<String>,
    /// Relative `.blk` manifest files present on disk.
    pub blk_files: Vec<String>,
    /// `.dds` textures found on disk with parsed dimensions and compression format.
    pub dds_textures: Vec<DdsTextureInfo>,
    /// Number of `.tga` textures found on disk.
    pub tga_texture_count: usize,
    /// Texture references truly missing on disk (neither exact nor alternate extension).
    pub missing_textures: Vec<String>,
    /// Texture references whose `.tga`/`.dds` extension differs from the file present on disk.
    pub extension_mismatches: Vec<SkinExtensionMismatch>,
    /// Total `replace_tex` / `set_tex` entries across all skin `.blk` files.
    pub total_replacements: usize,
    /// Relative `.dds` textures that lack mipmaps (`mipmap_count <= 1`) while `width.max(height) >= 512`.
    #[serde(default)]
    pub missing_mipmap_textures: Vec<String>,
    /// Relative `.dds`/`.tga` files inside the skin folder not referenced by any skin `.blk`
    /// (excluding fixable `.tga` ↔ `.dds` mismatch candidates).
    #[serde(default)]
    pub orphan_textures: Vec<String>,
    /// Combined on-disk byte size of all detected [`Self::orphan_textures`].
    #[serde(default)]
    pub orphan_bytes: u64,
}

impl SkinDetails {
    /// Returns a concise human-readable resolution & compression format summary derived from the
    /// primary (largest) `.dds` texture header (e.g. `"8K · BC7"`, `"4K · DXT5"`, `"2K · DXT1"`).
    ///
    /// Returns `None` when the skin contains no readable `.dds` textures.
    #[must_use]
    pub fn resolution_format_summary(&self) -> Option<String> {
        self.dds_textures.first().map(format_dds_summary)
    }
}

fn format_dds_summary(primary: &DdsTextureInfo) -> String {
    let max_dim = primary.width.max(primary.height);
    if max_dim == 0 {
        return primary.format.clone();
    }
    let res = match max_dim {
        8192.. => "8K".to_owned(),
        4096..=8191 => "4K".to_owned(),
        2048..=4095 => "2K".to_owned(),
        1024..=2047 => "1K".to_owned(),
        _ => format!("{}×{}", primary.width, primary.height),
    };
    if primary.format.trim().is_empty() {
        res
    } else {
        format!("{res} · {}", primary.format)
    }
}

/// Scans `skin_dir` for `.dds` headers (reading only the first 148 bytes per texture) and returns
/// a concise resolution & compression summary (e.g. `"8K · BC7"`, `"4K · DXT5"`) for persistence
/// onto [`SkinRecord::dds_summary`].
#[must_use]
pub fn compute_skin_dds_summary(skin_dir: &Path) -> Option<String> {
    if !skin_dir.is_dir() {
        return None;
    }
    let mut all_files = Vec::new();
    collect_files_recursive(skin_dir, &mut all_files).ok()?;

    let mut primary: Option<DdsTextureInfo> = None;
    for full in &all_files {
        let is_dds = full
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("dds"));
        if !is_dds {
            continue;
        }
        let rel_str = full
            .strip_prefix(skin_dir)
            .ok()
            .map(|r| {
                r.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        let Some(info) = read_dds_header(full, rel_str) else {
            continue;
        };
        let replace = match &primary {
            None => true,
            Some(best) => {
                let cand_key = (info.width.max(info.height), info.byte_size);
                let best_key = (best.width.max(best.height), best.byte_size);
                cand_key > best_key || (cand_key == best_key && info.file_name < best.file_name)
            }
        };
        if replace {
            primary = Some(info);
        }
    }

    primary.as_ref().map(format_dds_summary)
}

/// Result returned after losslessly repairing `.tga` ↔ `.dds` extension mismatches in skin `.blk`s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinFixReport {
    /// Number of `.blk` files modified.
    pub patched_blks: usize,
    /// Number of `to:t="..."` properties updated.
    pub fixed_entries: usize,
    /// Updated total byte size of the managed skin directory.
    pub total_bytes: u64,
    /// Refreshed primary DDS resolution & format summary (e.g. `"4K · DXT5"`), suitable for
    /// persisting onto [`SkinRecord::dds_summary`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dds_summary: Option<String>,
}

/// Result returned after safely removing unreferenced orphan `.dds`/`.tga` textures from a skin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinOrphanCleanReport {
    /// Number of orphan texture files removed from disk.
    pub removed_count: usize,
    /// Total bytes reclaimed by deleting the orphan textures.
    pub freed_bytes: u64,
    /// Updated total byte size of the managed skin directory after cleanup.
    pub total_bytes: u64,
}

/// Sanitizes a human-readable skin display name into a valid Windows `UserSkins/<folder>` name
/// so War Thunder's in-game camouflage selector shows a readable name instead of a slug/timestamp.
#[must_use]
pub fn sanitize_deploy_folder_name(raw: &str, fallback: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let trimmed = cleaned
        .trim()
        .trim_matches(|c: char| c == '.' || c.is_whitespace());
    let truncated: String = trimmed.chars().take(80).collect();
    let final_name = truncated
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
        .to_owned();

    if final_name.is_empty()
        || WINDOWS_RESERVED_NAMES
            .iter()
            .any(|res| res.eq_ignore_ascii_case(&final_name))
    {
        fallback.to_owned()
    } else {
        final_name
    }
}

/// Picks a case-insensitively unique, Windows-safe `UserSkins/` folder name given existing
/// lowercase deploy folder names already claimed by other skins in the library.
#[must_use]
pub fn unique_skin_deploy_folder_name(
    display_name: &str,
    existing_lower: &BTreeSet<String>,
    fallback_id: &str,
) -> String {
    let base = sanitize_deploy_folder_name(display_name, fallback_id);
    if !existing_lower.contains(&base.to_ascii_lowercase()) {
        return base;
    }
    for n in 2u32.. {
        let candidate = format!("{base} ({n})");
        if !existing_lower.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    unreachable!()
}

/// Reads dimensions and pixel format from a `.dds` file header (first 148 bytes, zero decoding).
#[must_use]
pub fn read_dds_header(path: &Path, display_rel: String) -> Option<DdsTextureInfo> {
    let meta = fs::metadata(path).ok()?;
    let byte_size = meta.len();
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 148];
    let n = file.read(&mut buf).ok()?;
    if n < 128 || &buf[0..4] != b"DDS " {
        return None;
    }

    let header_size = u32::from_le_bytes(buf[4..8].try_into().ok()?);
    if header_size != 124 {
        return None;
    }

    let height = u32::from_le_bytes(buf[12..16].try_into().ok()?);
    let width = u32::from_le_bytes(buf[16..20].try_into().ok()?);
    let mipmap_count = u32::from_le_bytes(buf[28..32].try_into().ok()?);
    let pf_flags = u32::from_le_bytes(buf[80..84].try_into().ok()?);
    let fourcc = &buf[84..88];
    let rgb_bit_count = u32::from_le_bytes(buf[88..92].try_into().ok()?);

    const DDPF_FOURCC: u32 = 0x4;
    const DDPF_RGB: u32 = 0x40;

    let format = if (pf_flags & DDPF_FOURCC) != 0 {
        match fourcc {
            b"DXT1" => "DXT1".to_owned(),
            b"DXT3" => "DXT3".to_owned(),
            b"DXT5" => "DXT5".to_owned(),
            b"ATI1" | b"BC4U" | b"BC4S" => "BC4".to_owned(),
            b"ATI2" | b"BC5U" | b"BC5S" => "BC5".to_owned(),
            b"DX10" if n >= 148 => {
                let dxgi_format = u32::from_le_bytes(buf[128..132].try_into().ok()?);
                dxgi_format_label(dxgi_format).to_owned()
            }
            other => {
                let text: String = other
                    .iter()
                    .copied()
                    .filter(|b| b.is_ascii_graphic())
                    .map(char::from)
                    .collect();
                if text.is_empty() {
                    "FourCC".to_owned()
                } else {
                    text
                }
            }
        }
    } else if (pf_flags & DDPF_RGB) != 0 {
        format!("RGBA{rgb_bit_count}")
    } else {
        "DDS".to_owned()
    };

    Some(DdsTextureInfo {
        file_name: display_rel,
        width,
        height,
        format,
        byte_size,
        mipmap_count,
    })
}

fn dxgi_format_label(dxgi: u32) -> &'static str {
    match dxgi {
        70..=72 => "BC1",
        73..=75 => "BC2",
        76..=78 => "BC3",
        79..=81 => "BC4",
        82..=84 => "BC5",
        94..=96 => "BC6H",
        97..=99 => "BC7",
        27..=32 | 87 | 91 => "RGBA8",
        _ => "DX10",
    }
}

/// Inspects a managed [`SkinRecord`] directly on disk, extracting DDS header specs, truly missing
/// textures, and fixable `.tga` ↔ `.dds` extension mismatches.
pub fn inspect_skin_record(skin: &SkinRecord) -> Result<SkinDetails, ModsError> {
    let deploy_folder_name = skin.effective_deploy_folder().to_owned();
    if !skin.stored_path.is_dir() {
        return Ok(SkinDetails {
            deploy_folder_name,
            vehicle_ids: skin.vehicle_ids.clone(),
            blk_files: skin.blk_files.clone(),
            dds_textures: Vec::new(),
            tga_texture_count: 0,
            missing_textures: skin.missing_textures.clone(),
            extension_mismatches: Vec::new(),
            total_replacements: 0,
            missing_mipmap_textures: Vec::new(),
            orphan_textures: Vec::new(),
            orphan_bytes: 0,
        });
    }

    let mut all_files = Vec::new();
    collect_files_recursive(&skin.stored_path, &mut all_files)?;
    all_files.sort();

    let mut exact_files_lower: BTreeMap<String, String> = BTreeMap::new();
    let mut stem_to_actual: BTreeMap<String, String> = BTreeMap::new();
    let mut dds_textures = Vec::new();
    let mut tga_texture_count = 0usize;
    let mut blk_disk_files = Vec::new();
    let mut disk_textures: Vec<(String, String, u64)> = Vec::new();

    for full in &all_files {
        let Ok(rel) = full.strip_prefix(&skin.stored_path) else {
            continue;
        };
        let rel_str = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let fname = full
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&rel_str);
        let lower = fname.to_ascii_lowercase();
        exact_files_lower.insert(lower.clone(), fname.to_owned());

        if let Some((stem, ext)) = lower.rsplit_once('.') {
            if ext == "dds" {
                stem_to_actual
                    .entry(stem.to_owned())
                    .or_insert_with(|| fname.to_owned());
                let byte_size = if let Some(info) = read_dds_header(full, rel_str.clone()) {
                    let size = info.byte_size;
                    dds_textures.push(info);
                    size
                } else {
                    fs::metadata(full).map(|m| m.len()).unwrap_or(0)
                };
                disk_textures.push((rel_str, lower, byte_size));
            } else if ext == "tga" {
                tga_texture_count += 1;
                stem_to_actual
                    .entry(stem.to_owned())
                    .or_insert_with(|| fname.to_owned());
                let byte_size = fs::metadata(full).map(|m| m.len()).unwrap_or(0);
                disk_textures.push((rel_str, lower, byte_size));
            } else if ext == "blk" {
                blk_disk_files.push((rel_str, full.clone()));
            }
        }
    }

    // Sort DDS textures largest-first so heavy 8K/4K maps surface immediately.
    dds_textures.sort_by(|a, b| {
        (b.width.max(b.height))
            .cmp(&a.width.max(a.height))
            .then_with(|| b.byte_size.cmp(&a.byte_size))
            .then_with(|| a.file_name.cmp(&b.file_name))
    });

    let mut missing_mipmap_textures: Vec<String> = dds_textures
        .iter()
        .filter(|t| t.mipmap_count <= 1 && t.width.max(t.height) >= 512)
        .map(|t| t.file_name.clone())
        .collect();
    missing_mipmap_textures.sort_by_key(|s| s.to_ascii_lowercase());

    let mut blk_files = Vec::new();
    let mut vehicle_ids = Vec::new();
    let mut missing_textures = Vec::new();
    let mut extension_mismatches = Vec::new();
    let mut referenced_textures_lower: BTreeSet<String> = BTreeSet::new();
    let mut total_replacements = 0usize;
    let mut parsed_skin_blks = 0usize;

    for (rel_blk, full_blk) in &blk_disk_files {
        let Ok(bytes) = fs::read(full_blk) else {
            continue;
        };
        let BlkKind::Skin(info) = classify_blk_bytes(&bytes, Some(rel_blk)) else {
            continue;
        };
        parsed_skin_blks += 1;
        blk_files.push(rel_blk.clone());
        total_replacements += info.replacements.len();
        if let Some(vid) = info.vehicle_id
            && !vehicle_ids
                .iter()
                .any(|v: &String| v.eq_ignore_ascii_case(&vid))
        {
            vehicle_ids.push(vid);
        }

        for tex in info.referenced_textures {
            let base = tex
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&tex)
                .trim()
                .trim_end_matches('*');
            let base_lower = base.to_ascii_lowercase();
            if base_lower.is_empty() {
                continue;
            }
            if exact_files_lower.contains_key(&base_lower) {
                referenced_textures_lower.insert(base_lower);
                continue;
            }
            let stem = base_lower
                .strip_suffix(".tga")
                .or_else(|| base_lower.strip_suffix(".dds"));
            if let Some(stem) = stem
                && let Some(actual) = stem_to_actual.get(stem)
            {
                // Fixable `.tga` ↔ `.dds` mismatch candidate: never treat as an orphan.
                referenced_textures_lower.insert(actual.to_ascii_lowercase());
                let already = extension_mismatches
                    .iter()
                    .any(|m: &SkinExtensionMismatch| {
                        m.blk_file.eq_ignore_ascii_case(rel_blk)
                            && m.referenced.eq_ignore_ascii_case(&tex)
                    });
                if !already {
                    extension_mismatches.push(SkinExtensionMismatch {
                        blk_file: rel_blk.clone(),
                        referenced: tex.clone(),
                        actual_on_disk: actual.clone(),
                    });
                }
            } else if stem.is_none()
                && let Some(actual) = stem_to_actual.get(&base_lower)
            {
                referenced_textures_lower.insert(actual.to_ascii_lowercase());
            } else if !missing_textures
                .iter()
                .any(|m: &String| m.eq_ignore_ascii_case(&tex))
            {
                missing_textures.push(tex);
            }
        }
    }

    let mut orphan_textures = Vec::new();
    let mut orphan_bytes = 0u64;
    if parsed_skin_blks > 0 {
        for (rel_str, fname_lower, byte_size) in disk_textures {
            if !referenced_textures_lower.contains(&fname_lower) {
                orphan_textures.push(rel_str);
                orphan_bytes = orphan_bytes.saturating_add(byte_size);
            }
        }
        orphan_textures.sort_by_key(|s| s.to_ascii_lowercase());
    }

    if vehicle_ids.is_empty() {
        vehicle_ids = skin.vehicle_ids.clone();
    }
    if blk_files.is_empty() {
        blk_files = skin.blk_files.clone();
    }
    vehicle_ids.sort_by_key(|s| s.to_ascii_lowercase());
    missing_textures.sort_by_key(|s| s.to_ascii_lowercase());

    Ok(SkinDetails {
        deploy_folder_name,
        vehicle_ids,
        blk_files,
        dds_textures,
        tga_texture_count,
        missing_textures,
        extension_mismatches,
        total_replacements,
        missing_mipmap_textures,
        orphan_textures,
        orphan_bytes,
    })
}

/// Losslessly updates every mismatched `.tga` ↔ `.dds` `to:t="..."` entry inside the skin's `.blk`
/// files so they match the actual texture files present on disk.
pub fn fix_skin_extension_mismatches(skin: &SkinRecord) -> Result<SkinFixReport, ModsError> {
    let details = inspect_skin_record(skin)?;
    let dds_summary = details.resolution_format_summary();
    if details.extension_mismatches.is_empty() {
        let total_bytes = directory_total_bytes(&skin.stored_path).unwrap_or(skin.byte_size);
        return Ok(SkinFixReport {
            patched_blks: 0,
            fixed_entries: 0,
            total_bytes,
            dds_summary,
        });
    }

    let mut by_blk: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for m in &details.extension_mismatches {
        let new_target = rewrite_preserving_prefix(&m.referenced, &m.actual_on_disk);
        by_blk
            .entry(m.blk_file.clone())
            .or_default()
            .push((m.referenced.clone(), new_target));
    }

    let mut patched_blks = 0usize;
    let mut fixed_entries = 0usize;

    for (rel_blk, pairs) in by_blk {
        let blk_path = skin
            .stored_path
            .join(rel_blk.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !blk_path.is_file() {
            continue;
        }
        let raw = fs::read(&blk_path).map_err(|e| ModsError::io(&blk_path, e))?;
        let Ok(decoded) = decode_blk_bytes(&raw) else {
            continue;
        };
        let Ok((patched, count)) = patch_skin_texture_targets(&decoded.text, &pairs) else {
            continue;
        };
        if count > 0 {
            atomic_write_raw(&blk_path, patched.as_bytes())?;
            patched_blks += 1;
            fixed_entries += count;
        }
    }

    let total_bytes = directory_total_bytes(&skin.stored_path)?;
    Ok(SkinFixReport {
        patched_blks,
        fixed_entries,
        total_bytes,
        dds_summary,
    })
}

fn rewrite_preserving_prefix(referenced: &str, actual_filename: &str) -> String {
    if let Some(pos) = referenced.rfind(['/', '\\']) {
        format!("{}{actual_filename}", &referenced[..=pos])
    } else {
        actual_filename.to_owned()
    }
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

fn directory_total_bytes(dir: &Path) -> Result<u64, ModsError> {
    let mut total = 0u64;
    for entry in fs::read_dir(dir).map_err(|e| ModsError::io(dir, e))? {
        let entry = entry.map_err(|e| ModsError::io(dir, e))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| ModsError::io(&path, e))?;
        if ft.is_dir() {
            total = total.saturating_add(directory_total_bytes(&path)?);
        } else if ft.is_file() {
            total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
        }
    }
    Ok(total)
}

/// Safely removes only verified unreferenced orphan `.dds`/`.tga` texture files inside
/// `skin.stored_path`.
///
/// Fixable `.tga` ↔ `.dds` mismatch candidates are never treated as orphans and are preserved.
pub fn clean_skin_orphan_textures(skin: &SkinRecord) -> Result<SkinOrphanCleanReport, ModsError> {
    let details = inspect_skin_record(skin)?;
    if details.orphan_textures.is_empty() || !skin.stored_path.is_dir() {
        let total_bytes = directory_total_bytes(&skin.stored_path).unwrap_or(skin.byte_size);
        return Ok(SkinOrphanCleanReport {
            removed_count: 0,
            freed_bytes: 0,
            total_bytes,
        });
    }

    let canonical_root =
        fs::canonicalize(&skin.stored_path).map_err(|e| ModsError::io(&skin.stored_path, e))?;
    let mut removed_count = 0usize;
    let mut freed_bytes = 0u64;

    for rel in &details.orphan_textures {
        let rel_path = validate_safe_relative_path(rel)?;
        let is_texture = rel_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("dds") || e.eq_ignore_ascii_case("tga"));
        if !is_texture {
            continue;
        }

        let candidate = skin.stored_path.join(&rel_path);
        let meta = match fs::symlink_metadata(&candidate) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(ModsError::io(&candidate, e)),
        };
        if meta.file_type().is_symlink() {
            return Err(SecurityViolation::SymlinkEscape(rel.clone()).into());
        }
        if !meta.is_file() {
            continue;
        }

        let canonical_target =
            fs::canonicalize(&candidate).map_err(|e| ModsError::io(&candidate, e))?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err(SecurityViolation::SymlinkEscape(rel.clone()).into());
        }

        let size = meta.len();
        fs::remove_file(&candidate).map_err(|e| ModsError::io(&candidate, e))?;
        removed_count += 1;
        freed_bytes = freed_bytes.saturating_add(size);
    }

    let total_bytes = directory_total_bytes(&skin.stored_path)?;
    Ok(SkinOrphanCleanReport {
        removed_count,
        freed_bytes,
        total_bytes,
    })
}

/// Copies an existing skin `.blk` inside `skin_dir` to `<target_vehicle_id>.blk` so the skin can
/// be adapted to another vehicle without duplicating its textures.
///
/// Validates `target_vehicle_id` as a safe single filename segment (rejecting path traversal and
/// Windows reserved device names) and refuses to overwrite an existing `.blk` file.
pub fn clone_skin_blk_for_vehicle(
    skin_dir: &Path,
    source_blk_rel: &str,
    target_vehicle_id: &str,
) -> Result<PathBuf, ModsError> {
    if !skin_dir.is_dir() {
        return Err(ModsError::NotFound(skin_dir.display().to_string()));
    }

    let vehicle_id = validate_target_vehicle_id(target_vehicle_id)?;
    let source_rel = validate_safe_relative_path(source_blk_rel)?;
    let source_path = skin_dir.join(&source_rel);
    if !source_path.is_file() {
        return Err(ModsError::NotFound(source_path.display().to_string()));
    }

    let canonical_root = fs::canonicalize(skin_dir).map_err(|e| ModsError::io(skin_dir, e))?;
    let canonical_source =
        fs::canonicalize(&source_path).map_err(|e| ModsError::io(&source_path, e))?;
    if !canonical_source.starts_with(&canonical_root) {
        return Err(SecurityViolation::SymlinkEscape(source_blk_rel.to_owned()).into());
    }

    let dest_path = skin_dir.join(format!("{vehicle_id}.blk"));
    if dest_path.exists() {
        return Err(ModsError::io(
            &dest_path,
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("target skin .blk already exists: {vehicle_id}.blk"),
            ),
        ));
    }

    let bytes = fs::read(&source_path).map_err(|e| ModsError::io(&source_path, e))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest_path)
        .map_err(|e| ModsError::io(&dest_path, e))?;
    file.write_all(&bytes)
        .map_err(|e| ModsError::io(&dest_path, e))?;
    file.sync_all().map_err(|e| ModsError::io(&dest_path, e))?;

    Ok(dest_path)
}

fn validate_target_vehicle_id(raw: &str) -> Result<&str, ModsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ModsError::InvalidImport(
            "target vehicle ID must not be empty".to_owned(),
        ));
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || trimmed.contains(['/', '\\', ':', '\0'])
    {
        return Err(SecurityViolation::PathTraversal(raw.to_owned()).into());
    }
    if trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(ModsError::InvalidImport(format!(
            "invalid characters in target vehicle ID: {raw}"
        )));
    }

    let mut comps = Path::new(trimmed).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => return Err(SecurityViolation::PathTraversal(raw.to_owned()).into()),
    }

    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|res| res.eq_ignore_ascii_case(stem))
    {
        return Err(SecurityViolation::ReservedWindowsName(raw.to_owned()).into());
    }

    Ok(trimmed)
}

fn validate_safe_relative_path(raw: &str) -> Result<PathBuf, ModsError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(SecurityViolation::PathTraversal(raw.to_owned()).into());
    }
    let mut out = PathBuf::new();
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(SecurityViolation::PathTraversal(raw.to_owned()).into());
        }
        let mut comps = Path::new(segment).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(s)), None) => out.push(s),
            _ => return Err(SecurityViolation::PathTraversal(raw.to_owned()).into()),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(SecurityViolation::PathTraversal(raw.to_owned()).into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_dds_bytes(width: u32, height: u32, mipmap_count: u32, fourcc: &[u8; 4]) -> Vec<u8> {
        let is_dx10 = fourcc == b"DX10";
        let mut buf = vec![0u8; if is_dx10 { 148 } else { 128 }];
        buf[0..4].copy_from_slice(b"DDS ");
        buf[4..8].copy_from_slice(&124u32.to_le_bytes());
        buf[12..16].copy_from_slice(&height.to_le_bytes());
        buf[16..20].copy_from_slice(&width.to_le_bytes());
        buf[28..32].copy_from_slice(&mipmap_count.to_le_bytes());
        // DDPF_FOURCC = 0x4
        buf[80..84].copy_from_slice(&0x4u32.to_le_bytes());
        buf[84..88].copy_from_slice(fourcc);
        if is_dx10 {
            // DXGI_FORMAT_BC7_UNORM = 98
            buf[128..132].copy_from_slice(&98u32.to_le_bytes());
        }
        buf
    }

    fn make_skin_record(stored_path: PathBuf) -> SkinRecord {
        SkinRecord {
            id: "test_skin".to_owned(),
            display_name: "Test Skin".to_owned(),
            stored_path,
            byte_size: 0,
            imported_at: 0,
            deploy_folder_name: Some("Test Skin".to_owned()),
            vehicle_ids: Vec::new(),
            blk_files: Vec::new(),
            missing_textures: Vec::new(),
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: Vec::new(),
            source_url: None,
            dds_summary: None,
        }
    }

    #[test]
    fn dds_header_parses_mipmap_count_and_flags_missing_mipmaps() {
        let tmp = TempDir::new().unwrap();
        let skin_dir = tmp.path().join("skin");
        fs::create_dir_all(&skin_dir).unwrap();

        fs::write(
            skin_dir.join("j_35d.blk"),
            r#"
name:t="user"
replace_tex{ from:t="a*"; to:t="no_mips_zero.dds"; }
replace_tex{ from:t="b*"; to:t="no_mips_one.dds"; }
replace_tex{ from:t="c*"; to:t="with_mips_ten.dds"; }
replace_tex{ from:t="d*"; to:t="small_no_mips.dds"; }
"#,
        )
        .unwrap();

        fs::write(
            skin_dir.join("no_mips_zero.dds"),
            make_dds_bytes(1024, 1024, 0, b"DXT5"),
        )
        .unwrap();
        fs::write(
            skin_dir.join("no_mips_one.dds"),
            make_dds_bytes(512, 512, 1, b"DXT1"),
        )
        .unwrap();
        fs::write(
            skin_dir.join("with_mips_ten.dds"),
            make_dds_bytes(2048, 2048, 10, b"DX10"),
        )
        .unwrap();
        fs::write(
            skin_dir.join("small_no_mips.dds"),
            make_dds_bytes(256, 256, 1, b"DXT5"),
        )
        .unwrap();

        let h0 = read_dds_header(
            &skin_dir.join("no_mips_zero.dds"),
            "no_mips_zero.dds".into(),
        )
        .unwrap();
        assert_eq!(h0.mipmap_count, 0);
        let h1 =
            read_dds_header(&skin_dir.join("no_mips_one.dds"), "no_mips_one.dds".into()).unwrap();
        assert_eq!(h1.mipmap_count, 1);
        let h10 = read_dds_header(
            &skin_dir.join("with_mips_ten.dds"),
            "with_mips_ten.dds".into(),
        )
        .unwrap();
        assert_eq!(h10.mipmap_count, 10);
        assert_eq!(h10.format, "BC7");

        let skin = make_skin_record(skin_dir);
        let details = inspect_skin_record(&skin).unwrap();
        assert_eq!(
            details.missing_mipmap_textures,
            vec!["no_mips_one.dds".to_owned(), "no_mips_zero.dds".to_owned()]
        );
        assert!(details.orphan_textures.is_empty());
        assert_eq!(details.orphan_bytes, 0);

        // Serde backwards compatibility: old JSON lacking new fields deserializes cleanly.
        let legacy_dds: DdsTextureInfo = serde_json::from_str(
            r#"{"file_name":"a.dds","width":1024,"height":1024,"format":"DXT5","byte_size":128}"#,
        )
        .unwrap();
        assert_eq!(legacy_dds.mipmap_count, 0);

        let legacy_details: SkinDetails = serde_json::from_str(
            r#"{
                "deploy_folder_name":"Skin",
                "vehicle_ids":[],
                "blk_files":[],
                "dds_textures":[],
                "tga_texture_count":0,
                "missing_textures":[],
                "extension_mismatches":[],
                "total_replacements":0
            }"#,
        )
        .unwrap();
        assert!(legacy_details.missing_mipmap_textures.is_empty());
        assert!(legacy_details.orphan_textures.is_empty());
        assert_eq!(legacy_details.orphan_bytes, 0);
    }

    #[test]
    fn orphan_detection_preserves_fixable_mismatches_and_cleans_safely() {
        let tmp = TempDir::new().unwrap();
        let skin_dir = tmp.path().join("skin");
        fs::create_dir_all(skin_dir.join("backup")).unwrap();

        fs::write(
            skin_dir.join("j_35d.blk"),
            r#"
name:t="user"
replace_tex{ from:t="j_35d_c*"; to:t="body_c.dds"; }
replace_tex{ from:t="j_35d_n*"; to:t="wing_n.tga"; }
"#,
        )
        .unwrap();

        // Referenced exact match
        fs::write(
            skin_dir.join("body_c.dds"),
            make_dds_bytes(1024, 1024, 10, b"DXT5"),
        )
        .unwrap();
        // Fixable .tga <-> .dds mismatch candidate (different case too) — MUST NOT be orphan!
        fs::write(
            skin_dir.join("WING_N.DDS"),
            make_dds_bytes(1024, 1024, 10, b"DXT5"),
        )
        .unwrap();
        // True orphans
        let orphan_dds = make_dds_bytes(512, 512, 8, b"DXT1");
        let orphan_tga = vec![0xAAu8; 320];
        fs::write(skin_dir.join("unused_old.dds"), &orphan_dds).unwrap();
        fs::write(skin_dir.join("backup").join("extra.tga"), &orphan_tga).unwrap();
        // Non-texture file — MUST NOT be treated as orphan
        fs::write(skin_dir.join("readme.txt"), b"credits").unwrap();

        let skin = make_skin_record(skin_dir.clone());
        let details = inspect_skin_record(&skin).unwrap();

        assert_eq!(details.extension_mismatches.len(), 1);
        assert_eq!(details.extension_mismatches[0].referenced, "wing_n.tga");
        assert_eq!(details.extension_mismatches[0].actual_on_disk, "WING_N.DDS");
        assert_eq!(
            details.orphan_textures,
            vec!["backup/extra.tga".to_owned(), "unused_old.dds".to_owned()]
        );
        let expected_orphan_bytes = (orphan_dds.len() + orphan_tga.len()) as u64;
        assert_eq!(details.orphan_bytes, expected_orphan_bytes);

        let report = clean_skin_orphan_textures(&skin).unwrap();
        assert_eq!(report.removed_count, 2);
        assert_eq!(report.freed_bytes, expected_orphan_bytes);
        assert_eq!(
            report.total_bytes,
            directory_total_bytes(&skin_dir).unwrap()
        );

        assert!(!skin_dir.join("unused_old.dds").exists());
        assert!(!skin_dir.join("backup").join("extra.tga").exists());
        assert!(skin_dir.join("body_c.dds").exists());
        assert!(skin_dir.join("WING_N.DDS").exists());
        assert!(skin_dir.join("j_35d.blk").exists());
        assert!(skin_dir.join("readme.txt").exists());

        // Second cleanup is a safe no-op.
        let report2 = clean_skin_orphan_textures(&skin).unwrap();
        assert_eq!(report2.removed_count, 0);
        assert_eq!(report2.freed_bytes, 0);
        assert_eq!(report2.total_bytes, report.total_bytes);
    }

    #[test]
    fn orphan_detection_skips_when_no_valid_skin_blk_present() {
        let tmp = TempDir::new().unwrap();
        let skin_dir = tmp.path().join("broken_skin");
        fs::create_dir_all(&skin_dir).unwrap();
        fs::write(
            skin_dir.join("body.dds"),
            make_dds_bytes(1024, 1024, 10, b"DXT5"),
        )
        .unwrap();

        let skin = make_skin_record(skin_dir.clone());
        let details = inspect_skin_record(&skin).unwrap();
        assert!(details.orphan_textures.is_empty());
        assert_eq!(details.orphan_bytes, 0);

        let report = clean_skin_orphan_textures(&skin).unwrap();
        assert_eq!(report.removed_count, 0);
        assert!(skin_dir.join("body.dds").exists());
    }

    #[test]
    fn clone_skin_blk_for_vehicle_copies_and_enforces_safety() {
        let tmp = TempDir::new().unwrap();
        let skin_dir = tmp.path().join("skin");
        fs::create_dir_all(&skin_dir).unwrap();

        let blk_content = r#"
name:t="user"
replace_tex{ from:t="j_35d_c*"; to:t="body_c.dds"; }
"#;
        fs::write(skin_dir.join("j_35d.blk"), blk_content).unwrap();

        let cloned = clone_skin_blk_for_vehicle(&skin_dir, "j_35d.blk", "j_35xs").unwrap();
        assert_eq!(cloned, skin_dir.join("j_35xs.blk"));
        assert_eq!(fs::read_to_string(&cloned).unwrap(), blk_content);

        // Refuses to overwrite existing file
        let err = clone_skin_blk_for_vehicle(&skin_dir, "j_35d.blk", "j_35xs").unwrap_err();
        assert!(
            matches!(
                err,
                ModsError::Io { ref source, .. } if source.kind() == io::ErrorKind::AlreadyExists
            ),
            "expected AlreadyExists error, got {err:?}"
        );

        // Path traversal & invalid vehicle IDs rejected
        for bad_id in [
            "../evil",
            "sub/j_35xs",
            r"sub\j_35xs",
            "..",
            ".",
            "C:evil",
            "CON",
            "nul",
            "COM1",
            "",
            "   ",
            "bad*name",
            "bad?name",
            ".hidden",
            "trailing.",
        ] {
            assert!(
                clone_skin_blk_for_vehicle(&skin_dir, "j_35d.blk", bad_id).is_err(),
                "expected target_vehicle_id `{bad_id}` to be rejected"
            );
        }

        // Source traversal and missing source rejected
        assert!(clone_skin_blk_for_vehicle(&skin_dir, "../outside.blk", "f_16c").is_err());
        assert!(clone_skin_blk_for_vehicle(&skin_dir, "missing.blk", "f_16c").is_err());
    }
}
