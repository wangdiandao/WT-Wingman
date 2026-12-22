use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Security violation detected during archive or path inspection.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecurityViolation {
    #[error("path traversal or absolute path rejected: {0}")]
    PathTraversal(String),
    #[error("Windows reserved device name rejected: {0}")]
    ReservedWindowsName(String),
    #[error("symlink escape rejected: {0}")]
    SymlinkEscape(String),
    #[error("archive exceeds maximum allowed file count ({count} > {limit})")]
    FileCountLimitExceeded { count: usize, limit: usize },
    #[error("archive exceeds maximum allowed decompressed byte budget ({bytes} > {limit})")]
    ByteBudgetExceeded { bytes: u64, limit: u64 },
    #[error("nested archive nesting exceeds maximum depth ({limit})")]
    NestedDepthExceeded { limit: usize },
}

/// Errors produced by `wingman-mods` archive ingestion, sniffing, importing, and deployment.
#[derive(Debug, Error)]
pub enum ModsError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("unsupported or unrecognized archive/file format: {0}")]
    UnsupportedFormat(PathBuf),

    #[error("corrupt or unreadable archive {path}: {message}")]
    ArchiveCorrupt { path: PathBuf, message: String },

    #[error("archive is password-protected and cannot be extracted automatically: {0}")]
    PasswordProtected(PathBuf),

    #[error("multi-volume archive is incomplete (missing volume parts): {0}")]
    MultiVolumeIncomplete(PathBuf),

    #[error("security guard blocked operation: {0}")]
    SecurityViolation(#[from] SecurityViolation),

    #[error(
        "War Thunder is currently running ({processes:?}); close the game before modifying files"
    )]
    GameRunning { processes: Vec<String> },

    #[error("mod or path not found: {0}")]
    NotFound(String),

    #[error("cannot import mod: {0}")]
    InvalidImport(String),

    #[error("unsafe target path outside War Thunder managed surfaces: {0}")]
    UnsafeTargetPath(PathBuf),

    #[error(transparent)]
    Config(#[from] wingman_config::ConfigError),

    #[error(transparent)]
    Sys(#[from] wingman_sys::SysError),

    #[error(transparent)]
    Game(#[from] wingman_game::GameError),

    #[error(transparent)]
    Loc(#[from] wingman_loc::LocError),

    #[error(transparent)]
    Blk(#[from] wingman_blk::BlkError),
}

impl ModsError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
