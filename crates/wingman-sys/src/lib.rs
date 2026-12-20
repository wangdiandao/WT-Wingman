//! Windows-first OS adapter for WT-Wingman with clean cross-platform fallbacks.
//!
//! Provides atomic file writes, same-volume detection, NTFS hardlinks and directory junctions with
//! verified-copy fallback, running game process detection (plus mockable traits), File Explorer
//! reveal/open helpers, and default application data directory resolution.

pub mod error;
pub mod explorer;
pub mod fs;
pub mod paths;
pub mod process;

pub use error::SysError;
pub use explorer::{open_path, reveal_in_file_explorer};
pub use fs::{
    DeployedLinkMethod, LinkStrategy, atomic_write, atomic_write_str, create_directory_junction,
    deploy_directory, deploy_directory_with_volume_hint, deploy_file, deploy_file_in_existing_dir,
    fast_copy, is_directory_junction, is_read_only, is_same_volume, remove_directory_junction,
    strip_verbatim_prefix, verified_copy,
};
pub use paths::{
    AppPaths, DATA_DIR_ENV_VAR, DataDirSource, extract_cli_data_dir, is_dir_writable,
    resolve_app_paths, resolve_app_paths_with,
};
pub use process::{
    MockProcessChecker, ProcessChecker, RunningProcess, SystemProcessChecker, WT_PROCESS_NAMES,
    is_war_thunder_running, running_war_thunder_processes,
};
