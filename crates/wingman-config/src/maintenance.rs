//! Maintenance utilities: SHA-256 verification, `SHA256SUMS` parsing, config & localization
//! workspace `.zip` backup/restore with Zip-Slip protection, and sanitized diagnostics bundles.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::atomic::{atomic_write_with_backup, backup_path_for, unix_timestamp_secs};
use crate::error::ConfigError;
use crate::ledger::DeploymentLedger;
use crate::paths::DataPaths;
use crate::settings::{CONFIG_SCHEMA_VERSION, LocalMachineConfig, SyncableConfig};

/// Placeholder substituted for sensitive OS usernames in exported diagnostics.
pub const REDACTED_TOKEN: &str = "<REDACTED>";

/// Maximum uncompressed size allowed for a single entry when restoring a config backup zip (64 MiB).
const MAX_BACKUP_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum total uncompressed size allowed across all entries in a config backup zip (256 MiB).
const MAX_BACKUP_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum number of recent `.log` files bundled into a diagnostics zip.
const MAX_DIAGNOSTICS_LOG_FILES: usize = 5;
/// Maximum tail bytes read per `.log` file in a diagnostics zip (256 KiB).
const MAX_DIAGNOSTICS_LOG_TAIL_BYTES: usize = 256 * 1024;

// ---------------------------------------------------------------------------
// SHA-256 verification & SHA256SUMS parsing
// ---------------------------------------------------------------------------

/// Computes the lowercase hexadecimal SHA-256 digest of a file on disk using streaming I/O.
pub fn compute_file_sha256(path: &Path) -> Result<String, ConfigError> {
    let mut file = File::open(path).map_err(|e| ConfigError::io(path, e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| ConfigError::io(path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(encode_hex_lower(&digest))
}

/// Verifies that the file at `path` matches `expected_hex` (case-insensitive 64-char SHA-256 hex).
///
/// Returns `Ok(false)` if `expected_hex` is malformed or does not match the file's digest.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<bool, ConfigError> {
    let normalized = expected_hex.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&normalized) {
        return Ok(false);
    }
    let actual = compute_file_sha256(path)?;
    Ok(constant_time_eq(actual.as_bytes(), normalized.as_bytes()))
}

/// Parses a `SHA256SUMS` manifest into a map of `filename -> lowercase_sha256_hex`.
///
/// Supports:
/// - GNU/coreutils format: `<64-hex>  <filename>` and `<64-hex> *<filename>`
/// - Single-space separator: `<64-hex> <filename>`
/// - BSD format: `SHA256 (<filename>) = <64-hex>`
/// - Optional leading UTF-8 BOM, blank lines, and `#` comments
#[must_use]
pub fn parse_sha256sums(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);

    for raw_line in stripped.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        // BSD format: SHA256 (filename) = <64-hex>
        if let Some(rest) = line
            .strip_prefix("SHA256 (")
            .or_else(|| line.strip_prefix("SHA256("))
            && let Some((name, hash_part)) = rest.rsplit_once(") = ")
        {
            let filename = name.trim();
            let hash = hash_part.trim().to_ascii_lowercase();
            if !filename.is_empty() && is_valid_sha256_hex(&hash) {
                map.insert(filename.to_owned(), hash);
            }
            continue;
        }

        // GNU format: <64-hex>  <filename>  or  <64-hex> *<filename>
        let Some((hash_raw, rest)) = split_once_whitespace(line) else {
            continue;
        };
        let hash = hash_raw.to_ascii_lowercase();
        if !is_valid_sha256_hex(&hash) {
            continue;
        }
        let rest_trimmed = rest.trim_start();
        let filename = rest_trimmed
            .strip_prefix('*')
            .unwrap_or(rest_trimmed)
            .trim();
        if !filename.is_empty() {
            map.insert(filename.to_owned(), hash);
        }
    }

    map
}

fn split_once_whitespace(s: &str) -> Option<(&str, &str)> {
    let idx = s.find(|c: char| c.is_ascii_whitespace())?;
    Some((&s[..idx], &s[idx..]))
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// Config & localization workspace backup/restore (.zip)
// ---------------------------------------------------------------------------

/// Options controlling what files are included when exporting a config backup `.zip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupExportOptions {
    /// Whether to include machine-local `local.toml` in the backup archive (default: `true`).
    #[serde(default = "default_true")]
    pub include_local_config: bool,
}

impl Default for BackupExportOptions {
    fn default() -> Self {
        Self {
            include_local_config: true,
        }
    }
}

/// Options controlling what files are restored when importing a config backup `.zip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupImportOptions {
    /// Whether to restore `local.toml` if present in the backup archive (default: `true`).
    #[serde(default = "default_true")]
    pub include_local_config: bool,
}

impl Default for BackupImportOptions {
    fn default() -> Self {
        Self {
            include_local_config: true,
        }
    }
}

/// Summary returned after exporting a configuration backup `.zip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupExportReport {
    /// Output `.zip` archive path.
    pub archive_path: PathBuf,
    /// Relative entry names bundled inside the archive.
    pub exported_files: Vec<String>,
    /// Total uncompressed bytes written across all bundled files.
    pub total_bytes: u64,
}

