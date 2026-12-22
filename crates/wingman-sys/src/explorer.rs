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

/// Validates that `url` uses an allowed safe external scheme (`http://`, `https://`, or `mailto:`)
/// and contains no control characters or whitespace.
pub fn validate_safe_url(url: &str) -> Result<&str, SysError> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(SysError::ShellOpen("target URL must not be empty".into()));
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(SysError::ShellOpen(
            "target URL must not contain whitespace or control characters".into(),
        ));
    }

    let lower = trimmed.to_ascii_lowercase();
    let allowed = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:");
    if !allowed {
        return Err(SysError::ShellOpen(format!(
            "unsupported URL scheme in `{trimmed}` (only http://, https://, and mailto: are permitted)"
        )));
    }
    Ok(trimmed)
}

/// Opens a validated external URL (`http://`, `https://`, or `mailto:`) in the OS default browser
/// without spawning `cmd.exe`.
pub fn open_url(url: &str) -> Result<(), SysError> {
    let clean = validate_safe_url(url)?;

    #[cfg(windows)]
    {
        shell_execute_windows("open", clean, None, None)
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(clean)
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
            .arg(clean)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: "xdg-open".to_owned(),
                message: e.to_string(),
            })?;
        Ok(())
    }
}

/// Launches a downloaded native installer executable detached with optional arguments.
///
/// On Windows this invokes `ShellExecuteW("open", ...)` so NSIS installers with
/// `RequestExecutionLevel admin` trigger standard UAC elevation cleanly without `cmd.exe`.
pub fn launch_installer(installer_path: &Path, args: &[&str]) -> Result<(), SysError> {
    let raw = installer_path.to_string_lossy();
    if raw.trim().is_empty() || raw.chars().any(char::is_control) {
        return Err(SysError::ShellOpen(
            "installer path must not be empty or contain control characters".into(),
        ));
    }
    if !installer_path.is_file() {
        return Err(SysError::ShellOpen(format!(
            "installer path `{}` does not exist or is not a file",
            installer_path.display()
        )));
    }
    for arg in args {
        if arg.chars().any(char::is_control) {
            return Err(SysError::ShellOpen(
                "installer argument must not contain control characters".into(),
            ));
        }
    }

    let clean = strip_verbatim_prefix(installer_path);

    #[cfg(windows)]
    {
        let params = if args.is_empty() {
            None
        } else {
            Some(
                args.iter()
                    .map(|a| quote_windows_arg(a))
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        };
        let target = clean.to_string_lossy();
        let dir = clean.parent().map(|p| p.to_string_lossy().into_owned());
        shell_execute_windows("open", &target, params.as_deref(), dir.as_deref())
    }

    #[cfg(not(windows))]
    {
        Command::new(&clean)
            .args(args)
            .spawn()
            .map_err(|e| SysError::CommandFailed {
                program: clean.display().to_string(),
                message: e.to_string(),
            })?;
        Ok(())
    }
}

#[cfg(windows)]
fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c.is_whitespace() || c == '"') {
        return arg.to_owned();
    }
    let escaped = arg.replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
fn shell_execute_windows(
    verb: &str,
    file: &str,
    params: Option<&str>,
    dir: Option<&str>,
) -> Result<(), SysError> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;

    const SW_SHOWNORMAL: i32 = 1;

    let verb_w = to_wide_null(verb);
    let file_w = to_wide_null(file);
    let params_w = params.map(to_wide_null);
    let dir_w = dir.map(to_wide_null);

    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb_w.as_ptr(),
            file_w.as_ptr(),
            params_w.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
            dir_w.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
            SW_SHOWNORMAL,
        )
    } as isize;

    if result <= 32 {
        return Err(SysError::ShellOpen(format!(
            "ShellExecuteW failed with code {result}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_safe_url_allows_http_https_mailto_and_blocks_dangerous_schemes() {
        assert_eq!(
            validate_safe_url("  https://github.com/wangdiandao/WT-Wingman  ").unwrap(),
            "https://github.com/wangdiandao/WT-Wingman"
        );
        assert_eq!(
            validate_safe_url("http://127.0.0.1:8080/test").unwrap(),
            "http://127.0.0.1:8080/test"
        );
        assert_eq!(
            validate_safe_url("mailto:test@example.com").unwrap(),
            "mailto:test@example.com"
        );
        for bad in [
            "",
            "   ",
            "javascript:alert(1)",
            "file:///C:/Windows/calc.exe",
            "https://example.com/a b",
            "https://example.com/\nfoo",
        ] {
            assert!(validate_safe_url(bad).is_err(), "expected `{bad}` rejected");
        }
    }
}
