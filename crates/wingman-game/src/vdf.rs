use std::path::PathBuf;

use serde_json::Value;

/// Parses a Steam `libraryfolders.vdf` file and extracts all configured Steam library root paths.
///
/// Supports both modern Steam VDF format (`"path" "D:\\SteamLibrary"`) and legacy VDF format
/// (`"1" "D:\\SteamLibrary"` directly under `"LibraryFolders"`).
#[must_use]
pub fn parse_steam_library_folders(vdf_content: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let tokens = tokenize_vdf(vdf_content);

    let mut depth = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        match &tokens[i] {
            VdfToken::OpenBrace => {
                depth += 1;
                i += 1;
            }
            VdfToken::CloseBrace => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            VdfToken::String(key) => {
                if let Some(VdfToken::String(val)) = tokens.get(i + 1) {
                    let is_modern_path = key.eq_ignore_ascii_case("path");
                    let is_legacy_numeric_path = depth == 1
                        && key.chars().all(|c| c.is_ascii_digit())
                        && looks_like_path(val);
                    if (is_modern_path || is_legacy_numeric_path) && !val.trim().is_empty() {
                        push_unique_path(&mut paths, PathBuf::from(val.trim()));
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
    }

    paths
}

/// Parses a Steam `appmanifest_<appid>.acf` file and extracts its `"installdir"` value.
#[must_use]
pub fn parse_steam_app_manifest_installdir(acf_content: &str) -> Option<String> {
    let tokens = tokenize_vdf(acf_content);
    let mut i = 0usize;
    while i + 1 < tokens.len() {
        if let (VdfToken::String(key), VdfToken::String(val)) = (&tokens[i], &tokens[i + 1]) {
            if key.eq_ignore_ascii_case("installdir") && !val.trim().is_empty() {
                return Some(val.trim().to_owned());
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    None
}

/// Parses an Epic Games Launcher `.item` manifest JSON and returns `InstallLocation` if the
/// manifest belongs to War Thunder.
#[must_use]
pub fn parse_epic_manifest(json_content: &str) -> Option<PathBuf> {
    let value: Value = serde_json::from_str(json_content).ok()?;
    let obj = value.as_object()?;

    let display_name = obj.get("DisplayName").and_then(Value::as_str).unwrap_or("");
    let app_name = obj.get("AppName").and_then(Value::as_str).unwrap_or("");
    let launch_exe = obj
        .get("LaunchExecutable")
        .and_then(Value::as_str)
        .unwrap_or("");

    let is_wt = display_name.to_ascii_lowercase().contains("war thunder")
        || app_name.to_ascii_lowercase().contains("warthunder")
        || launch_exe.to_ascii_lowercase().contains("aces.exe")
        || launch_exe
            .to_ascii_lowercase()
            .contains("beac_wt_mlauncher");

    if !is_wt {
        return None;
    }

    let install_loc = obj.get("InstallLocation")?.as_str()?.trim();
    if install_loc.is_empty() {
        None
    } else {
        Some(PathBuf::from(install_loc))
    }
}

#[derive(Debug)]
enum VdfToken {
    OpenBrace,
    CloseBrace,
    String(String),
}

fn tokenize_vdf(src: &str) -> Vec<VdfToken> {
    let mut tokens = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'{' {
            tokens.push(VdfToken::OpenBrace);
            i += 1;
            continue;
        }
        if b == b'}' {
            tokens.push(VdfToken::CloseBrace);
            i += 1;
            continue;
        }
        if b == b'"' {
            i += 1;
            let mut out = String::new();
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    let next = bytes[i + 1];
                    match next {
                        b'\\' => {
                            out.push('\\');
                            i += 2;
                            continue;
                        }
                        b'"' => {
                            out.push('"');
                            i += 2;
                            continue;
                        }
                        b'n' => {
                            out.push('\n');
                            i += 2;
                            continue;
                        }
                        b't' => {
                            out.push('\t');
                            i += 2;
                            continue;
                        }
                        _ => {}
                    }
                }
                if let Some(ch) = src[i..].chars().next() {
                    out.push(ch);
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(VdfToken::String(out));
            continue;
        }

        // Unquoted bare token
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'{' | b'}' | b'"')
        {
            i += 1;
        }
        if i > start {
            tokens.push(VdfToken::String(src[start..i].to_owned()));
        }
    }

    tokens
}

fn looks_like_path(s: &str) -> bool {
    s.contains('\\') || s.contains('/') || s.contains(':')
}

fn push_unique_path(list: &mut Vec<PathBuf>, candidate: PathBuf) {
    let key = candidate.to_string_lossy().to_ascii_lowercase();
    if !list
        .iter()
        .any(|existing| existing.to_string_lossy().to_ascii_lowercase() == key)
    {
        list.push(candidate);
    }
}