/// Summary returned after restoring a configuration backup `.zip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupImportReport {
    /// Archive entry names that were restored onto disk.
    pub restored_files: Vec<String>,
    /// `.bak` files preserved from previously existing files before atomic replacement.
    pub backup_files_created: Vec<PathBuf>,
    /// Safe archive entries that were intentionally skipped (e.g. `manifest.json` or excluded `local.toml`).
    pub skipped_files: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupManifest {
    schema_version: u32,
    created_at_unix: u64,
    include_local_config: bool,
    files: Vec<String>,
}

/// Exports `settings.toml`, `local.toml` (when present), and `loc_workspaces/*.json` to `out_zip`.
pub fn export_config_backup_zip(
    data_paths: &DataPaths,
    out_zip: &Path,
) -> Result<BackupExportReport, ConfigError> {
    export_config_backup_zip_with_options(data_paths, out_zip, &BackupExportOptions::default())
}

/// Exports configuration and localization workspaces to `out_zip` with explicit [`BackupExportOptions`].
pub fn export_config_backup_zip_with_options(
    data_paths: &DataPaths,
    out_zip: &Path,
    options: &BackupExportOptions,
) -> Result<BackupExportReport, ConfigError> {
    let mut staged: Vec<(String, Vec<u8>)> = Vec::new();

    let settings_path = data_paths.settings_file();
    if settings_path.is_file() {
        let bytes = fs::read(&settings_path).map_err(|e| ConfigError::io(&settings_path, e))?;
        staged.push(("settings.toml".to_owned(), bytes));
    }

    if options.include_local_config {
        let local_path = data_paths.local_config_file();
        if local_path.is_file() {
            let bytes = fs::read(&local_path).map_err(|e| ConfigError::io(&local_path, e))?;
            staged.push(("local.toml".to_owned(), bytes));
        }
    }

    let loc_dir = data_paths.loc_workspaces_dir();
    if loc_dir.is_dir() {
        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        for dir_entry in fs::read_dir(&loc_dir).map_err(|e| ConfigError::io(&loc_dir, e))? {
            let dir_entry = dir_entry.map_err(|e| ConfigError::io(&loc_dir, e))?;
            let path = dir_entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if file_name.to_ascii_lowercase().ends_with(".json") {
                entries.push((format!("loc_workspaces/{file_name}"), path));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (arc_name, path) in entries {
            let bytes = fs::read(&path).map_err(|e| ConfigError::io(&path, e))?;
            staged.push((arc_name, bytes));
        }
    }

    let exported_files: Vec<String> = staged.iter().map(|(name, _)| name.clone()).collect();
    let total_bytes: u64 = staged.iter().map(|(_, b)| b.len() as u64).sum();

    let manifest = BackupManifest {
        schema_version: CONFIG_SCHEMA_VERSION,
        created_at_unix: unix_timestamp_secs(),
        include_local_config: options.include_local_config,
        files: exported_files.clone(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| ConfigError::Json {
        path: out_zip.to_path_buf(),
        source: e,
    })?;

    write_zip_atomically(out_zip, |writer| {
        let file_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer
            .start_file("manifest.json", file_opts)
            .map_err(|e| zip_err(out_zip, e))?;
        writer
            .write_all(&manifest_bytes)
            .map_err(|e| ConfigError::io(out_zip, e))?;

        for (name, bytes) in &staged {
            writer
                .start_file(name, file_opts)
                .map_err(|e| zip_err(out_zip, e))?;
            writer
                .write_all(bytes)
                .map_err(|e| ConfigError::io(out_zip, e))?;
        }
        Ok(())
    })?;

    Ok(BackupExportReport {
        archive_path: out_zip.to_path_buf(),
        exported_files,
        total_bytes,
    })
}

/// Restores `settings.toml`, `local.toml` (if present), and `loc_workspaces/*.json` from `zip_path`
/// into `data_paths` with Zip-Slip protection, schema validation, atomic writes, and `.bak` preservation.
pub fn import_config_backup_zip(
    zip_path: &Path,
    data_paths: &DataPaths,
) -> Result<BackupImportReport, ConfigError> {
    import_config_backup_zip_with_options(zip_path, data_paths, &BackupImportOptions::default())
}

/// Restores a configuration backup `.zip` with explicit [`BackupImportOptions`].
pub fn import_config_backup_zip_with_options(
    zip_path: &Path,
    data_paths: &DataPaths,
    options: &BackupImportOptions,
) -> Result<BackupImportReport, ConfigError> {
    let file = File::open(zip_path).map_err(|e| ConfigError::io(zip_path, e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| zip_err(zip_path, e))?;

    let mut staged_writes: Vec<(String, PathBuf, Vec<u8>)> = Vec::new();
    let mut skipped_files: Vec<String> = Vec::new();
    let mut total_uncompressed: u64 = 0;

    // Phase 1: Validate every entry in the archive (Zip-Slip, size limits, schema) before writing anything.
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).map_err(|e| zip_err(zip_path, e))?;
        let raw_name = entry.name().map_err(|e| zip_err(zip_path, e))?.into_owned();

        // Strict Zip-Slip check on both raw archive name and zip's enclosed_name().
        let clean_rel = sanitize_archive_entry_name(&raw_name)?;
        if entry.enclosed_name().is_none() {
            return Err(ConfigError::UnsafeArchiveEntry(raw_name));
        }

        if entry.is_dir() {
            continue;
        }

        let declared_size = entry.size();
        if declared_size > MAX_BACKUP_ENTRY_BYTES {
            return Err(ConfigError::InvalidBackupArchive {
                path: zip_path.to_path_buf(),
                reason: format!(
                    "entry '{raw_name}' exceeds maximum allowed size ({MAX_BACKUP_ENTRY_BYTES} bytes)"
                ),
            });
        }

        let mut bytes = Vec::new();
        let mut limited = (&mut entry).take(MAX_BACKUP_ENTRY_BYTES.saturating_add(1));
        limited
            .read_to_end(&mut bytes)
            .map_err(|e| ConfigError::io(zip_path, e))?;
        if bytes.len() as u64 > MAX_BACKUP_ENTRY_BYTES {
            return Err(ConfigError::InvalidBackupArchive {
                path: zip_path.to_path_buf(),
                reason: format!(
                    "entry '{raw_name}' decompressed beyond maximum allowed size ({MAX_BACKUP_ENTRY_BYTES} bytes)"
                ),
            });
        }
        total_uncompressed = total_uncompressed.saturating_add(bytes.len() as u64);
        if total_uncompressed > MAX_BACKUP_TOTAL_BYTES {
            return Err(ConfigError::InvalidBackupArchive {
                path: zip_path.to_path_buf(),
                reason: format!(
                    "backup archive exceeds maximum total uncompressed size ({MAX_BACKUP_TOTAL_BYTES} bytes)"
                ),
            });
        }

        match clean_rel.as_str() {
            "settings.toml" => {
                let text =
                    std::str::from_utf8(&bytes).map_err(|e| ConfigError::InvalidBackupArchive {
                        path: zip_path.to_path_buf(),
                        reason: format!("settings.toml is not valid UTF-8: {e}"),
                    })?;
                let parsed: SyncableConfig =
                    toml::from_str(text).map_err(|e| ConfigError::InvalidBackupArchive {
                        path: zip_path.to_path_buf(),
                        reason: format!("invalid settings.toml: {e}"),
                    })?;
                if parsed.schema_version > CONFIG_SCHEMA_VERSION {
                    return Err(ConfigError::UnsupportedSchemaVersion {
                        path: zip_path.to_path_buf(),
                        found: parsed.schema_version,
                        supported: CONFIG_SCHEMA_VERSION,
                    });
                }
                staged_writes.push((clean_rel, data_paths.settings_file(), bytes));
            }
            "local.toml" => {
                if !options.include_local_config {
                    skipped_files.push(clean_rel);
                    continue;
                }
                let text =
                    std::str::from_utf8(&bytes).map_err(|e| ConfigError::InvalidBackupArchive {
                        path: zip_path.to_path_buf(),
                        reason: format!("local.toml is not valid UTF-8: {e}"),
                    })?;
                let parsed: LocalMachineConfig =
                    toml::from_str(text).map_err(|e| ConfigError::InvalidBackupArchive {
                        path: zip_path.to_path_buf(),
                        reason: format!("invalid local.toml: {e}"),
                    })?;
                if parsed.schema_version > CONFIG_SCHEMA_VERSION {
                    return Err(ConfigError::UnsupportedSchemaVersion {
                        path: zip_path.to_path_buf(),
                        found: parsed.schema_version,
                        supported: CONFIG_SCHEMA_VERSION,
                    });
                }
                staged_writes.push((clean_rel, data_paths.local_config_file(), bytes));
            }
            "manifest.json" => {
                skipped_files.push(clean_rel);
            }
            other if other.starts_with("loc_workspaces/") => {
                let file_name = &other["loc_workspaces/".len()..];
                if file_name.is_empty()
                    || file_name.contains('/')
                    || !file_name.to_ascii_lowercase().ends_with(".json")
                {
                    skipped_files.push(clean_rel);
                    continue;
                }
                serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| {
                    ConfigError::InvalidBackupArchive {
                        path: zip_path.to_path_buf(),
                        reason: format!("invalid JSON in '{clean_rel}': {e}"),
                    }
                })?;
                let dest = data_paths.loc_workspaces_dir().join(file_name);
                staged_writes.push((clean_rel, dest, bytes));
            }
            _ => {
                skipped_files.push(clean_rel);
            }
        }
    }

    // Phase 2: Atomically write all validated files while preserving `.bak` backups.
    let mut restored_files = Vec::with_capacity(staged_writes.len());
    let mut backup_files_created = Vec::new();
    for (arc_name, dest, bytes) in staged_writes {
        let existed = dest.exists();
        atomic_write_with_backup(&dest, &bytes)?;
        if existed {
            let bak = backup_path_for(&dest);
            if bak.exists() {
                backup_files_created.push(bak);
            }
        }
        restored_files.push(arc_name);
    }

    Ok(BackupImportReport {
        restored_files,
        backup_files_created,
        skipped_files,
    })
}

/// Validates an archive entry path against Zip-Slip traversal, null bytes, absolute paths,
/// and Windows drive prefixes, returning a forward-slash normalized relative path.
fn sanitize_archive_entry_name(raw_name: &str) -> Result<String, ConfigError> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err(ConfigError::UnsafeArchiveEntry(raw_name.to_owned()));
    }
    let normalized = raw_name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(ConfigError::UnsafeArchiveEntry(raw_name.to_owned()));
    }
    // Reject Windows drive-letter prefixes such as `C:` or `C:/...` on all platforms.
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ConfigError::UnsafeArchiveEntry(raw_name.to_owned()));
    }

    let mut clean_parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." || part.contains(':') {
            return Err(ConfigError::UnsafeArchiveEntry(raw_name.to_owned()));
        }
        clean_parts.push(part);
    }

    // Double-check with std::path::Path components.
    let as_path = Path::new(&normalized);
    for comp in as_path.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {
                // Allow bare trailing slash on directory entries, reject explicit `.` segments above.
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ConfigError::UnsafeArchiveEntry(raw_name.to_owned()));
            }
        }
    }

    if clean_parts.is_empty() {
        return Err(ConfigError::UnsafeArchiveEntry(raw_name.to_owned()));
    }
    Ok(clean_parts.join("/"))
}

