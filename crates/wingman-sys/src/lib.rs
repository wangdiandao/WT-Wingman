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
pub use explorer::{launch_installer, open_path, open_url, reveal_in_file_explorer};
pub use fs::{
    DeployedLinkMethod, LinkStrategy, atomic_write, atomic_write_str,
    can_create_directory_junction, create_directory_junction, create_file_symlink,
    deploy_directory, deploy_directory_files, deploy_directory_with_junction_hint,
    deploy_directory_with_volume_hint, deploy_file, deploy_file_in_existing_dir,
    deploy_file_with_hints, fast_copy, is_directory_junction, is_file_symlink, is_read_only,
    is_same_volume, probe_unprivileged_file_symlink, remove_directory_junction,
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
