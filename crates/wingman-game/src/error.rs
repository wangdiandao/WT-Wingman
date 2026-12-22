use std::io;
use std::path::PathBuf;

use thiserror::Error;
use wingman_blk::BlkError;
use wingman_sys::SysError;

/// Errors produced by War Thunder discovery, validation, and `config.blk` operations.
#[derive(Debug, Error)]
pub enum GameError {
    /// Directory does not appear to be a valid War Thunder installation root.
    #[error("invalid War Thunder directory {path}: {reason}")]
    InvalidGameRoot {
        /// Inspected directory path.
        path: PathBuf,
        /// Explanation of why validation failed.
        reason: String,
    },

    /// Refused to modify game files while War Thunder is running.
    #[error("War Thunder is currently running ({}); close the game before modifying files", processes.join(", "))]
    GameRunning {
        /// Detected War Thunder process names.
        processes: Vec<String>,
    },

    /// `config.blk` does not exist inside the game root.
    #[error("config.blk not found at {0}")]
    ConfigNotFound(PathBuf),

    /// `config.blk` is marked read-only; WT-Wingman never silently clears the read-only attribute.
    #[error(
        "config.blk at {0} is read-only; remove the read-only attribute before applying changes"
    )]
    ConfigReadOnly(PathBuf),

    /// Backup file `config.blk.wt-wingman.bak` was requested for restore but does not exist.
    #[error("config.blk backup not found at {0}")]
    BackupNotFound(PathBuf),

    /// Failed to create backup before patching `config.blk`.
    #[error("failed to create config.blk backup at {path}: {source}")]
    BackupFailed {
        /// Destination backup path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: SysError,
    },

    /// `.blk` decoding, parsing, or patching error.
    #[error(transparent)]
    Blk(#[from] BlkError),

    /// Lower-level OS/filesystem error.
    #[error(transparent)]
    Sys(#[from] SysError),

    /// Direct filesystem I/O error.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path involved in the error.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: io::Error,
    },

    /// Failed to launch War Thunder via protocol URI or executable.
    #[error("failed to launch War Thunder ({target}): {reason}")]
    LaunchFailed {
        /// URI or executable path attempted.
        target: String,
        /// Explanation of why launching failed.
        reason: String,
    },
}

impl GameError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
