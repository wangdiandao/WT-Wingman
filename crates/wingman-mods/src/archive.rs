use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use encoding_rs::GB18030;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use wingman_loc::DetectedLocPack;
use zip::ExtraField;

use crate::error::{ModsError, SecurityViolation};

/// Default maximum number of files extracted from a single archive.
/// Must comfortably accommodate large sight packs such as `#7706` (4,103 `.blk` files).
pub const DEFAULT_MAX_FILES: usize = 25_000;

/// Default maximum total decompressed bytes allowed from a single archive (4 GiB).
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Default maximum single-level nested archive unwrap depth.
pub const DEFAULT_MAX_NESTED_DEPTH: usize = 1;

const COPY_BUF_SIZE: usize = 64 * 1024;

/// File extensions that must NEVER be extracted from community archives.
pub const DANGEROUS_EXTENSIONS: &[&str] = &[
    "exe", "dll", "bat", "cmd", "ps1", "vbs", "vbe", "msi", "msp", "scr", "com", "pif", "jar",
    "wsf", "wsh",
];

/// Windows reserved device filenames (case-insensitive, with or without extension).
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Detected input source format based on magic bytes or filesystem type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    Zip,
    Rar,
    SevenZip,
    Directory,
    SingleFile,
}

/// Security limits enforced during archive extraction and directory traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractBudget {
    pub max_files: usize,
    pub max_total_bytes: u64,
    pub max_nested_depth: usize,
}

impl Default for ExtractBudget {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_MAX_FILES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            max_nested_depth: DEFAULT_MAX_NESTED_DEPTH,
        }
    }
}

/// Single extracted or scanned file entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedFile {
    /// Forward-slash normalized relative path from `root_dir`.
    pub relative_path: String,
    /// Absolute or full path on disk.
    pub disk_path: PathBuf,
    /// File size in bytes.
    pub byte_size: u64,
}

/// Materialized source ready for content-based sniffing or importing.
///
/// Keeps any temporary extraction directory alive until dropped.
#[derive(Debug)]
pub struct ExtractedSource {
    _temp_dir: Option<TempDir>,
    loc_pack_cache: OnceLock<Option<DetectedLocPack>>,
    pub root_dir: PathBuf,
    pub source_path: PathBuf,
    pub format: ArchiveFormat,
    pub files: Vec<ExtractedFile>,
    pub stripped_executables: Vec<String>,
    pub unwrapped_nested_archive: Option<String>,
    /// All nested archives unwrapped at depth 1 (populated when 1 or more inner archives were
    /// extracted from an outer archive or raw directory).
    pub unwrapped_nested_archives: Vec<String>,
}

impl ExtractedSource {
    /// Total byte size across all extracted non-executable payload files.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.byte_size).sum()
    }

    /// Returns `true` when this source owns a temporary staging directory (so same-volume import
    /// can move files directly into the managed library without copying).
    #[must_use]
    pub fn is_temp_staged(&self) -> bool {
        self._temp_dir.is_some()
    }

    /// Returns a previously cached [`DetectedLocPack`] populated during sniffing, if any.
    #[must_use]
    pub(crate) fn cached_loc_pack(&self) -> Option<&DetectedLocPack> {
        self.loc_pack_cache.get().and_then(|opt| opt.as_ref())
    }

    /// Caches a [`DetectedLocPack`] parsed from `self.root_dir` so subsequent import or diff
    /// operations avoid re-scanning and re-parsing localization CSVs.
    pub(crate) fn cache_loc_pack(&self, detected: DetectedLocPack) {
        let _ = self.loc_pack_cache.set(Some(detected));
    }
}

/// Detects the source format using filesystem metadata and file magic bytes (never blindly trusting
/// file extensions).
pub fn detect_source_format(path: &Path) -> Result<ArchiveFormat, ModsError> {
    if !path.exists() {
        return Err(ModsError::NotFound(path.display().to_string()));
    }
    if path.is_dir() {
        return Ok(ArchiveFormat::Directory);
    }

    let mut file = File::open(path).map_err(|e| ModsError::io(path, e))?;
    let mut header = [0u8; 16];
    let n = file.read(&mut header).map_err(|e| ModsError::io(path, e))?;
    let sig = &header[..n];

    if let Some(fmt) = detect_archive_magic(sig) {
        return Ok(fmt);
    }

    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if matches!(lower.as_str(), "blk" | "csv" | "bank") {
            return Ok(ArchiveFormat::SingleFile);
        }
    }

    Err(ModsError::UnsupportedFormat(path.to_path_buf()))
}

