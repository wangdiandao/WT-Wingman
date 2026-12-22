use std::path::{Path, PathBuf};

/// Environment variable overriding the WT-Wingman data directory.
pub const DATA_DIR_ENV: &str = "WT_WINGMAN_DATA_DIR";

/// Default folder name under the application executable directory for release builds.
pub const DEFAULT_DATA_DIR_NAME: &str = "WT-Wingman-Data";

/// Default folder name under the application executable directory for debug builds.
pub const DEBUG_DATA_DIR_NAME: &str = "WT-Wingman-dev";

/// Resolved directory layout for WT-Wingman persistent state, managed mod library, and backups.
///
/// By default, all data lives under the application install directory
/// (`<exe_dir>/WT-Wingman-Data`, or `<exe_dir>/WT-Wingman-dev` in debug builds)
/// with `library/` and `backups/` subdirectories inside, and can be overridden via
/// `--data-dir`, `WT_WINGMAN_DATA_DIR`, or user customization (`backup_dir`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    root: PathBuf,
}

impl DataPaths {
    /// Creates a [`DataPaths`] rooted at the given directory.
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Resolves the default data directory relative to an application install directory (`exe_dir`).
    ///
    /// Resolution priority:
    /// 1. Explicit `cli_override` (from `--data-dir`)
    /// 2. `WT_WINGMAN_DATA_DIR` environment variable (if non-empty)
    /// 3. `<exe_dir>/data` when a `.portable` marker file exists in `exe_dir`
    /// 4. `<exe_dir>/WT-Wingman-dev` when `debug_isolation` is `true`
    /// 5. `<exe_dir>/WT-Wingman-Data`
    pub fn resolve_with_exe_dir(
        exe_dir: &Path,
        cli_override: Option<&Path>,
        env_override: Option<&str>,
        debug_isolation: bool,
    ) -> Self {
        if let Some(dir) = cli_override {
            return Self::from_root(dir);
        }
        if let Some(env_dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
            return Self::from_root(PathBuf::from(env_dir));
        }
        if exe_dir.join(".portable").exists() {
            return Self::from_root(exe_dir.join("data"));
        }
        let folder = if debug_isolation {
            DEBUG_DATA_DIR_NAME
        } else {
            DEFAULT_DATA_DIR_NAME
        };
        Self::from_root(exe_dir.join(folder))
    }