// ---------------------------------------------------------------------------
// Sanitized diagnostics bundle (.zip)
// ---------------------------------------------------------------------------

/// Supplemental runtime metadata included in an exported diagnostics bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsInfo {
    /// WT-Wingman application version (e.g. `0.1.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    /// Operating system summary (e.g. `Windows 11 24H2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_info: Option<String>,
    /// Detected War Thunder client version (e.g. `2.59.0.73`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_version: Option<String>,
    /// Detected War Thunder install source (e.g. `steam`, `gaijin`, `epic`, `manual`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_source: Option<String>,
    /// Additional key/value diagnostic annotations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
struct DiagnosticsEnvelope {
    generated_at_unix: u64,
    info: DiagnosticsInfo,
}

#[derive(Debug, Serialize)]
struct LedgerSummary {
    schema_version: u32,
    game_dir: Option<String>,
    user_sights_dir: Option<String>,
    active_playset_id: Option<String>,
    total_entries: usize,
    entries_by_surface: BTreeMap<String, usize>,
    managed_blk_entries_count: usize,
    managed_loc_mod_ids_count: usize,
}

/// Redacts OS usernames from Windows and Unix user-profile paths in arbitrary text
/// (including single-backslash, JSON/TOML double-backslash, and forward-slash forms).
///
/// Examples:
/// - `C:\Users\Alice\AppData\...` -> `C:\Users\<REDACTED>\AppData\...`
/// - `C:\\Users\\Alice\\Games` -> `C:\\Users\\<REDACTED>\\Games`
/// - `C:/Users/Alice/Documents` -> `C:/Users/<REDACTED>/Documents`
/// - `/home/alice/.config` -> `/home/<REDACTED>/.config`
#[must_use]
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if let Some((prefix_len, sep_char)) = match_user_dir_prefix(input, i) {
            out.push_str(&input[i..i + prefix_len]);
            let user_start = i + prefix_len;
            let user_end = find_username_end(input, user_start, sep_char);
            let username = &input[user_start..user_end];

            if username.is_empty() {
                i = user_start;
            } else {
                out.push_str(REDACTED_TOKEN);
                i = user_end;
            }
        } else {
            let ch = input[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }

    out
}