/// Detects archive format purely from leading magic bytes.
#[must_use]
pub fn detect_archive_magic(bytes: &[u8]) -> Option<ArchiveFormat> {
    // ZIP: PK\x03\x04 (local header), PK\x05\x06 (empty archive), PK\x07\x08 (spanned)
    if bytes.len() >= 4
        && (bytes.starts_with(b"PK\x03\x04")
            || bytes.starts_with(b"PK\x05\x06")
            || bytes.starts_with(b"PK\x07\x08"))
    {
        return Some(ArchiveFormat::Zip);
    }

    // RAR4: 52 61 72 21 1A 07 00
    // RAR5: 52 61 72 21 1A 07 01 00
    if bytes.len() >= 7
        && bytes.starts_with(b"Rar!\x1A\x07")
        && (bytes[6] == 0x00 || (bytes.len() >= 8 && bytes[6] == 0x01 && bytes[7] == 0x00))
    {
        return Some(ArchiveFormat::Rar);
    }

    // 7-Zip: 37 7A BC AF 27 1C
    if bytes.len() >= 6 && bytes.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Some(ArchiveFormat::SevenZip);
    }

    None
}

/// Returns `true` if `path` has a dangerous executable/script extension that must never be
/// extracted.
#[must_use]
pub fn is_dangerous_executable(path: &str) -> bool {
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let Some((_, ext)) = file_name.rsplit_once('.') else {
        return false;
    };
    DANGEROUS_EXTENSIONS
        .iter()
        .any(|bad| ext.eq_ignore_ascii_case(bad))
}

/// Returns `true` if an archive entry is OS metadata junk (`__MACOSX/`, `.DS_Store`, `desktop.ini`,
/// `Thumbs.db`).
#[must_use]
pub fn is_ignored_metadata_path(normalized_rel: &str) -> bool {
    let mut segments = normalized_rel.split('/').filter(|s| !s.is_empty());
    let Some(first) = segments.next() else {
        return true;
    };
    if first.eq_ignore_ascii_case("__MACOSX") {
        return true;
    }
    let last = normalized_rel.rsplit('/').next().unwrap_or(normalized_rel);
    last.eq_ignore_ascii_case(".DS_Store")
        || last.eq_ignore_ascii_case("desktop.ini")
        || last.eq_ignore_ascii_case("thumbs.db")
        || last.starts_with("._")
}

/// Validates and normalizes an archive entry path against Zip-Slip, absolute paths, drive prefixes,
/// NUL bytes, and Windows reserved device names.
///
/// Returns `Ok(None)` when the path should be silently ignored (empty, root `.`, or OS junk).
pub fn sanitize_archive_path(raw: &str) -> Result<Option<(String, PathBuf)>, SecurityViolation> {
    if raw.contains('\0') {
        return Err(SecurityViolation::PathTraversal(raw.to_string()));
    }

    let unified = raw.replace('\\', "/");

    // Reject leading slashes or UNC paths or Windows drive prefixes (e.g. `C:foo`, `/etc/passwd`)
    if unified.starts_with('/') {
        return Err(SecurityViolation::PathTraversal(raw.to_string()));
    }
    let bytes = unified.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(SecurityViolation::PathTraversal(raw.to_string()));
    }

    let mut clean_segments: Vec<String> = Vec::new();
    for segment in unified.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(SecurityViolation::PathTraversal(raw.to_string()));
        }
        if segment.contains(':') {
            return Err(SecurityViolation::PathTraversal(raw.to_string()));
        }

        // Check Windows reserved device names (including `CON.txt`, `nul.blk`, etc.).
        let trimmed_check = segment.trim_end_matches(['.', ' ']);
        let stem = trimmed_check.split('.').next().unwrap_or(trimmed_check);
        if WINDOWS_RESERVED_NAMES
            .iter()
            .any(|res| stem.eq_ignore_ascii_case(res))
        {
            return Err(SecurityViolation::ReservedWindowsName(raw.to_string()));
        }

        clean_segments.push(segment.to_string());
    }

    if clean_segments.is_empty() {
        return Ok(None);
    }

    let normalized = clean_segments.join("/");
    if is_ignored_metadata_path(&normalized) {
        return Ok(None);
    }

    let mut rel_path = PathBuf::new();
    for seg in &clean_segments {
        rel_path.push(seg);
    }

    // Double-check via Rust's own Path::components().
    if rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(SecurityViolation::PathTraversal(raw.to_string()));
    }

    Ok(Some((normalized, rel_path)))
}

