use std::path::PathBuf;
use thiserror::Error;

/// Errors returned by `wingman-config` operations.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Failed to serialize or deserialize a TOML configuration file.
    #[error("TOML serialization error at {path}: {message}")]
    Toml { path: PathBuf, message: String },

    /// Failed to serialize or deserialize a JSON store file.
    #[error("JSON serialization error at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// Playset name is empty or whitespace-only.
    #[error("playset name must not be empty")]
    EmptyPlaysetName,

    /// Playset name already exists (case-insensitive trimmed match).
    #[error("playset named '{0}' already exists")]
    DuplicatePlaysetName(String),

    /// Playset ID could not be found.
    #[error("playset '{0}' not found")]
    PlaysetNotFound(String),

    /// Unsupported future schema version that cannot be safely read.
    #[error("unsupported schema version {found} (max supported: {supported}) in {path}")]
    UnsupportedSchemaVersion {
        path: PathBuf,
        found: u32,
        supported: u32,
    },

    /// Rejected an unsafe relative path (e.g. path traversal `..` or absolute path) in the ledger.
    #[error("unsafe deployment path '{0}': must be a normalized relative path without '..'")]
    UnsafeRelativePath(PathBuf),

    /// Rejected an invalid mod source URL (must be `http://` or `https://`).
    #[error("invalid source URL '{0}': only http:// or https:// URLs are allowed")]
    InvalidSourceUrl(String),

    /// ZIP archive read/write error.
    #[error("ZIP archive error at {path}: {message}")]
    Zip { path: PathBuf, message: String },

    /// Rejected an unsafe archive entry (Zip-Slip traversal, absolute path, or drive prefix).
    #[error("unsafe archive entry '{0}': path traversal or absolute paths are forbidden")]
    UnsafeArchiveEntry(String),

    /// Backup archive contents failed validation.
    #[error("invalid backup archive at {path}: {reason}")]
    InvalidBackupArchive { path: PathBuf, reason: String },
}

impl ConfigError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