/// Checks whether `input[pos..]` begins with a user-home directory marker such as
/// `\\Users\\`, `\Users\`, `/Users/`, or `/home/` (case-insensitive for `Users`).
/// Returns `(marker_byte_len, separator_char)`.
fn match_user_dir_prefix(input: &str, pos: usize) -> Option<(usize, char)> {
    let rem = &input[pos..];

    // Escaped TOML/JSON double-backslash: \\Users\\
    if rem.len() >= 9
        && rem.as_bytes()[0] == b'\\'
        && rem.as_bytes()[1] == b'\\'
        && rem.as_bytes()[2..7].eq_ignore_ascii_case(b"users")
        && rem.as_bytes()[7] == b'\\'
        && rem.as_bytes()[8] == b'\\'
    {
        return Some((9, '\\'));
    }

    // Standard Windows single-backslash: \Users\
    if rem.len() >= 7
        && rem.as_bytes()[0] == b'\\'
        && rem.as_bytes()[1..6].eq_ignore_ascii_case(b"users")
        && rem.as_bytes()[6] == b'\\'
    {
        return Some((7, '\\'));
    }

    // Forward-slash Windows / macOS: /Users/
    if rem.len() >= 7
        && rem.as_bytes()[0] == b'/'
        && rem.as_bytes()[1..6].eq_ignore_ascii_case(b"users")
        && rem.as_bytes()[6] == b'/'
    {
        return Some((7, '/'));
    }

    // Unix /home/
    if rem.len() >= 6 && rem.as_bytes()[0..6].eq_ignore_ascii_case(b"/home/") {
        return Some((6, '/'));
    }

    None
}