/// Extracts or stages any supported input (`.zip`, `.rar`, `.7z`, raw directory, or single file)
/// into a temporary workspace with all security guards and single-level nested archive unwrapping
/// applied.
pub fn extract_source(path: &Path, budget: ExtractBudget) -> Result<ExtractedSource, ModsError> {
    extract_source_in_dir(path, None, budget)
}

/// Same as [`extract_source`], but when `staging_parent` is `Some(dir)`, creates temporary
/// extraction directories inside `dir` (e.g. `<data_root>/library/.staging`) so extracted files
/// land on the same volume as the managed library and can be moved with zero byte copying.
pub fn extract_source_in_dir(
    path: &Path,
    staging_parent: Option<&Path>,
    budget: ExtractBudget,
) -> Result<ExtractedSource, ModsError> {
    let format = detect_source_format(path)?;
    extract_source_inner(path, format, staging_parent, budget, 0)
}

fn create_staging_temp_dir(
    staging_parent: Option<&Path>,
    err_path: &Path,
) -> Result<TempDir, ModsError> {
    if let Some(dir) = staging_parent {
        fs::create_dir_all(dir).map_err(|e| ModsError::io(dir, e))?;
        TempDir::new_in(dir).map_err(|e| ModsError::io(dir, e))
    } else {
        TempDir::new().map_err(|e| ModsError::io(err_path, e))
    }
}

