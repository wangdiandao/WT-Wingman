use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by [`crate::WingmanCore`].
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("no War Thunder game directory is configured")]
    NoGameDirConfigured,

    #[error("no active playset is selected (currently in Vanilla / 纯净模式)")]
    NoActivePlayset,

    #[error("mod not found in library: {0}")]
    ModNotFound(String),

    #[error("update error: {0}")]
    Update(String),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error(transparent)]
    Blk(#[from] wingman_blk::BlkError),

    #[error(transparent)]
    Config(#[from] wingman_config::ConfigError),

    #[error(transparent)]
    Game(#[from] wingman_game::GameError),

    #[error(transparent)]
    Mods(#[from] wingman_mods::ModsError),

    #[error(transparent)]
    Loc(#[from] wingman_loc::LocError),

    #[error(transparent)]
    Sys(#[from] wingman_sys::SysError),
}

impl CoreError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
