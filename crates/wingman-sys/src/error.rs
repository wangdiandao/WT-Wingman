use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by OS and filesystem operations in `wingman-sys`.
#[derive(Debug, Error)]
pub enum SysError {
    /// Filesystem I/O failure associated with a path.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Affected filesystem path.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: io::Error,
    },

    /// Copy verification failed (byte length or SHA-256 mismatch).
    #[error("verified copy mismatch from {src} to {dst}: {reason}")]
    VerificationFailed {
        /// Source file path.
        src: PathBuf,
        /// Destination file path.
        dst: PathBuf,
        /// Details of the mismatch.
        reason: String,
    },

    /// Expected a directory path, but found a file or non-existent path.
    #[error("expected directory path: {0}")]
    NotADirectory(PathBuf),

    /// Expected a regular file path, but found a directory or non-existent path.
    #[error("expected file path: {0}")]
    NotAFile(PathBuf),

    /// Target directory is not writable.
    #[error("directory is not writable: {0}")]
    NotWritable(PathBuf),

    /// Refused to remove a path as a junction because it is not a junction/reparse point.
    #[error("path is not a directory junction: {0}")]
    NotAJunction(PathBuf),

    /// External system shell/explorer invocation failed.
    #[error("failed to invoke {program}: {message}")]
    CommandFailed {
        /// Executable name.
        program: String,
        /// Failure detail.
        message: String,
    },

    /// Invalid URL or installer launch argument.
    #[error("shell open error: {0}")]
    ShellOpen(String),
}

impl SysError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
