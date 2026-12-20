use std::io;
use std::path::Path;
use std::process::Command;

use crate::error::SysError;
use crate::fs::strip_verbatim_prefix;

/// Opens a file or directory using the platform's default handler (File Explorer / Finder / xdg-open).
pub fn open_path(path: &Path) -> Result<(), SysError> {
    if !path.exists() {
        return Err(SysError::io(
            path,
            io::Error::new(io::ErrorKind::NotFound, "path does not exist"),
        ));
    }
    let clean = strip_verbatim_prefix(path);

    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(&clean)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: "explorer.exe".to_owned(),
                message: e.to_string(),
            })?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&clean)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: "open".to_owned(),
                message: e.to_string(),
            })?;
        Ok(())
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(&clean)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: "xdg-open".to_owned(),
                message: e.to_string(),
            })?;
        Ok(())
    }
}

/// Reveals a file or folder inside the system's file manager, selecting it when supported.
pub fn reveal_in_file_explorer(path: &Path) -> Result<(), SysError> {
    if !path.exists() {
        return Err(SysError::io(
            path,
            io::Error::new(io::ErrorKind::NotFound, "path does not exist"),
        ));
    }
    let clean = strip_verbatim_prefix(path);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let target_str = clean.to_string_lossy();
        let raw_arg = format!("/select,\"{target_str}\"");
        Command::new("explorer.exe")
            .raw_arg(&raw_arg)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: "explorer.exe".to_owned(),
                message: e.to_string(),
            })?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-R")
            .arg(&clean)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: "open".to_owned(),
                message: e.to_string(),
            })?;
        Ok(())
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let dir = if clean.is_dir() {
            clean.as_path()
        } else {
            clean.parent().unwrap_or(clean.as_path())
        };
        Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: "xdg-open".to_owned(),
                message: e.to_string(),
            })?;
        Ok(())
    }
}