fn extract_source_inner(
    path: &Path,
    format: ArchiveFormat,
    staging_parent: Option<&Path>,
    budget: ExtractBudget,
    depth: usize,
) -> Result<ExtractedSource, ModsError> {
    match format {
        ArchiveFormat::Directory => {
            let scanned = scan_raw_directory(path, budget)?;
            if depth < budget.max_nested_depth && !has_direct_mod_payload(&scanned.files) {
                let nested_archives: Vec<&ExtractedFile> = scanned
                    .files
                    .iter()
                    .filter(|f| is_archive_file_by_magic(&f.disk_path))
                    .collect();
                if !nested_archives.is_empty() {
                    return unwrap_nested_archives(
                        path,
                        ArchiveFormat::Directory,
                        &scanned.files,
                        &nested_archives,
                        scanned.stripped_executables.clone(),
                        staging_parent,
                        budget,
                        depth,
                    );
                }
            }
            Ok(scanned)
        }
        ArchiveFormat::SingleFile => stage_single_file(path, staging_parent),
        ArchiveFormat::Zip | ArchiveFormat::Rar | ArchiveFormat::SevenZip => {
            let temp_dir = create_staging_temp_dir(staging_parent, path)?;
            let root = temp_dir.path().to_path_buf();

            let mut stripped_executables = Vec::new();
            let mut extracted_files = Vec::new();

            match format {
                ArchiveFormat::Zip => {
                    extract_zip(
                        path,
                        &root,
                        budget,
                        &mut extracted_files,
                        &mut stripped_executables,
                    )?;
                }
                ArchiveFormat::Rar => {
                    extract_rar(
                        path,
                        &root,
                        budget,
                        &mut extracted_files,
                        &mut stripped_executables,
                    )?;
                }
                ArchiveFormat::SevenZip => {
                    extract_7z(
                        path,
                        &root,
                        budget,
                        &mut extracted_files,
                        &mut stripped_executables,
                    )?;
                }
                _ => unreachable!(),
            }

            extracted_files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
            stripped_executables.sort();

            // Single-level nested archive inspection (depth <= max_nested_depth):
            // supports BOTH single inner archive (e.g. `#9603`) and multi-archive bundles,
            // preserving any outer preview images as fallback covers.
            if depth < budget.max_nested_depth && !has_direct_mod_payload(&extracted_files) {
                let nested_archives: Vec<&ExtractedFile> = extracted_files
                    .iter()
                    .filter(|f| is_archive_file_by_magic(&f.disk_path))
                    .collect();

                if !nested_archives.is_empty() {
                    return unwrap_nested_archives(
                        path,
                        format,
                        &extracted_files,
                        &nested_archives,
                        stripped_executables,
                        staging_parent,
                        budget,
                        depth,
                    );
                }
            }

            Ok(ExtractedSource {
                _temp_dir: Some(temp_dir),
                loc_pack_cache: OnceLock::new(),
                root_dir: root,
                source_path: path.to_path_buf(),
                format,
                files: extracted_files,
                stripped_executables,
                unwrapped_nested_archive: None,
                unwrapped_nested_archives: Vec::new(),
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn unwrap_nested_archives(
    outer_path: &Path,
    outer_format: ArchiveFormat,
    outer_files: &[ExtractedFile],
    nested_archives: &[&ExtractedFile],
    mut outer_stripped: Vec<String>,
    staging_parent: Option<&Path>,
    budget: ExtractBudget,
    depth: usize,
) -> Result<ExtractedSource, ModsError> {
    let outer_previews: Vec<&ExtractedFile> = outer_files
        .iter()
        .filter(|f| is_preview_image_filename(&f.relative_path))
        .collect();

    if nested_archives.len() == 1 {
        let inner = nested_archives[0];
        let inner_name = inner.relative_path.clone();
        let inner_format = detect_source_format(&inner.disk_path)?;
        let mut inner_source = extract_source_inner(
            &inner.disk_path,
            inner_format,
            staging_parent,
            budget,
            depth + 1,
        )?;
        // Preserve outer preview image as a fallback cover when the inner archive has none.
        let inner_has_preview = inner_source
            .files
            .iter()
            .any(|f| is_preview_image_filename(&f.relative_path));
        if !inner_has_preview
            && let Some(preview) = outer_previews.first()
            && let Some(fname) = preview.relative_path.rsplit('/').next()
        {
            let dst = inner_source.root_dir.join(fname);
            if !dst.exists()
                && let Ok(copied) = fs::copy(&preview.disk_path, &dst)
            {
                inner_source.files.push(ExtractedFile {
                    relative_path: fname.to_owned(),
                    disk_path: dst,
                    byte_size: copied,
                });
                inner_source
                    .files
                    .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
            }
        }

        inner_source.source_path = outer_path.to_path_buf();
        inner_source.format = outer_format;
        inner_source.stripped_executables.extend(outer_stripped);
        inner_source.stripped_executables.sort();
        inner_source.unwrapped_nested_archive = Some(inner_name.clone());
        inner_source.unwrapped_nested_archives = vec![inner_name];
        return Ok(inner_source);
    }

    // Multiple nested archives: extract each into `<combined_root>/<inner_stem>/...` under the
    // shared security budget so each archive remains an isolated variant/subtree.
    let combined_temp = create_staging_temp_dir(staging_parent, outer_path)?;
    let combined_root = combined_temp.path().to_path_buf();
    let mut combined_files: Vec<ExtractedFile> = Vec::new();
    let mut unwrapped_names: Vec<String> = Vec::with_capacity(nested_archives.len());
    let mut used_stems: HashSet<String> = HashSet::new();
    let mut remaining_files = budget.max_files;
    let mut remaining_bytes = budget.max_total_bytes;

    for (idx, inner) in nested_archives.iter().enumerate() {
        let inner_format = detect_source_format(&inner.disk_path)?;
        let sub_budget = ExtractBudget {
            max_files: remaining_files,
            max_total_bytes: remaining_bytes,
            max_nested_depth: depth + 1,
        };
        let sub_stem_raw = Path::new(&inner.relative_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("archive");
        let mut sub_stem = sub_stem_raw.to_owned();
        if !used_stems.insert(sub_stem.to_ascii_lowercase()) {
            sub_stem = format!("{sub_stem_raw}_{idx}");
            used_stems.insert(sub_stem.to_ascii_lowercase());
        }

        let sub_dest = combined_root.join(&sub_stem);
        fs::create_dir_all(&sub_dest).map_err(|e| ModsError::io(&sub_dest, e))?;
        let mut sub_files = Vec::new();
        let mut sub_stripped = Vec::new();

        match inner_format {
            ArchiveFormat::Zip => extract_zip(
                &inner.disk_path,
                &sub_dest,
                sub_budget,
                &mut sub_files,
                &mut sub_stripped,
            )?,
            ArchiveFormat::Rar => extract_rar(
                &inner.disk_path,
                &sub_dest,
                sub_budget,
                &mut sub_files,
                &mut sub_stripped,
            )?,
            ArchiveFormat::SevenZip => extract_7z(
                &inner.disk_path,
                &sub_dest,
                sub_budget,
                &mut sub_files,
                &mut sub_stripped,
            )?,
            _ => continue,
        }

        let sub_bytes: u64 = sub_files.iter().map(|f| f.byte_size).sum();
        remaining_files = remaining_files.saturating_sub(sub_files.len());
        remaining_bytes = remaining_bytes.saturating_sub(sub_bytes);
        outer_stripped.extend(sub_stripped);
        unwrapped_names.push(inner.relative_path.clone());

        for f in sub_files {
            combined_files.push(ExtractedFile {
                relative_path: format!("{sub_stem}/{}", f.relative_path),
                disk_path: f.disk_path,
                byte_size: f.byte_size,
            });
        }
    }

    // Carry over outer preview image if none of the inner archives supplied one.
    let combined_has_preview = combined_files
        .iter()
        .any(|f| is_preview_image_filename(&f.relative_path));
    if !combined_has_preview
        && let Some(preview) = outer_previews.first()
        && let Some(fname) = preview.relative_path.rsplit('/').next()
    {
        let dst = combined_root.join(fname);
        if !dst.exists()
            && let Ok(copied) = fs::copy(&preview.disk_path, &dst)
        {
            combined_files.push(ExtractedFile {
                relative_path: fname.to_owned(),
                disk_path: dst,
                byte_size: copied,
            });
        }
    }

    combined_files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    outer_stripped.sort();

    Ok(ExtractedSource {
        _temp_dir: Some(combined_temp),
        loc_pack_cache: OnceLock::new(),
        root_dir: combined_root,
        source_path: outer_path.to_path_buf(),
        format: outer_format,
        files: combined_files,
        stripped_executables: outer_stripped,
        unwrapped_nested_archive: unwrapped_names.first().cloned(),
        unwrapped_nested_archives: unwrapped_names,
    })
}

fn is_preview_image_filename(rel: &str) -> bool {
    let lower = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
}

fn classify_archive_error(path: &Path, message: String) -> ModsError {
    let lower = message.to_ascii_lowercase();
    if lower.contains("password")
        || lower.contains("encrypted")
        || lower.contains("bad password")
        || lower.contains("wrong password")
    {
        return ModsError::PasswordProtected(path.to_path_buf());
    }
    if lower.contains("missing volume")
        || lower.contains("next volume")
        || lower.contains("multi-volume")
        || lower.contains("part") && lower.contains("volume")
    {
        return ModsError::MultiVolumeIncomplete(path.to_path_buf());
    }
    ModsError::ArchiveCorrupt {
        path: path.to_path_buf(),
        message,
    }
}

fn has_direct_mod_payload(files: &[ExtractedFile]) -> bool {
    files.iter().any(|f| {
        let lower = f.relative_path.to_ascii_lowercase();
        lower.ends_with(".blk")
            || lower.ends_with(".bank")
            || lower.ends_with(".dds")
            || lower.ends_with(".tga")
            || lower.ends_with(".csv")
            || lower.ends_with("/pack.json")
            || lower == "pack.json"
    })
}

fn is_archive_file_by_magic(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 16];
    let Ok(n) = f.read(&mut header) else {
        return false;
    };
    detect_archive_magic(&header[..n]).is_some()
}

fn stage_single_file(
    path: &Path,
    staging_parent: Option<&Path>,
) -> Result<ExtractedSource, ModsError> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ModsError::UnsupportedFormat(path.to_path_buf()))?;

    let Some((normalized, rel_path)) = sanitize_archive_path(file_name)? else {
        return Err(ModsError::UnsupportedFormat(path.to_path_buf()));
    };

    if is_dangerous_executable(&normalized) {
        let temp_dir = create_staging_temp_dir(staging_parent, path)?;
        return Ok(ExtractedSource {
            root_dir: temp_dir.path().to_path_buf(),
            _temp_dir: Some(temp_dir),
            loc_pack_cache: OnceLock::new(),
            source_path: path.to_path_buf(),
            format: ArchiveFormat::SingleFile,
            files: Vec::new(),
            stripped_executables: vec![normalized],
            unwrapped_nested_archive: None,
            unwrapped_nested_archives: Vec::new(),
        });
    }

    let temp_dir = create_staging_temp_dir(staging_parent, path)?;
    let dest = temp_dir.path().join(&rel_path);
    let byte_size = fs::copy(path, &dest).map_err(|e| ModsError::io(path, e))?;

    Ok(ExtractedSource {
        root_dir: temp_dir.path().to_path_buf(),
        _temp_dir: Some(temp_dir),
        loc_pack_cache: OnceLock::new(),
        source_path: path.to_path_buf(),
        format: ArchiveFormat::SingleFile,
        files: vec![ExtractedFile {
            relative_path: normalized,
            disk_path: dest,
            byte_size,
        }],
        stripped_executables: Vec::new(),
        unwrapped_nested_archive: None,
        unwrapped_nested_archives: Vec::new(),
    })
}

fn scan_raw_directory(root: &Path, budget: ExtractBudget) -> Result<ExtractedSource, ModsError> {
    let mut files = Vec::new();
    let mut stripped_executables = Vec::new();
    let mut total_bytes = 0u64;

    walk_directory_safe(
        root,
        root,
        budget,
        &mut files,
        &mut stripped_executables,
        &mut total_bytes,
    )?;

    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    stripped_executables.sort();

    Ok(ExtractedSource {
        _temp_dir: None,
        loc_pack_cache: OnceLock::new(),
        root_dir: root.to_path_buf(),
        source_path: root.to_path_buf(),
        format: ArchiveFormat::Directory,
        files,
        stripped_executables,
        unwrapped_nested_archive: None,
        unwrapped_nested_archives: Vec::new(),
    })
}

fn walk_directory_safe(
    root: &Path,
    current: &Path,
    budget: ExtractBudget,
    files: &mut Vec<ExtractedFile>,
    stripped_executables: &mut Vec<String>,
    total_bytes: &mut u64,
) -> Result<(), ModsError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(current)
        .map_err(|e| ModsError::io(current, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        let meta = fs::symlink_metadata(&path).map_err(|e| ModsError::io(&path, e))?;
        if meta.file_type().is_symlink() {
            return Err(SecurityViolation::SymlinkEscape(path.display().to_string()).into());
        }

        let rel = path
            .strip_prefix(root)
            .map_err(|_| SecurityViolation::PathTraversal(path.display().to_string()))?;
        let rel_str = rel.to_string_lossy();
        let Some((normalized, _)) = sanitize_archive_path(&rel_str)? else {
            continue;
        };

        if meta.is_dir() {
            walk_directory_safe(
                root,
                &path,
                budget,
                files,
                stripped_executables,
                total_bytes,
            )?;
        } else if meta.is_file() {
            if is_dangerous_executable(&normalized) {
                stripped_executables.push(normalized);
                continue;
            }
            if files.len() + 1 > budget.max_files {
                return Err(SecurityViolation::FileCountLimitExceeded {
                    count: files.len() + 1,
                    limit: budget.max_files,
                }
                .into());
            }
            let size = meta.len();
            *total_bytes = total_bytes.saturating_add(size);
            if *total_bytes > budget.max_total_bytes {
                return Err(SecurityViolation::ByteBudgetExceeded {
                    bytes: *total_bytes,
                    limit: budget.max_total_bytes,
                }
                .into());
            }
            files.push(ExtractedFile {
                relative_path: normalized,
                disk_path: path,
                byte_size: size,
            });
        }
    }
    Ok(())
}

/// Decodes a ZIP entry's filename with full encoding fallback:
/// 1. Info-ZIP Unicode Path Extra Field (`0x7075`) with verified CRC-32
/// 2. Strict UTF-8 (covers General Purpose Bit 11 UTF-8 and unflagged UTF-8)
/// 3. `encoding_rs::GB18030` (covers Windows Explorer / Bandizip / 7-Zip Chinese ZIPs)
fn decode_zip_entry_name<R: Read>(file: &zip::read::ZipFile<'_, R>) -> String {
    let raw = file.name_raw();

    for extra in file.extra_data_fields() {
        if let ExtraField::UnicodePath(u) = extra
            && let Ok(valid_bytes) = u.clone().unwrap_valid(raw)
            && let Ok(utf8) = std::str::from_utf8(&valid_bytes)
        {
            return utf8.to_string();
        }
    }

    if let Ok(utf8) = std::str::from_utf8(raw) {
        return utf8.to_string();
    }

    let (decoded, _, _) = GB18030.decode(raw);
    decoded.into_owned()
}

fn ensure_parent_dir(parent: &Path, created_dirs: &mut HashSet<PathBuf>) -> Result<(), ModsError> {
    if !created_dirs.contains(parent) {
        fs::create_dir_all(parent).map_err(|e| ModsError::io(parent, e))?;
        created_dirs.insert(parent.to_path_buf());
    }
    Ok(())
}

fn extract_zip(
    archive_path: &Path,
    dest_root: &Path,
    budget: ExtractBudget,
    extracted_files: &mut Vec<ExtractedFile>,
    stripped_executables: &mut Vec<String>,
) -> Result<(), ModsError> {
    let file = File::open(archive_path).map_err(|e| ModsError::io(archive_path, e))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| classify_archive_error(archive_path, e.to_string()))?;

    let mut total_bytes = 0u64;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(dest_root.to_path_buf());

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| classify_archive_error(archive_path, e.to_string()))?;

        let decoded_name = decode_zip_entry_name(&entry);

        if entry.is_symlink() {
            return Err(SecurityViolation::SymlinkEscape(decoded_name).into());
        }

        let Some((normalized, rel_path)) = sanitize_archive_path(&decoded_name)? else {
            continue;
        };

        if entry.is_dir() {
            continue;
        }

        if is_dangerous_executable(&normalized) {
            stripped_executables.push(normalized);
            continue;
        }

        if extracted_files.len() + 1 > budget.max_files {
            return Err(SecurityViolation::FileCountLimitExceeded {
                count: extracted_files.len() + 1,
                limit: budget.max_files,
            }
            .into());
        }

        // Pre-check declared size before allocating/extracting.
        let declared_total = total_bytes.saturating_add(entry.size());
        if declared_total > budget.max_total_bytes {
            return Err(SecurityViolation::ByteBudgetExceeded {
                bytes: declared_total,
                limit: budget.max_total_bytes,
            }
            .into());
        }

        let out_path = dest_root.join(&rel_path);
        if let Some(parent) = out_path.parent() {
            ensure_parent_dir(parent, &mut created_dirs)?;
        }

        let written = copy_bounded(
            &mut entry,
            &out_path,
            &mut total_bytes,
            budget.max_total_bytes,
        )?;

        extracted_files.push(ExtractedFile {
            relative_path: normalized,
            disk_path: out_path,
            byte_size: written,
        });
    }

    Ok(())
}