fn find_username_end(input: &str, start: usize, sep_char: char) -> usize {
    let rem = &input[start..];
    if rem.starts_with(REDACTED_TOKEN) {
        return start + REDACTED_TOKEN.len();
    }

    // Detect if this path is enclosed in double or single quotes so usernames containing spaces
    // (e.g. `"C:\Users\John Doe\Documents"`) are redacted as a single segment up to the next separator.
    let prefix_before = &input[..start];
    let in_double_quotes = prefix_before
        .rfind(['"', '\n', '\r'])
        .is_some_and(|idx| input.as_bytes()[idx] == b'"');

    let mut end = start;
    for (rel_idx, ch) in rem.char_indices() {
        let is_hard_stop = matches!(
            ch,
            '\\' | '/' | '"' | '\'' | '\r' | '\n' | '\t' | ',' | ';' | ')' | ']' | '}' | '>' | ':'
        );
        if is_hard_stop {
            return start + rel_idx;
        }
        if ch == ' ' {
            if in_double_quotes {
                // Allow space inside username only if a path separator follows before any quote/newline/colon.
                let after_space = &rem[rel_idx + 1..];
                let next_sep = after_space.find(sep_char);
                let next_break = after_space.find(['"', '\'', '\r', '\n', ':']);
                let has_sep_before_break = match (next_sep, next_break) {
                    (Some(s), Some(b)) => s < b,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                if !has_sep_before_break {
                    return start + rel_idx;
                }
            } else {
                return start + rel_idx;
            }
        }
        end = start + rel_idx + ch.len_utf8();
    }
    end
}

fn redact_diagnostics_info(info: &DiagnosticsInfo) -> DiagnosticsInfo {
    DiagnosticsInfo {
        app_version: info.app_version.as_deref().map(redact_sensitive_text),
        os_info: info.os_info.as_deref().map(redact_sensitive_text),
        game_version: info.game_version.as_deref().map(redact_sensitive_text),
        install_source: info.install_source.as_deref().map(redact_sensitive_text),
        extra: info
            .extra
            .iter()
            .map(|(k, v)| (k.clone(), redact_sensitive_text(v)))
            .collect(),
    }
}

/// Exports a sanitized diagnostics bundle `.zip` containing:
/// - `diagnostics.json` (redacted [`DiagnosticsInfo`])
/// - `settings.toml` (if present, sanitized)
/// - `local.toml` (if present, with OS usernames redacted in paths)
/// - `ledger_summary.json` (if `ledger.json` is present, summarized & redacted)
/// - `logs/*.log` (recent tails of up to 5 `.log` files under `<data_paths>/logs`, redacted)
pub fn export_diagnostics_zip(
    data_paths: &DataPaths,
    extra_info: &DiagnosticsInfo,
    out_zip: &Path,
) -> Result<PathBuf, ConfigError> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();

    // 1. diagnostics.json
    let envelope = DiagnosticsEnvelope {
        generated_at_unix: unix_timestamp_secs(),
        info: redact_diagnostics_info(extra_info),
    };
    let diag_bytes = serde_json::to_vec_pretty(&envelope).map_err(|e| ConfigError::Json {
        path: out_zip.to_path_buf(),
        source: e,
    })?;
    entries.push(("diagnostics.json".to_owned(), diag_bytes));

    // 2. settings.toml (sanitized)
    let settings_path = data_paths.settings_file();
    if settings_path.is_file() {
        let raw =
            fs::read_to_string(&settings_path).map_err(|e| ConfigError::io(&settings_path, e))?;
        let sanitized = redact_sensitive_text(&raw);
        entries.push(("settings.toml".to_owned(), sanitized.into_bytes()));
    }

    // 3. local.toml (redacted)
    let local_path = data_paths.local_config_file();
    if local_path.is_file() {
        let raw = fs::read_to_string(&local_path).map_err(|e| ConfigError::io(&local_path, e))?;
        let redacted = redact_sensitive_text(&raw);
        entries.push(("local.toml".to_owned(), redacted.into_bytes()));
    }

    // 4. ledger_summary.json
    let ledger_path = data_paths.ledger_file();
    if ledger_path.is_file() {
        let raw = fs::read(&ledger_path).map_err(|e| ConfigError::io(&ledger_path, e))?;
        let summary_bytes = match serde_json::from_slice::<DeploymentLedger>(&raw) {
            Ok(ledger) => {
                let mut by_surface: BTreeMap<String, usize> = BTreeMap::new();
                for entry in &ledger.entries {
                    let key = format!("{:?}", entry.surface);
                    *by_surface.entry(key).or_insert(0) += 1;
                }
                let summary = LedgerSummary {
                    schema_version: ledger.schema_version,
                    game_dir: ledger
                        .game_dir
                        .as_ref()
                        .map(|p| redact_sensitive_text(&p.to_string_lossy())),
                    user_sights_dir: ledger
                        .user_sights_dir
                        .as_ref()
                        .map(|p| redact_sensitive_text(&p.to_string_lossy())),
                    active_playset_id: ledger.active_playset_id,
                    total_entries: ledger.entries.len(),
                    entries_by_surface: by_surface,
                    managed_blk_entries_count: ledger.managed_blk_entries.len(),
                    managed_loc_mod_ids_count: ledger.managed_loc_mod_ids.len(),
                };
                serde_json::to_vec_pretty(&summary).map_err(|e| ConfigError::Json {
                    path: ledger_path.clone(),
                    source: e,
                })?
            }
            Err(err) => {
                let fallback = serde_json::json!({
                    "parse_error": redact_sensitive_text(&err.to_string()),
                });
                serde_json::to_vec_pretty(&fallback).map_err(|e| ConfigError::Json {
                    path: ledger_path.clone(),
                    source: e,
                })?
            }
        };
        entries.push(("ledger_summary.json".to_owned(), summary_bytes));
    }

    // 5. Recent logs/*.log tails (redacted)
    let logs_dir = data_paths.logs_dir();
    if logs_dir.is_dir() {
        let mut log_files: Vec<(SystemTime, String, PathBuf)> = Vec::new();
        for dir_entry in fs::read_dir(&logs_dir).map_err(|e| ConfigError::io(&logs_dir, e))? {
            let dir_entry = dir_entry.map_err(|e| ConfigError::io(&logs_dir, e))?;
            let path = dir_entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !file_name.to_ascii_lowercase().ends_with(".log") {
                continue;
            }
            let modified = dir_entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            log_files.push((modified, file_name.to_owned(), path));
        }

        // Most recently modified first, tie-broken deterministically by filename.
        log_files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        log_files.truncate(MAX_DIAGNOSTICS_LOG_FILES);

        for (_, file_name, path) in log_files {
            let tail = read_file_tail_utf8_lossy(&path, MAX_DIAGNOSTICS_LOG_TAIL_BYTES)?;
            let redacted = redact_sensitive_text(&tail);
            entries.push((format!("logs/{file_name}"), redacted.into_bytes()));
        }
    }

    write_zip_atomically(out_zip, |writer| {
        let file_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, bytes) in &entries {
            writer
                .start_file(name, file_opts)
                .map_err(|e| zip_err(out_zip, e))?;
            writer
                .write_all(bytes)
                .map_err(|e| ConfigError::io(out_zip, e))?;
        }
        Ok(())
    })?;

    Ok(out_zip.to_path_buf())
}

