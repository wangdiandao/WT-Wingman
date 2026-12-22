use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};
use wingman_sys::strip_verbatim_prefix;

use crate::discovery::{DetectedInstallation, InstallSource};
use crate::error::GameError;

/// Official Steam protocol URI for launching War Thunder (AppID 236390).
pub const STEAM_LAUNCH_URI: &str = "steam://rungameid/236390";

/// Epic Games Launcher protocol URI fallback for War Thunder when `launcher.exe` is absent.
pub const EPIC_LAUNCH_URI: &str =
    "com.epicgames.launcher://apps/warthunder?action=launch&silent=true";

/// Resolved target describing how to launch a detected War Thunder installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchTarget {
    /// Protocol URI opened via the OS shell handler (e.g. `steam://rungameid/236390`).
    Uri {
        /// Protocol URI to open.
        uri: String,
    },
    /// Direct executable invocation with arguments and working directory.
    Executable {
        /// Path to the launcher or client executable.
        program: PathBuf,
        /// Command-line arguments passed to `program`.
        #[serde(default)]
        args: Vec<String>,
        /// Working directory set when spawning `program` (typically `<WT_ROOT>`).
        working_dir: PathBuf,
    },
}

/// Builds the [`LaunchTarget`] for a detected War Thunder installation.
///
/// Resolution rules by [`InstallSource`]:
/// - [`InstallSource::Steam`]: [`STEAM_LAUNCH_URI`] (`steam://rungameid/236390`).
/// - [`InstallSource::Epic`]: `<WT_ROOT>/launcher.exe` if present, otherwise [`EPIC_LAUNCH_URI`].
/// - [`InstallSource::Gaijin`] / [`InstallSource::Manual`]: `<WT_ROOT>/launcher.exe` if present,
///   falling back to `<WT_ROOT>/win64/aces.exe` (or `<WT_ROOT>/aces.exe` if only the root binary
///   exists).
#[must_use]
pub fn build_launch_command(install: &DetectedInstallation) -> LaunchTarget {
    let root = strip_verbatim_prefix(&install.root);
    match install.source {
        InstallSource::Steam => LaunchTarget::Uri {
            uri: STEAM_LAUNCH_URI.to_owned(),
        },
        InstallSource::Epic => {
            let launcher = root.join("launcher.exe");
            if launcher.is_file() {
                LaunchTarget::Executable {
                    program: launcher,
                    args: Vec::new(),
                    working_dir: root,
                }
            } else {
                LaunchTarget::Uri {
                    uri: EPIC_LAUNCH_URI.to_owned(),
                }
            }
        }
        InstallSource::Gaijin | InstallSource::Manual => {
            let launcher = root.join("launcher.exe");
            let win64_aces = root.join("win64").join("aces.exe");
            let root_aces = root.join("aces.exe");

            let program = if launcher.is_file() {
                launcher
            } else if win64_aces.is_file() {
                win64_aces
            } else if root_aces.is_file() {
                root_aces
            } else {
                win64_aces
            };

            LaunchTarget::Executable {
                program,
                args: Vec::new(),
                working_dir: root,
            }
        }
    }
}

/// Launches War Thunder for the given [`DetectedInstallation`].
///
/// Spawns the resolved launcher URI or executable in a detached child process without blocking.
pub fn launch_game(install: &DetectedInstallation) -> Result<(), GameError> {
    let target = build_launch_command(install);
    launch_target(&target)
}

/// Executes a pre-built [`LaunchTarget`].
pub fn launch_target(target: &LaunchTarget) -> Result<(), GameError> {
    match target {
        LaunchTarget::Uri { uri } => launch_uri(uri),
        LaunchTarget::Executable {
            program,
            args,
            working_dir,
        } => {
            let clean_program = strip_verbatim_prefix(program);
            if !clean_program.is_file() {
                return Err(GameError::LaunchFailed {
                    target: clean_program.display().to_string(),
                    reason: "executable does not exist".to_owned(),
                });
            }
            let clean_dir = strip_verbatim_prefix(working_dir);
            let mut cmd = Command::new(&clean_program);
            cmd.args(args);
            if clean_dir.is_dir() {
                cmd.current_dir(&clean_dir);
            }
            cmd.spawn().map_err(|e| GameError::LaunchFailed {
                target: clean_program.display().to_string(),
                reason: e.to_string(),
            })?;
            Ok(())
        }
    }
}

fn is_allowed_launch_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    trimmed.starts_with("steam://") || trimmed.starts_with("com.epicgames.launcher://")
}

fn launch_uri(uri: &str) -> Result<(), GameError> {
    if !is_allowed_launch_uri(uri) {
        return Err(GameError::LaunchFailed {
            target: uri.to_owned(),
            reason: "unsupported or unsafe launch URI scheme".to_owned(),
        });
    }

    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(uri)
            .spawn()
            .map_err(|e| GameError::LaunchFailed {
                target: uri.to_owned(),
                reason: e.to_string(),
            })?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(uri)
            .spawn()
            .map_err(|e| GameError::LaunchFailed {
                target: uri.to_owned(),
                reason: e.to_string(),
            })?;
        Ok(())
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(uri)
            .spawn()
            .map_err(|e| GameError::LaunchFailed {
                target: uri.to_owned(),
                reason: e.to_string(),
            })?;
        Ok(())
    }
}