    /// Resolves the default data directory using the current executable directory
    /// and the `WT_WINGMAN_DATA_DIR` environment variable.
    ///
    /// When installed in a read-only system directory (such as `C:\Program Files\WT-Wingman`),
    /// falls back to the per-user local application data directory (`%LOCALAPPDATA%\WT-Wingman\data`
    /// on Windows, or `%LOCALAPPDATA%\WT-Wingman\WT-Wingman-dev\data` in debug builds).
    pub fn resolve_default(cli_override: Option<&Path>) -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let env_val = std::env::var(DATA_DIR_ENV).ok();
        let candidate = Self::resolve_with_exe_dir(
            &exe_dir,
            cli_override,
            env_val.as_deref(),
            cfg!(debug_assertions),
        );
        // Explicit overrides and portable mode always win verbatim.
        if cli_override.is_some()
            || env_val.as_deref().is_some_and(|v| !v.trim().is_empty())
            || exe_dir.join(".portable").exists()
        {
            return candidate;
        }
        // If the default directory next to the executable is writable, keep using it;
        // otherwise (e.g. NSIS install under Program Files), fall back to user-local AppData.
        if is_dir_or_parent_writable(candidate.root()) {
            return candidate;
        }
        if let Some(fallback) = default_user_local_data_dir(cfg!(debug_assertions)) {
            return Self::from_root(fallback);
        }
        candidate
    }

    /// Returns the default `backup_dir` under the current application install directory.
    pub fn default_backup_dir() -> PathBuf {
        Self::resolve_default(None).root
    }

    /// Root data directory (also used as default `backup_dir`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Syncable configuration file (`settings.toml`).
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.toml")
    }

    /// Local-machine configuration file (`local.toml`).
    pub fn local_config_file(&self) -> PathBuf {
        self.root.join("local.toml")
    }

    /// Managed mod library index (`library.json`).
    pub fn library_file(&self) -> PathBuf {
        self.root.join("library.json")
    }

    /// Deployment ledger file (`ledger.json`).
    pub fn ledger_file(&self) -> PathBuf {
        self.root.join("ledger.json")
    }

    /// Managed mod asset library root (`<root>/library`).
    pub fn library_dir(&self) -> PathBuf {
        self.root.join("library")
    }

    /// Managed skins storage directory (`<root>/library/skins`).
    pub fn skins_dir(&self) -> PathBuf {
        self.library_dir().join("skins")
    }

    /// Managed sound mods storage directory (`<root>/library/sounds`).
    pub fn sounds_dir(&self) -> PathBuf {
        self.library_dir().join("sounds")
    }

    /// Managed sights storage directory (`<root>/library/sights`).
    pub fn sights_dir(&self) -> PathBuf {
        self.library_dir().join("sights")
    }

    /// Legacy declarative localization overlays path (`<root>/library/loc_overlays`).
    ///
    /// No longer created by [`Self::ensure_dirs`]; retained only for one-time migration and cleanup.
    pub fn loc_overlays_dir(&self) -> PathBuf {
        self.library_dir().join("loc_overlays")
    }

    /// Legacy per-playset localization workspaces path under `library/` (`<root>/library/loc_workspaces`).
    ///
    /// Retained only for one-time migration to [`Self::loc_workspaces_dir`].
    pub fn legacy_loc_workspaces_dir(&self) -> PathBuf {
        self.library_dir().join("loc_workspaces")
    }

    /// Per-playset direct CSV localization workspaces (`<root>/loc_workspaces`), stored at the
    /// data root rather than inside `library/`.
    pub fn loc_workspaces_dir(&self) -> PathBuf {
        self.root.join("loc_workspaces")
    }

    /// JSON workspace file for a specific playset (`<root>/loc_workspaces/<safe_id>.json`).
    pub fn loc_workspace_file(&self, playset_id: &str) -> PathBuf {
        let safe_id: String = playset_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let stem = if safe_id.is_empty() {
            "playset".to_string()
        } else {
            safe_id
        };
        self.loc_workspaces_dir().join(format!("{stem}.json"))
    }

    /// Legacy unused base snapshots path (`<root>/library/loc_base`), retained only for cleanup.
    pub fn loc_base_dir(&self) -> PathBuf {
        self.library_dir().join("loc_base")
    }

    /// Managed custom hangars storage directory (`<root>/library/hangars`).
    pub fn hangars_dir(&self) -> PathBuf {
        self.library_dir().join("hangars")
    }

    /// Managed custom user missions / test drives storage directory (`<root>/library/missions`).
    pub fn missions_dir(&self) -> PathBuf {
        self.library_dir().join("missions")
    }

    /// Backups directory (`<root>/backups`).
    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    /// Logs directory (`<root>/logs`).
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Downloaded installer staging directory (`<root>/updates`).
    pub fn updates_dir(&self) -> PathBuf {
        self.root.join("updates")
    }

    /// Managed preview images directory (`<root>/previews`), strictly outside `<WT_ROOT>`.
    pub fn previews_dir(&self) -> PathBuf {
        self.root.join("previews")
    }

    /// Resolves a preview file relative to [`Self::previews_dir`], rejecting path traversal
    /// (`..`), absolute paths, or Windows drive prefixes.
    pub fn preview_file(&self, rel_path: &str) -> Result<PathBuf, crate::ConfigError> {
        let clean = crate::ledger::validate_relative_path(Path::new(rel_path))?;
        Ok(self.previews_dir().join(clean))
    }

    /// Ensures the root, `library/{skins,sounds,sights,hangars,missions}`, `previews/`, and
    /// `backups/` directories exist on disk. Does NOT create legacy `library/loc_*` directories.
    pub fn ensure_dirs(&self) -> Result<(), crate::ConfigError> {
        for dir in [
            self.root.clone(),
            self.library_dir(),
            self.skins_dir(),
            self.sounds_dir(),
            self.sights_dir(),
            self.hangars_dir(),
            self.missions_dir(),
            self.previews_dir(),
            self.backups_dir(),
        ] {
            std::fs::create_dir_all(&dir).map_err(|e| crate::ConfigError::io(&dir, e))?;
        }
        Ok(())
    }
}

/// Computes standard `library/` and `backups/` subdirectories for a user-customized `backup_dir`.
pub fn library_dir_for(backup_dir: &Path) -> PathBuf {
    backup_dir.join("library")
}

/// Computes the `backups/` subdirectory for a user-customized `backup_dir`.
pub fn backups_dir_for(backup_dir: &Path) -> PathBuf {
    backup_dir.join("backups")
}

/// Returns `true` when WT-Wingman is running as a portable installation (an empty `.portable`
/// marker file exists next to the running executable).
pub fn is_portable_install() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join(".portable").exists()))
        .unwrap_or(false)
}

fn is_dir_or_parent_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".wt-wingman-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn default_user_local_data_dir(debug_isolation: bool) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|base| {
                let root = PathBuf::from(base).join("WT-Wingman");
                if debug_isolation {
                    root.join(DEBUG_DATA_DIR_NAME).join("data")
                } else {
                    root.join("data")
                }
            })
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| {
            let root = PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("WT-Wingman");
            if debug_isolation {
                root.join(DEBUG_DATA_DIR_NAME).join("data")
            } else {
                root.join("data")
            }
        })
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".local").join("share"))
            })?;
        let root = base.join("wt-wingman");
        Some(if debug_isolation {
            root.join(DEBUG_DATA_DIR_NAME).join("data")
        } else {
            root.join("data")
        })
    }
}