fn read_file_tail_utf8_lossy(path: &Path, max_bytes: usize) -> Result<String, ConfigError> {
    let mut file = File::open(path).map_err(|e| ConfigError::io(path, e))?;
    let len = file.metadata().map_err(|e| ConfigError::io(path, e))?.len();
    let mut buf = Vec::new();
    if len > max_bytes as u64 {
        use std::io::{Seek, SeekFrom};
        let start = len - max_bytes as u64;
        file.seek(SeekFrom::Start(start))
            .map_err(|e| ConfigError::io(path, e))?;
        file.read_to_end(&mut buf)
            .map_err(|e| ConfigError::io(path, e))?;
        // Align to the next newline so we don't start mid-line / mid-UTF-8 char.
        if let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            buf.drain(..=nl);
        }
    } else {
        file.read_to_end(&mut buf)
            .map_err(|e| ConfigError::io(path, e))?;
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

// ---------------------------------------------------------------------------
// Shared atomic ZIP writer helper
// ---------------------------------------------------------------------------

fn write_zip_atomically<F>(out_zip: &Path, build: F) -> Result<(), ConfigError>
where
    F: FnOnce(&mut ZipWriter<File>) -> Result<(), ConfigError>,
{
    if let Some(parent) = out_zip.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| ConfigError::io(parent, e))?;
    }

    let pid = std::process::id();
    let ts = unix_timestamp_secs();
    let mut tmp_os = out_zip.as_os_str().to_os_string();
    tmp_os.push(format!(".{pid}.{ts}.tmp"));
    let tmp_path = PathBuf::from(tmp_os);

    let write_res = (|| -> Result<(), ConfigError> {
        let file = File::create(&tmp_path).map_err(|e| ConfigError::io(&tmp_path, e))?;
        let mut writer = ZipWriter::new(file);
        build(&mut writer)?;
        let file = writer.finish().map_err(|e| zip_err(out_zip, e))?;
        file.sync_all().map_err(|e| ConfigError::io(&tmp_path, e))?;
        drop(file);

        // On Windows, fs::rename fails if destination exists; remove destination only after tmp is fully synced.
        if out_zip.exists()
            && let Err(e) = fs::remove_file(out_zip)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(ConfigError::io(out_zip, e));
        }
        fs::rename(&tmp_path, out_zip).map_err(|e| ConfigError::io(out_zip, e))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

fn zip_err(path: &Path, err: zip::result::ZipError) -> ConfigError {
    ConfigError::Zip {
        path: path.to_path_buf(),
        message: err.to_string(),
    }
}

const fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::{DeployMethod, DeployedEntry, ManagedSurface};
    use crate::settings::{DetectedGameDirRecord, GameDirSource, Language};
    use tempfile::TempDir;

    #[test]
    fn sha256_verification_and_sha256sums_parsing() {
        let dir = TempDir::new().unwrap();
        let sample = dir.path().join("release.zip");
        fs::write(&sample, b"hello wt-wingman").unwrap();

        let digest = compute_file_sha256(&sample).unwrap();
        assert_eq!(digest.len(), 64);
        assert!(verify_file_sha256(&sample, &digest).unwrap());
        assert!(verify_file_sha256(&sample, &digest.to_ascii_uppercase()).unwrap());
        assert!(!verify_file_sha256(&sample, &"0".repeat(64)).unwrap());
        assert!(!verify_file_sha256(&sample, "not-a-valid-hex").unwrap());

        let sums_text = format!(
            "\u{feff}# Release checksums\n\
             {digest}  wt-wingman-0.1.0-x86_64.zip\n\
             {} *wt-wingman-setup.exe\n\
             SHA256 (portable.tar.gz) = {}\n\
             badhash  ignored.bin\n\
             \n",
            "A".repeat(64),
            "b".repeat(64),
        );
        let parsed = parse_sha256sums(&sums_text);
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            parsed
                .get("wt-wingman-0.1.0-x86_64.zip")
                .map(String::as_str),
            Some(digest.as_str())
        );
        assert_eq!(
            parsed.get("wt-wingman-setup.exe").map(String::as_str),
            Some("a".repeat(64).as_str())
        );
        assert_eq!(
            parsed.get("portable.tar.gz").map(String::as_str),
            Some("b".repeat(64).as_str())
        );
    }

    #[test]
    fn config_backup_zip_roundtrip_and_bak_preservation() {
        let dir = TempDir::new().unwrap();
        let src_paths = DataPaths::from_root(dir.path().join("source-data"));
        src_paths.ensure_dirs().unwrap();
        fs::create_dir_all(src_paths.loc_workspaces_dir()).unwrap();

        let mut cfg = SyncableConfig {
            language: Language::EnUs,
            ..Default::default()
        };
        let ps_id = cfg.create_playset("Air RB").unwrap().id.clone();
        cfg.set_active_playset(Some(&ps_id)).unwrap();
        fs::write(
            src_paths.settings_file(),
            toml::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();

        let mut local = LocalMachineConfig::with_backup_dir(src_paths.root().to_path_buf());
        local.game_dir = Some(PathBuf::from(r"D:\Games\War Thunder"));
        fs::write(
            src_paths.local_config_file(),
            toml::to_string_pretty(&local).unwrap(),
        )
        .unwrap();

        let ws_path = src_paths.loc_workspace_file(&ps_id);
        let ws_content = r#"{"playset_id":"air-rb","overrides":{"units.csv":{"a":"b"}}}"#;
        fs::write(&ws_path, ws_content).unwrap();

        let backup_zip = dir.path().join("backup.zip");
        let export_report = export_config_backup_zip(&src_paths, &backup_zip).unwrap();
        assert!(backup_zip.is_file());
        assert!(
            export_report
                .exported_files
                .contains(&"settings.toml".to_owned())
        );
        assert!(
            export_report
                .exported_files
                .contains(&"local.toml".to_owned())
        );
        assert!(
            export_report
                .exported_files
                .iter()
                .any(|f| f.starts_with("loc_workspaces/") && f.ends_with(".json"))
        );

        // Prepare destination with pre-existing settings.toml so `.bak` preservation is verified.
        let dst_paths = DataPaths::from_root(dir.path().join("restored-data"));
        dst_paths.ensure_dirs().unwrap();
        let original_dst_cfg = SyncableConfig::default();
        fs::write(
            dst_paths.settings_file(),
            toml::to_string_pretty(&original_dst_cfg).unwrap(),
        )
        .unwrap();

        let import_report = import_config_backup_zip(&backup_zip, &dst_paths).unwrap();
        assert!(
            import_report
                .restored_files
                .contains(&"settings.toml".to_owned())
        );
        assert!(
            import_report
                .restored_files
                .contains(&"local.toml".to_owned())
        );
        assert_eq!(import_report.backup_files_created.len(), 1);
        assert!(backup_path_for(&dst_paths.settings_file()).is_file());

        // Restored settings match source.
        let restored_cfg: SyncableConfig =
            toml::from_str(&fs::read_to_string(dst_paths.settings_file()).unwrap()).unwrap();
        assert_eq!(restored_cfg.language, Language::EnUs);
        assert_eq!(
            restored_cfg.active_playset_id.as_deref(),
            Some(ps_id.as_str())
        );

        // Backup `.bak` preserves original pre-import settings (ZhCn).
        let bak_cfg: SyncableConfig = toml::from_str(
            &fs::read_to_string(backup_path_for(&dst_paths.settings_file())).unwrap(),
        )
        .unwrap();
        assert_eq!(bak_cfg.language, Language::ZhCn);

        // Workspace JSON was restored.
        let restored_ws = fs::read_to_string(dst_paths.loc_workspace_file(&ps_id)).unwrap();
        assert_eq!(restored_ws, ws_content);

        // Optional local.toml exclusion works.
        let portable_zip = dir.path().join("portable-backup.zip");
        let portable_report = export_config_backup_zip_with_options(
            &src_paths,
            &portable_zip,
            &BackupExportOptions {
                include_local_config: false,
            },
        )
        .unwrap();
        assert!(
            !portable_report
                .exported_files
                .contains(&"local.toml".to_owned())
        );
    }

    #[test]
    fn import_config_backup_rejects_zip_slip_entries() {
        let dir = TempDir::new().unwrap();
        let dst_paths = DataPaths::from_root(dir.path().join("target-data"));
        dst_paths.ensure_dirs().unwrap();

        for evil_entry in [
            "../escape.toml",
            "loc_workspaces/../../evil.json",
            "/etc/passwd",
            r"C:\Windows\System32\evil.dll",
        ] {
            let evil_zip = dir.path().join("evil.zip");
            let file = File::create(&evil_zip).unwrap();
            let mut writer = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            // Put a valid settings.toml first to ensure two-phase validation writes nothing on failure.
            writer.start_file("settings.toml", opts).unwrap();
            writer
                .write_all(
                    toml::to_string_pretty(&SyncableConfig::default())
                        .unwrap()
                        .as_bytes(),
                )
                .unwrap();
            writer.start_file(evil_entry, opts).unwrap();
            writer.write_all(b"pwned").unwrap();
            writer.finish().unwrap();

            let err = import_config_backup_zip(&evil_zip, &dst_paths).unwrap_err();
            assert!(
                matches!(err, ConfigError::UnsafeArchiveEntry(_)),
                "expected UnsafeArchiveEntry for '{evil_entry}', got: {err:?}"
            );
            assert!(
                !dst_paths.settings_file().exists(),
                "no files should be written when archive contains unsafe entry '{evil_entry}'"
            );
        }
    }

    #[test]
    fn diagnostics_zip_redacts_windows_and_unix_usernames() {
        let dir = TempDir::new().unwrap();
        let paths = DataPaths::from_root(dir.path().join("diag-data"));
        paths.ensure_dirs().unwrap();
        fs::create_dir_all(paths.logs_dir()).unwrap();

        // settings.toml
        let cfg = SyncableConfig::default();
        fs::write(paths.settings_file(), toml::to_string_pretty(&cfg).unwrap()).unwrap();

        // local.toml containing Windows usernames in paths
        let mut local =
            LocalMachineConfig::with_backup_dir(PathBuf::from(r"C:\Users\Alice\WT-Wingman-Data"));
        local.game_dir = Some(PathBuf::from(r"C:\Users\Alice\Games\War Thunder"));
        local.upsert_known_game_dir(DetectedGameDirRecord {
            path: PathBuf::from(r"C:\Users\Bob Smith\Steam\War Thunder"),
            source: GameDirSource::Steam,
            version: Some("2.59.0.73".into()),
            last_verified_at: Some(1_700_000_000),
        });
        fs::write(
            paths.local_config_file(),
            toml::to_string_pretty(&local).unwrap(),
        )
        .unwrap();

        // ledger.json
        let mut ledger = DeploymentLedger {
            game_dir: Some(PathBuf::from(r"C:\Users\Alice\Games\War Thunder")),
            user_sights_dir: Some(PathBuf::from(
                r"C:\Users\Alice\Documents\My Games\WarThunder\Saves\12345\production\UserSights",
            )),
            ..Default::default()
        };
        ledger
            .record_entry(DeployedEntry {
                relative_path: PathBuf::from("sound/mod/crew.bank"),
                surface: ManagedSurface::SoundMod,
                mod_id: "snd-1".into(),
                method: DeployMethod::Copy,
                byte_size: 1024,
                deployed_at: 1_700_000_000,
                is_dir: false,
                source_path: None,
                source_mtime_secs: None,
            })
            .unwrap();
        fs::write(paths.ledger_file(), serde_json::to_vec(&ledger).unwrap()).unwrap();

        // logs/app.log
        fs::write(
            paths.logs_dir().join("app.log"),
            "INFO loaded C:\\Users\\Alice\\AppData\\Local\\wt.log\n\
             INFO unix /home/charlie/.local/share/wt-wingman\n\
             INFO slash C:/Users/Dana/Documents/WarThunder\n",
        )
        .unwrap();

        let info = DiagnosticsInfo {
            app_version: Some("0.1.0".into()),
            os_info: Some("Windows 11".into()),
            game_version: Some("2.59.0.73".into()),
            install_source: Some("steam".into()),
            extra: BTreeMap::from([(
                "cwd".to_owned(),
                r"C:\Users\Alice\Desktop\WT-Wingman".to_owned(),
            )]),
        };

        let out_zip = dir.path().join("diagnostics.zip");
        let returned_path = export_diagnostics_zip(&paths, &info, &out_zip).unwrap();
        assert_eq!(returned_path, out_zip);

        let file = File::open(&out_zip).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();

        let read_entry = |arc: &mut ZipArchive<File>, name: &str| -> String {
            let mut f = arc.by_name(name).unwrap();
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            s
        };

        let local_txt = read_entry(&mut archive, "local.toml");
        assert!(
            !local_txt.contains("Alice"),
            "local.toml leaked Alice: {local_txt}"
        );
        assert!(
            !local_txt.contains("Bob Smith"),
            "local.toml leaked Bob Smith: {local_txt}"
        );
        assert!(local_txt.contains(REDACTED_TOKEN));

        let ledger_txt = read_entry(&mut archive, "ledger_summary.json");
        assert!(
            !ledger_txt.contains("Alice"),
            "ledger leaked Alice: {ledger_txt}"
        );
        assert!(ledger_txt.contains(REDACTED_TOKEN));
        assert!(ledger_txt.contains("\"total_entries\": 1"));

        let log_txt = read_entry(&mut archive, "logs/app.log");
        assert!(!log_txt.contains("Alice"), "log leaked Alice: {log_txt}");
        assert!(
            !log_txt.contains("charlie"),
            "log leaked charlie: {log_txt}"
        );
        assert!(!log_txt.contains("Dana"), "log leaked Dana: {log_txt}");
        assert!(log_txt.contains(r"C:\Users\<REDACTED>\AppData"));
        assert!(log_txt.contains("/home/<REDACTED>/.local"));
        assert!(log_txt.contains("C:/Users/<REDACTED>/Documents"));

        let diag_txt = read_entry(&mut archive, "diagnostics.json");
        assert!(
            !diag_txt.contains("Alice"),
            "diagnostics.json leaked Alice: {diag_txt}"
        );
        assert!(diag_txt.contains(REDACTED_TOKEN));
    }
}
