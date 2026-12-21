use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{BlkKind, classify_blk_bytes, decode_blk_bytes, patch_skin_texture_targets};
use wingman_config::{SkinRecord, atomic_write_raw};

use crate::error::ModsError;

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
                if let Some(info) = read_dds_header(full, rel_str.clone()) {
                    dds_textures.push(info);
                }
            } else if ext == "tga" {
                tga_texture_count += 1;
                stem_to_actual
                    .entry(stem.to_owned())
                    .or_insert_with(|| fname.to_owned());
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

    let mut blk_files = Vec::new();
    let mut vehicle_ids = Vec::new();
    let mut missing_textures = Vec::new();
    let mut extension_mismatches = Vec::new();
    let mut total_replacements = 0usize;

    for (rel_blk, full_blk) in &blk_disk_files {
        let Ok(bytes) = fs::read(full_blk) else {
            continue;
        };
        let BlkKind::Skin(info) = classify_blk_bytes(&bytes, Some(rel_blk)) else {
            continue;
        };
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
            if base_lower.is_empty() || exact_files_lower.contains_key(&base_lower) {
                continue;
            }
            let stem = base_lower
                .strip_suffix(".tga")
                .or_else(|| base_lower.strip_suffix(".dds"));
            if let Some(stem) = stem
                && let Some(actual) = stem_to_actual.get(stem)
            {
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
            } else if !missing_textures
                .iter()
                .any(|m: &String| m.eq_ignore_ascii_case(&tex))
            {
                missing_textures.push(tex);
            }
        }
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
