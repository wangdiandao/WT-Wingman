use std::fs;
use std::path::Path;

/// Reads the installed War Thunder client version from a validated game root directory.
///
/// Checks in order:
/// 1. `content/pkg_main.ver`
/// 2. `warthunder.yup`
/// 3. Windows PE `FileVersion` metadata on `win64/aces.exe`, `aces.exe`, `win64/aces_BE.exe`,
///    or `win32/aces.exe`
#[must_use]
pub fn read_game_version(game_root: &Path) -> Option<String> {
    if let Some(ver) = read_pkg_main_ver(game_root) {
        return Some(ver);
    }
    if let Some(ver) = read_yup_version(game_root) {
        return Some(ver);
    }
    for rel in [
        "win64/aces.exe",
        "aces.exe",
        "win64/aces_BE.exe",
        "win32/aces.exe",
    ] {
        let exe = game_root.join(rel);
        if exe.is_file()
            && let Some(ver) = read_pe_file_version(&exe)
        {
            return Some(ver);
        }
    }
    None
}

fn read_pkg_main_ver(game_root: &Path) -> Option<String> {
    let path = game_root.join("content").join("pkg_main.ver");
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if looks_like_version(trimmed) {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// Scans `warthunder.yup` (bencoded torrent/manifest file) for its `version` field or dotted
/// quad version string without assuming valid UTF-8 across the whole file.
fn read_yup_version(game_root: &Path) -> Option<String> {
    let path = game_root.join("warthunder.yup");
    let bytes = fs::read(path).ok()?;
    // Only inspect up to first 128 KiB where bencoded metadata keys live.
    let head = &bytes[..bytes.len().min(128 * 1024)];
    extract_version_from_yup_bytes(head)
}

/// Extracts a War Thunder version string from raw `warthunder.yup` bytes.
#[must_use]
pub fn extract_version_from_yup_bytes(bytes: &[u8]) -> Option<String> {
    // Bencoded Gaijin `.yup` files often encode `"7:version<len>:<ver>"` (for example `7:version9:2.43.0.45`).
    if let Some(pos) = find_subslice(bytes, b"7:version") {
        let after = &bytes[pos + b"7:version".len()..];
        if let Some(colon) = after.iter().position(|&b| b == b':')
            && let Ok(len_str) = std::str::from_utf8(&after[..colon])
            && let Ok(len) = len_str.parse::<usize>()
            && len > 0
            && len <= 32
            && let Some(val_bytes) = after.get(colon + 1..colon + 1 + len)
            && let Ok(val) = std::str::from_utf8(val_bytes)
            && looks_like_version(val.trim())
        {
            return Some(val.trim().to_owned());
        }
    }

    // Fallback: look for ASCII dotted quad `X.Y.Z.W` near `version` or standalone in header.
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(candidate) = std::str::from_utf8(&bytes[start..i])
                && is_four_part_version(candidate)
            {
                return Some(candidate.to_owned());
            }
        } else {
            i += 1;
        }
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn looks_like_version(s: &str) -> bool {
    if s.is_empty() || s.len() > 32 {
        return false;
    }
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() >= 2
        && parts.len() <= 4
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

fn is_four_part_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty() && part.len() <= 5 && part.bytes().all(|b| b.is_ascii_digit())
        })
}

#[cfg(windows)]
fn read_pe_file_version(path: &Path) -> Option<String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };

    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(wide_path.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }

    let mut buffer = vec![0u8; size as usize];
    let ok = unsafe {
        GetFileVersionInfoW(
            wide_path.as_ptr(),
            0,
            size,
            buffer.as_mut_ptr() as *mut c_void,
        )
    };
    if ok == 0 {
        return None;
    }

    let sub_block: [u16; 2] = [b'\\' as u16, 0];
    let mut value_ptr: *mut c_void = ptr::null_mut();
    let mut value_len: u32 = 0;
    let queried = unsafe {
        VerQueryValueW(
            buffer.as_ptr() as *const c_void,
            sub_block.as_ptr(),
            &mut value_ptr,
            &mut value_len,
        )
    };
    if queried == 0
        || value_ptr.is_null()
        || (value_len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
    {
        return None;
    }

    let info = unsafe { &*(value_ptr as *const VS_FIXEDFILEINFO) };
    let major = (info.dwFileVersionMS >> 16) & 0xFFFF;
    let minor = info.dwFileVersionMS & 0xFFFF;
    let build = (info.dwFileVersionLS >> 16) & 0xFFFF;
    let rev = info.dwFileVersionLS & 0xFFFF;
    if major == 0 && minor == 0 && build == 0 && rev == 0 {
        return None;
    }
    Some(format!("{major}.{minor}.{build}.{rev}"))
}

#[cfg(not(windows))]
fn read_pe_file_version(_path: &Path) -> Option<String> {
    None
}