fn extract_rar(
    archive_path: &Path,
    dest_root: &Path,
    budget: ExtractBudget,
    extracted_files: &mut Vec<ExtractedFile>,
    stripped_executables: &mut Vec<String>,
) -> Result<(), ModsError> {
    let mut cursor = unrar::Archive::new(archive_path)
        .open_for_processing()
        .map_err(|e| classify_archive_error(archive_path, e.to_string()))?;

    let mut total_bytes = 0u64;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(dest_root.to_path_buf());

    while let Some(header_cursor) = cursor
        .read_header()
        .map_err(|e| classify_archive_error(archive_path, e.to_string()))?
    {
        let entry = header_cursor.entry();
        let raw_name = entry.filename.to_string_lossy().into_owned();
        let is_dir = entry.is_directory();
        let unpacked_size = entry.unpacked_size;
        let file_attr = entry.file_attr;

        // Detect Windows reparse point / Unix symlink attribute flags in RAR headers.
        const WIN_REPARSE_POINT: u32 = 0x0400;
        const UNIX_SYMLINK_MASK: u32 = 0o170000;
        const UNIX_SYMLINK_VAL: u32 = 0o120000;
        if (file_attr & WIN_REPARSE_POINT) != 0
            || (file_attr > 0xFFFF && ((file_attr >> 16) & UNIX_SYMLINK_MASK) == UNIX_SYMLINK_VAL)
        {
            return Err(SecurityViolation::SymlinkEscape(raw_name).into());
        }

        let sanitized = sanitize_archive_path(&raw_name)?;
        let Some((normalized, rel_path)) = sanitized else {
            cursor = header_cursor
                .skip()
                .map_err(|e| ModsError::ArchiveCorrupt {
                    path: archive_path.to_path_buf(),
                    message: e.to_string(),
                })?;
            continue;
        };

        if is_dir {
            cursor = header_cursor
                .skip()
                .map_err(|e| ModsError::ArchiveCorrupt {
                    path: archive_path.to_path_buf(),
                    message: e.to_string(),
                })?;
            continue;
        }

        if is_dangerous_executable(&normalized) {
            stripped_executables.push(normalized);
            cursor = header_cursor
                .skip()
                .map_err(|e| ModsError::ArchiveCorrupt {
                    path: archive_path.to_path_buf(),
                    message: e.to_string(),
                })?;
            continue;
        }

        if extracted_files.len() + 1 > budget.max_files {
            return Err(SecurityViolation::FileCountLimitExceeded {
                count: extracted_files.len() + 1,
                limit: budget.max_files,
            }
            .into());
        }

        let projected = total_bytes.saturating_add(unpacked_size);
        if projected > budget.max_total_bytes {
            return Err(SecurityViolation::ByteBudgetExceeded {
                bytes: projected,
                limit: budget.max_total_bytes,
            }
            .into());
        }

        let out_path = dest_root.join(&rel_path);
        if let Some(parent) = out_path.parent() {
            ensure_parent_dir(parent, &mut created_dirs)?;
        }

        cursor = header_cursor
            .extract_to(&out_path)
            .map_err(|e| classify_archive_error(archive_path, e.to_string()))?;

        let actual_size = fs::metadata(&out_path)
            .map(|m| m.len())
            .unwrap_or(unpacked_size);
        total_bytes = total_bytes.saturating_add(actual_size);
        if total_bytes > budget.max_total_bytes {
            let _ = fs::remove_file(&out_path);
            return Err(SecurityViolation::ByteBudgetExceeded {
                bytes: total_bytes,
                limit: budget.max_total_bytes,
            }
            .into());
        }

        extracted_files.push(ExtractedFile {
            relative_path: normalized,
            disk_path: out_path,
            byte_size: actual_size,
        });
    }

    Ok(())
}

