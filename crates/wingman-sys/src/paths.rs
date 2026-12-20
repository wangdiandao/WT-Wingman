use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::Builder;

use crate::error::SysError;

/// Environment variable overriding the default WT-Wingman data directory.
pub const DATA_DIR_ENV_VAR: &str = "WT_WINGMAN_DATA_DIR";

/// Origin that determined the resolved [`AppPaths`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DataDirSource {
    /// Explicit `--data-dir` CLI flag.
    CliArg,
    /// `WT_WINGMAN_DATA_DIR` environment variable.
    EnvVar,
    /// Default `<exe_dir>/data` under the application install directory.
    ExeDir,
    /// User-local fallback directory used when `<exe_dir>` is not writable.
    UserLocalFallback,
}

/// Resolved application data, managed library, backup, and log directories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPaths {
    /// Root data directory (`<exe_dir>/data` by default).
    pub data_dir: PathBuf,
    /// Managed mod library directory (`<data_dir>/library`).
    pub library_dir: PathBuf,
    /// Backup directory (`<data_dir>/backups`).
    pub backups_dir: PathBuf,
    /// Log directory (`<data_dir>/logs`).
    pub logs_dir: PathBuf,
    /// Source that selected `data_dir`.
    pub source: DataDirSource,
}

impl AppPaths {
    /// Constructs standard child paths beneath `data_dir`.
    #[must_use]
    pub fn from_data_dir(data_dir: PathBuf, source: DataDirSource) -> Self {
        let library_dir = data_dir.join("library");
        let backups_dir = data_dir.join("backups");
        let logs_dir = data_dir.join("logs");
        Self {
            data_dir,
            library_dir,
            backups_dir,
            logs_dir,
            source,
        }
    }

    /// Ensures `data_dir`, `library_dir`, `backups_dir`, and `logs_dir` exist on disk.
    pub fn ensure_dirs(&self) -> Result<(), SysError> {
        for dir in [
            &self.data_dir,
            &self.library_dir,
            &self.backups_dir,
            &self.logs_dir,
        ] {
            fs::create_dir_all(dir).map_err(|e| SysError::io(dir, e))?;
        }
        Ok(())
    }
}

/// Extracts `--data-dir <path>` or `--data-dir=<path>` from an argument iterator.
#[must_use]
pub fn extract_cli_data_dir<I, S>(args: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut iter = args.into_iter().map(Into::into);
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            return iter.next().filter(|v| !v.is_empty()).map(PathBuf::from);
        }
        if let Some(s) = arg.to_str()
            && let Some(rest) = s.strip_prefix("--data-dir=")
            && !rest.is_empty()
        {
            return Some(PathBuf::from(rest));
        }
    }
    None
}

/// Probes whether `dir` is writable by creating it (if missing) and creating/removing a temporary
/// probe file inside it.
#[must_use]
pub fn is_dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    Builder::new()
        .prefix(".wt-wingman-write-probe-")
        .tempfile_in(dir)
        .is_ok()
}

/// Resolves application data paths using the live process environment:
/// 1. `cli_data_dir` (`--data-dir`)
/// 2. `WT_WINGMAN_DATA_DIR` environment variable
/// 3. `<exe_dir>/data` under the application install directory (when writable)
/// 4. Per-user local fallback (`%LOCALAPPDATA%\WT-Wingman\data` on Windows)
pub fn resolve_app_paths(cli_data_dir: Option<&Path>) -> Result<AppPaths, SysError> {
    let env_dir = std::env::var_os(DATA_DIR_ENV_VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let fallback_dir = default_user_local_fallback();

    resolve_app_paths_with(
        cli_data_dir,
        env_dir.as_deref(),
        exe_dir.as_deref(),
        fallback_dir.as_deref(),
    )
}

/// Testable resolver accepting explicit overrides, `exe_dir`, and fallback directory.
pub fn resolve_app_paths_with(
    cli_data_dir: Option<&Path>,
    env_data_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    fallback_dir: Option<&Path>,
) -> Result<AppPaths, SysError> {
    if let Some(dir) = cli_data_dir {
        if !is_dir_writable(dir) {
            return Err(SysError::NotWritable(dir.to_path_buf()));
        }
        return Ok(AppPaths::from_data_dir(
            dir.to_path_buf(),
            DataDirSource::CliArg,
        ));
    }

    if let Some(dir) = env_data_dir {
        if !is_dir_writable(dir) {
            return Err(SysError::NotWritable(dir.to_path_buf()));
        }
        return Ok(AppPaths::from_data_dir(
            dir.to_path_buf(),
            DataDirSource::EnvVar,
        ));
    }

    if let Some(exe) = exe_dir {
        let candidate = exe.join("data");
        if is_dir_writable(&candidate) {
            return Ok(AppPaths::from_data_dir(candidate, DataDirSource::ExeDir));
        }
    }

    if let Some(fallback) = fallback_dir {
        if is_dir_writable(fallback) {
            return Ok(AppPaths::from_data_dir(
                fallback.to_path_buf(),
                DataDirSource::UserLocalFallback,
            ));
        }
        return Err(SysError::NotWritable(fallback.to_path_buf()));
    }

    Err(SysError::NotWritable(PathBuf::from("data")))
}

fn default_user_local_fallback() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|base| PathBuf::from(base).join("WT-Wingman").join("data"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("WT-Wingman")
                .join("data")
        })
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("wt-wingman").join("data"));
        }
        std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| {
            PathBuf::from(h)
                .join(".local")
                .join("share")
                .join("wt-wingman")
                .join("data")
        })
    }
}
