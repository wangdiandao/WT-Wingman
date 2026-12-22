//! War Thunder multi-source installation discovery, version reading, and safe `config.blk`
//! management.
//!
//! Strictly operates on War Thunder's official user-customizable surface (`config.blk`,
//! root hangar `.blk`, `content/pkg_local/`, `UserSkins/`, `sound/mod/`, `UserSights/`,
//! `UserMissions/`, `lang/`) with zero UI dependencies.

pub mod config_blk;
pub mod discovery;
pub mod error;
pub mod launcher;
pub mod vdf;
pub mod version;

pub use config_blk::{
    CONFIG_BACKUP_FILENAME, ConfigBlkManager, ConfigBlkStatus, ConfigPatchOutcome,
    ConfigPatchRequest,
};
pub use discovery::{
    DetectedInstallation, GamePaths, InstallSource, UserSightsLocation, discover_from_candidates,
    discover_installations, discover_user_sights_dirs, discover_user_sights_in, validate_game_root,
    validate_game_root_with_source,
};
pub use error::GameError;
pub use launcher::{
    EPIC_LAUNCH_URI, LaunchTarget, STEAM_LAUNCH_URI, build_launch_command, launch_game,
    launch_target,
};
pub use vdf::{
    parse_epic_manifest, parse_steam_app_manifest_installdir, parse_steam_library_folders,
};
pub use version::{extract_version_from_yup_bytes, read_game_version};
