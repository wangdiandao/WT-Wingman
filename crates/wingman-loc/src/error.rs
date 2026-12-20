use std::path::PathBuf;
use thiserror::Error;

/// Errors returned by `wingman-loc` operations.
#[derive(Debug, Error)]
pub enum LocError {
    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Config/atomic persistence error from `wingman-config`.
    #[error(transparent)]
    Config(#[from] wingman_config::ConfigError),

    /// CSV file had no header row or could not be parsed.
    #[error("invalid War Thunder CSV ({context}): {message}")]
    InvalidCsv { context: String, message: String },

    /// Failed to parse or edit `localization.blk`.
    #[error("invalid localization.blk: {0}")]
    InvalidBlk(String),

    /// Failed to parse or serialize JSON (`pack.json` or overlay JSON).
    #[error("JSON error at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// Directory contained only mission/testdrive `usr_*.csv` files and no UI localization tables.
    #[error(
        "directory contains only mission/testdrive CSV files ({count} skipped) and no localization mods"
    )]
    OnlyMissionCsvsFound { count: usize },

    /// No localization CSVs or `localization.blk` found in the target directory.
    #[error("no War Thunder localization files found under {0}")]
    NoLocalizationFiles(PathBuf),

    /// Requested language column does not exist in the CSV table.
    #[error("language column '{column}' not found in {target_csv}")]
    MissingColumn { target_csv: String, column: String },

    /// Unsafe relative path (e.g. `..` traversal) encountered in `localization.blk` or overlay.
    #[error("unsafe relative localization path '{0}'")]
    UnsafePath(String),
}

impl LocError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