fn extract_7z(
    archive_path: &Path,
    dest_root: &Path,
    budget: ExtractBudget,
    extracted_files: &mut Vec<ExtractedFile>,
    stripped_executables: &mut Vec<String>,
) -> Result<(), ModsError> {
    let mut total_bytes = 0u64;
    let mut first_error: Option<ModsError> = None;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(dest_root.to_path_buf());

    let res = sevenz_rust2::decompress_file_with_extract_fn(
        archive_path,
        dest_root,
        |entry, reader, _default_dest| {
            let raw_name = entry.name();
            if entry.is_directory() {
                return Ok(true);
            }

            // Detect Unix symlink mode if present in Windows/Unix attributes.
            const UNIX_SYMLINK_MASK: u32 = 0o170000;
            const UNIX_SYMLINK_VAL: u32 = 0o120000;
            if entry.has_windows_attributes
                && (((entry.windows_attributes >> 16) & UNIX_SYMLINK_MASK) == UNIX_SYMLINK_VAL
                    || (entry.windows_attributes & 0x0400) != 0)
            {
                first_error = Some(SecurityViolation::SymlinkEscape(raw_name.to_string()).into());
                return Ok(false);
            }

            let sanitized = match sanitize_archive_path(raw_name) {
                Ok(v) => v,
                Err(sec) => {
                    first_error = Some(sec.into());
                    return Ok(false);
                }
            };

            let Some((normalized, rel_path)) = sanitized else {
                // Drain entry to keep solid stream aligned
                let _ = io::copy(reader, &mut io::sink());
                return Ok(true);
            };

            if is_dangerous_executable(&normalized) {
                stripped_executables.push(normalized);
                let _ = io::copy(reader, &mut io::sink());
                return Ok(true);
            }

            if extracted_files.len() + 1 > budget.max_files {
                first_error = Some(
                    SecurityViolation::FileCountLimitExceeded {
                        count: extracted_files.len() + 1,
                        limit: budget.max_files,
                    }
                    .into(),
                );
                return Ok(false);
            }

            let projected = total_bytes.saturating_add(entry.size());
            if projected > budget.max_total_bytes {
                first_error = Some(
                    SecurityViolation::ByteBudgetExceeded {
                        bytes: projected,
                        limit: budget.max_total_bytes,
                    }
                    .into(),
                );
                return Ok(false);
            }

            let out_path = dest_root.join(&rel_path);
            if let Some(parent) = out_path.parent()
                && let Err(e) = ensure_parent_dir(parent, &mut created_dirs)
            {
                first_error = Some(e);
                return Ok(false);
            }

            match copy_bounded(reader, &out_path, &mut total_bytes, budget.max_total_bytes) {
                Ok(written) => {
                    extracted_files.push(ExtractedFile {
                        relative_path: normalized,
                        disk_path: out_path,
                        byte_size: written,
                    });
                    Ok(true)
                }
                Err(e) => {
                    first_error = Some(e);
                    Ok(false)
                }
            }
        },
    );

    if let Some(err) = first_error {
        return Err(err);
    }

    res.map_err(|e| classify_archive_error(archive_path, e.to_string()))?;

    Ok(())
}

fn copy_bounded<R: Read + ?Sized>(
    reader: &mut R,
    out_path: &Path,
    total_bytes: &mut u64,
    max_total_bytes: u64,
) -> Result<u64, ModsError> {
    let mut out = File::create(out_path).map_err(|e| ModsError::io(out_path, e))?;
    let mut buf = [0u8; COPY_BUF_SIZE];
    let mut written = 0u64;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| ModsError::io(out_path, e))?;
        if n == 0 {
            break;
        }
        *total_bytes = total_bytes.saturating_add(n as u64);
        if *total_bytes > max_total_bytes {
            drop(out);
            let _ = fs::remove_file(out_path);
            return Err(SecurityViolation::ByteBudgetExceeded {
                bytes: *total_bytes,
                limit: max_total_bytes,
            }
            .into());
        }
        out.write_all(&buf[..n])
            .map_err(|e| ModsError::io(out_path, e))?;
        written += n as u64;
    }

    Ok(written)
}
