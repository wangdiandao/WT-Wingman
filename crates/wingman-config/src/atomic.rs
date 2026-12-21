use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ConfigError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Startup recovery notice emitted when a corrupted config/store file had to be quarantined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreNotice {
    /// The primary file was corrupted, quarantined, and successfully restored from `.bak`.
    RecoveredFromBackup {
        file: PathBuf,
        quarantined_to: PathBuf,
        reason: String,
    },
    /// The primary file was corrupted and no valid `.bak` was available, so defaults were loaded.
    ResetToDefault {
        file: PathBuf,
        quarantined_to: PathBuf,
        reason: String,
    },
}

/// Returns the `.bak` path corresponding to `path` (e.g., `settings.toml` -> `settings.toml.bak`).
pub fn backup_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

/// Returns a quarantine path `<path>.broken-<unix>` that does not collide with existing files.
pub fn quarantine_path_for(path: &Path) -> PathBuf {
    let now = unix_timestamp_secs();
    let base_name = path.as_os_str();
    for attempt in 0u32..1000 {
        let mut os = base_name.to_os_string();
        if attempt == 0 {
            os.push(format!(".broken-{now}"));
        } else {
            os.push(format!(".broken-{now}-{attempt}"));
        }
        let candidate = PathBuf::from(os);
        if !candidate.exists() {
            return candidate;
        }
    }
    let mut os = base_name.to_os_string();
    os.push(format!(".broken-{now}-overflow"));
    PathBuf::from(os)
}

/// Returns current Unix timestamp in seconds.
pub fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Writes `bytes` atomically to `path` via a sibling `.tmp` file + `sync_all()` + rename.
///
/// If `path` already exists before writing, `<path>.bak` is first pointed at the previous intact
/// file so a crash or corruption on the next write can still recover the last known good state.
/// On same-volume filesystems that support hardlinks (NTFS/POSIX), `.bak` is created via a 0-byte
/// hardlink before `atomic_write_raw` atomically renames the new temp inode over `path`; if
/// hardlinking is unavailable, it falls back to reading `path` and writing `.bak` atomically.
pub fn atomic_write_with_backup(path: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ConfigError::io(parent, e))?;
    }

    if path.exists() {
        let bak_path = backup_path_for(path);
        let linked = (|| -> std::io::Result<()> {
            if bak_path.symlink_metadata().is_ok() {
                fs::remove_file(&bak_path)?;
            }
            fs::hard_link(path, &bak_path)
        })();
        if linked.is_err() {
            let existing = fs::read(path).map_err(|e| ConfigError::io(path, e))?;
            atomic_write_raw(&bak_path, &existing)?;
        }
    }

    atomic_write_raw(path, bytes)
}

/// Writes `bytes` atomically to `path` without touching `.bak`.
pub fn atomic_write_raw(path: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ConfigError::io(parent, e))?;
    }

    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(".{pid}.{seq}.tmp"));
    let tmp_path = PathBuf::from(tmp_os);

    let write_res = (|| -> Result<(), ConfigError> {
        let mut file = File::create(&tmp_path).map_err(|e| ConfigError::io(&tmp_path, e))?;
        file.write_all(bytes)
            .map_err(|e| ConfigError::io(&tmp_path, e))?;
        file.sync_all().map_err(|e| ConfigError::io(&tmp_path, e))?;
        drop(file);

        fs::rename(&tmp_path, path).map_err(|e| ConfigError::io(path, e))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    write_res
}

/// Loads a persisted file using `parse`. If missing, returns `(default_fn(), None)`.
///
/// If the primary file is corrupted:
/// 1. Moves the broken file to `<path>.broken-<unix>`.
/// 2. Attempts to load `<path>.bak` via `parse`.
///    - On success, atomically restores the `.bak` bytes back to `path` and returns
///      `Some(StoreNotice::RecoveredFromBackup { .. })`.
///    - If `.bak` is missing or also corrupted, returns `(default_fn(), Some(StoreNotice::ResetToDefault { .. }))`.
pub fn load_with_recovery<T, F, D>(
    path: &Path,
    parse: F,
    default_fn: D,
) -> Result<(T, Option<StoreNotice>), ConfigError>
where
    F: Fn(&[u8]) -> Result<T, String>,
    D: FnOnce() -> T,
{
    if !path.exists() {
        return Ok((default_fn(), None));
    }

    let raw = fs::read(path).map_err(|e| ConfigError::io(path, e))?;
    match parse(&raw) {
        Ok(value) => Ok((value, None)),
        Err(reason) => {
            let quarantined_to = quarantine_path_for(path);
            fs::rename(path, &quarantined_to).map_err(|e| ConfigError::io(path, e))?;

            let bak_path = backup_path_for(path);
            if bak_path.exists()
                && let Ok(bak_raw) = fs::read(&bak_path)
                && let Ok(recovered) = parse(&bak_raw)
            {
                atomic_write_raw(path, &bak_raw)?;
                return Ok((
                    recovered,
                    Some(StoreNotice::RecoveredFromBackup {
                        file: path.to_path_buf(),
                        quarantined_to,
                        reason,
                    }),
                ));
            }

            Ok((
                default_fn(),
                Some(StoreNotice::ResetToDefault {
                    file: path.to_path_buf(),
                    quarantined_to,
                    reason,
                }),
            ))
        }
    }
}
