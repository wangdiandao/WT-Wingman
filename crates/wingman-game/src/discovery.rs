use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_sys::strip_verbatim_prefix;

use crate::error::GameError;
use crate::vdf::{
    parse_epic_manifest, parse_steam_app_manifest_installdir, parse_steam_library_folders,
};
use crate::version::read_game_version;

const WT_STEAM_APP_ID: &str = "236390";

/// Distribution channel / discovery origin of a War Thunder installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InstallSource {
    /// Installed via Steam (`libraryfolders.vdf`, Steam registry, or Steam App 236390).
    Steam,
    /// Installed via Gaijin Launcher / standalone installer.
    Gaijin,
    /// Installed via Epic Games Launcher.
    Epic,
    /// Manually selected or supplied by the user.
    Manual,
}

impl InstallSource {
    fn priority(self) -> u8 {
        match self {
            Self::Steam => 4,
            Self::Epic => 3,
            Self::Gaijin => 2,
            Self::Manual => 1,
        }
    }
}

/// A validated War Thunder installation discovered on the machine or supplied manually.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedInstallation {
    /// Canonicalized installation root directory (with Windows `\\?\` prefix stripped).
    pub root: PathBuf,
    /// Distribution channel / discovery origin.
    pub source: InstallSource,
    /// Detected client version (`content/pkg_main.ver`, `warthunder.yup`, or `aces.exe` PE info).
    pub version: Option<String>,
    /// Whether `config.blk` exists in the root.
    pub has_config_blk: bool,
    /// Whether an `aces` client binary exists (`aces.exe`, `win64/aces.exe`, etc.).
    pub has_aces_exe: bool,
    /// Whether the `content/` directory exists.
    pub has_content_dir: bool,
}

/// Official moddable surface paths inside a validated `<WT_ROOT>` installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamePaths {
    root: PathBuf,
}

impl GamePaths {
    /// Constructs a [`GamePaths`] view rooted at `root`.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Root installation directory (`<WT_ROOT>`).
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<WT_ROOT>/config.blk`.
    #[must_use]
    pub fn config_blk(&self) -> PathBuf {
        self.root.join("config.blk")
    }

    /// `<WT_ROOT>/config.blk.wt-wingman.bak`.
    #[must_use]
    pub fn config_blk_backup(&self) -> PathBuf {
        self.root.join(crate::config_blk::CONFIG_BACKUP_FILENAME)
    }

    /// `<WT_ROOT>/UserSkins`.
    #[must_use]
    pub fn user_skins_dir(&self) -> PathBuf {
        self.root.join("UserSkins")
    }

    /// `<WT_ROOT>/sound/mod`.
    #[must_use]
    pub fn sound_mod_dir(&self) -> PathBuf {
        self.root.join("sound").join("mod")
    }

    /// Legacy `<WT_ROOT>/UserSights`.
    #[must_use]
    pub fn user_sights_dir(&self) -> PathBuf {
        self.root.join("UserSights")
    }

    /// `<WT_ROOT>/lang`.
    #[must_use]
    pub fn lang_dir(&self) -> PathBuf {
        self.root.join("lang")
    }

    /// `<WT_ROOT>/lang/localization.blk`.
    #[must_use]
    pub fn localization_blk(&self) -> PathBuf {
        self.lang_dir().join("localization.blk")
    }

    /// `<WT_ROOT>/UserMissions`.
    #[must_use]
    pub fn user_missions_dir(&self) -> PathBuf {
        self.root.join("UserMissions")
    }

    /// `<WT_ROOT>/content`.
    #[must_use]
    pub fn content_dir(&self) -> PathBuf {
        self.root.join("content")
    }

    /// `<WT_ROOT>/content/pkg_local`.
    #[must_use]
    pub fn content_pkg_local_dir(&self) -> PathBuf {
        self.content_dir().join("pkg_local")
    }

    /// Strict whitelist check: returns `true` only if `path` lies inside one of War Thunder's
    /// official user-customization surfaces under `<WT_ROOT>`:
    /// - `config.blk`, `config.blk.wt-wingman.bak`, or root custom hangar/mission `*.blk` files
    /// - `UserSkins/`, `sound/mod/`, `UserSights/`, `UserMissions/`, `lang/`
    /// - `content/pkg_local/` (and non-official custom `content/<pkg>/...` subdirectories)
    #[must_use]
    pub fn is_within_allowed_surface(&self, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return false;
        };
        let mut comps = rel.components();
        let Some(first) = comps.next() else {
            return false;
        };
        if rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        }) {
            return false;
        }
        let first_str = first.as_os_str().to_string_lossy();
        let first_lower = first_str.to_ascii_lowercase();
        if first_lower == "config.blk"
            || first_str.eq_ignore_ascii_case(crate::config_blk::CONFIG_BACKUP_FILENAME)
            || (first_lower.ends_with(".blk") && first_lower != ".blk")
        {
            return comps.next().is_none();
        }
        if first_str.eq_ignore_ascii_case("UserSkins")
            || first_str.eq_ignore_ascii_case("UserSights")
            || first_str.eq_ignore_ascii_case("UserMissions")
            || first_str.eq_ignore_ascii_case("lang")
        {
            return has_normal_child(&mut comps);
        }
        if first_str.eq_ignore_ascii_case("sound")
            && let Some(second) = comps.next()
            && second
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case("mod")
        {
            return has_normal_child(&mut comps);
        }
        if first_str.eq_ignore_ascii_case("content")
            && let Some(second) = comps.next()
        {
            let second_lower = second.as_os_str().to_string_lossy().to_ascii_lowercase();
            // Always allow `content/pkg_local/...` (official local custom content package),
            // requiring at least one nested child component so the root directory itself
            // can never be targeted for deletion.
            if second_lower == "pkg_local" {
                return has_normal_child(&mut comps);
            }
            // For other `content/<pkg>/...` custom packages, require a nested path (blocking
            // top-level `content/*.ver` files) and reject official War Thunder content packages.
            if has_normal_child(&mut comps) && !is_official_content_package(&second_lower) {
                return true;
            }
        }
        false
    }
}

fn has_normal_child(comps: &mut std::path::Components<'_>) -> bool {
    comps.any(|c| matches!(c, std::path::Component::Normal(seg) if !seg.is_empty()))
}

/// Discovered War Thunder `UserSights` directory (either per-UID modern path or legacy game root).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSightsLocation {
    /// Directory path where `UserSights` live.
    pub path: PathBuf,
    /// Account numeric UID when located under `Saves/<UID>/production/UserSights`.
    pub account_uid: Option<String>,
    /// `true` when pointing at legacy `<WT_ROOT>/UserSights`.
    pub is_legacy_game_dir: bool,
}

/// Validates that `path` is a real War Thunder installation root directory and extracts its
/// metadata, tagging the source as [`InstallSource::Manual`].
pub fn validate_game_root(path: &Path) -> Result<DetectedInstallation, GameError> {
    validate_game_root_with_source(path, InstallSource::Manual)
}

/// Validates a War Thunder installation root directory with an explicit [`InstallSource`].
pub fn validate_game_root_with_source(
    path: &Path,
    source: InstallSource,
) -> Result<DetectedInstallation, GameError> {
    if !path.is_dir() {
        return Err(GameError::InvalidGameRoot {
            path: path.to_path_buf(),
            reason: "directory does not exist".to_owned(),
        });
    }

    let has_config_blk = path.join("config.blk").is_file();
    let has_aces_exe = has_aces_binary(path);
    let has_content_dir = path.join("content").is_dir();
    let has_launcher_marker = path.join("beac_wt_mlauncher.exe").is_file()
        || path.join("gaijin_downloader.exe").is_file()
        || path.join("warthunder.yup").is_file()
        || (has_content_dir && path.join("launcher.exe").is_file());

    if !(has_config_blk || has_aces_exe || has_launcher_marker) {
        return Err(GameError::InvalidGameRoot {
            path: path.to_path_buf(),
            reason: "missing War Thunder markers (config.blk, aces.exe/win64/aces.exe, or launcher/content files)".to_owned(),
        });
    }

    let canonical = fs::canonicalize(path)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(path));
    let version = read_game_version(&canonical);

    Ok(DetectedInstallation {
        root: canonical,
        source,
        version,
        has_config_blk,
        has_aces_exe,
        has_content_dir,
    })
}

fn has_aces_binary(root: &Path) -> bool {
    [
        "aces.exe",
        "win64/aces.exe",
        "win32/aces.exe",
        "win64/aces_BE.exe",
        "linux64/aces",
        "WarThunderLauncher.app",
    ]
    .iter()
    .any(|rel| root.join(rel).exists())
}

fn is_official_content_package(second_lower: &str) -> bool {
    second_lower.starts_with("pkg_main")
        || second_lower.starts_with("pkg_hq")
        || second_lower.starts_with("pkg_uhq")
        || second_lower.starts_with("pkg_ships")
        || second_lower.starts_with("pkg_china")
        || second_lower.starts_with("pkg_dev")
        || second_lower.starts_with("pkg_cockpits")
        || second_lower.starts_with("pkg_tanks")
        || second_lower.starts_with("uhq_")
        || matches!(
            second_lower,
            "base"
                | "hq_tex"
                | "common"
                | "manmade_common"
                | "nature_common"
                | "anim_common"
                | "hc_pacific"
                | "e_ww2_common"
                | "aircraft"
                | "tanks"
                | "ships"
        )
}

/// Discovers War Thunder installations across all supported sources on this machine:
/// - Steam (registry + `libraryfolders.vdf` + `appmanifest_236390.acf`)
/// - Gaijin Launcher / Standalone (Windows Uninstall registry, Gaijin registry, `%LOCALAPPDATA%\WarThunder`, launcher configs)
/// - Epic Games Launcher manifests (`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`)
/// - Common root paths across mounted fixed drives
///
/// Results are validated, canonicalized, and deduplicated.
#[must_use]
pub fn discover_installations() -> Vec<DetectedInstallation> {
    let mut candidates = Vec::new();
    collect_steam_candidates(&mut candidates);
    collect_gaijin_candidates(&mut candidates);
    collect_epic_candidates(&mut candidates);
    collect_common_drive_candidates(&mut candidates);
    discover_from_candidates(&candidates)
}

/// Validates and deduplicates an explicit list of `(path, source)` candidate installations.
///
/// Useful for deterministic headless tests and combining user-known paths with auto-discovery.
#[must_use]
pub fn discover_from_candidates(
    candidates: &[(PathBuf, InstallSource)],
) -> Vec<DetectedInstallation> {
    let mut by_key: HashMap<String, DetectedInstallation> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for (path, source) in candidates {
        let Ok(inst) = validate_game_root_with_source(path, *source) else {
            continue;
        };
        let key = normalize_dedup_key(&inst.root);
        if let Some(existing) = by_key.get_mut(&key) {
            if inst.source.priority() > existing.source.priority() {
                existing.source = inst.source;
            }
            if existing.version.is_none() && inst.version.is_some() {
                existing.version = inst.version;
            }
        } else {
            order.push(key.clone());
            by_key.insert(key, inst);
        }
    }

    order
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .collect()
}

/// Discovers War Thunder `UserSights` directories across per-account `Saves/<UID>/production/UserSights`
/// locations as well as legacy `<game_root>/UserSights`.
#[must_use]
pub fn discover_user_sights_dirs(game_root: Option<&Path>) -> Vec<UserSightsLocation> {
    discover_user_sights_in(&candidate_saves_dirs(), game_root)
}

/// Testable helper discovering per-account `Saves/<UID>/production/UserSights` under explicit
/// `saves_bases` directories plus optional legacy `<game_root>/UserSights`.
#[must_use]
pub fn discover_user_sights_in(
    saves_bases: &[PathBuf],
    game_root: Option<&Path>,
) -> Vec<UserSightsLocation> {
    let mut results = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    for saves_dir in saves_bases {
        let Ok(read_dir) = fs::read_dir(saves_dir) else {
            continue;
        };
        let mut entries: Vec<fs::DirEntry> = read_dir.flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let uid_dir = entry.path();
            if !uid_dir.is_dir() {
                continue;
            }
            let uid_name = entry.file_name().to_string_lossy().into_owned();
            if uid_name.is_empty() || !uid_name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let sights_dir = uid_dir.join("production").join("UserSights");
            if sights_dir.is_dir() {
                let clean = fs::canonicalize(&sights_dir)
                    .map(|p| strip_verbatim_prefix(&p))
                    .unwrap_or(sights_dir);
                let key = normalize_dedup_key(&clean);
                if !seen.contains(&key) {
                    seen.push(key);
                    results.push(UserSightsLocation {
                        path: clean,
                        account_uid: Some(uid_name),
                        is_legacy_game_dir: false,
                    });
                }
            }
        }
    }

    if let Some(root) = game_root {
        let legacy = root.join("UserSights");
        if legacy.is_dir() {
            let clean = fs::canonicalize(&legacy)
                .map(|p| strip_verbatim_prefix(&p))
                .unwrap_or(legacy);
            let key = normalize_dedup_key(&clean);
            if !seen.contains(&key) {
                results.push(UserSightsLocation {
                    path: clean,
                    account_uid: None,
                    is_legacy_game_dir: true,
                });
            }
        }
    }

    results
}

fn candidate_saves_dirs() -> Vec<PathBuf> {
    let mut bases = Vec::new();
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

        // Respect redirected Windows Documents folder (`Shell Folders` / `User Shell Folders`).
        for subkey in [
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders",
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
        ] {
            if let Ok(key) =
                RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(subkey, KEY_READ)
                && let Ok(docs) = key.get_value::<String, _>("Personal")
            {
                let expanded = expand_userprofile_var(&docs);
                if !expanded.trim().is_empty() {
                    bases.push(
                        PathBuf::from(expanded)
                            .join("My Games")
                            .join("WarThunder")
                            .join("Saves"),
                    );
                }
            }
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(profile);
            bases.push(
                home.join("Documents")
                    .join("My Games")
                    .join("WarThunder")
                    .join("Saves"),
            );
            bases.push(
                home.join("OneDrive")
                    .join("Documents")
                    .join("My Games")
                    .join("WarThunder")
                    .join("Saves"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            bases.push(home.join("My Games").join("WarThunder").join("Saves"));
            bases.push(
                home.join("Documents")
                    .join("My Games")
                    .join("WarThunder")
                    .join("Saves"),
            );
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            bases.push(home.join(".config").join("WarThunder").join("Saves"));
            bases.push(
                home.join(".local/share/Steam/steamapps/compatdata/236390/pfx/drive_c/users/steamuser/Documents/My Games/WarThunder/Saves"),
            );
        }
    }
    bases
}

fn normalize_dedup_key(path: &Path) -> String {
    let s = strip_verbatim_prefix(path).to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        s.trim_end_matches(['\\', '/']).to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s.trim_end_matches('/').to_owned()
    }
}

fn collect_steam_candidates(out: &mut Vec<(PathBuf, InstallSource)>) {
    let mut steam_roots = Vec::new();

    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

        // HKCU\Software\Valve\Steam
        if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(r"Software\Valve\Steam", KEY_READ)
        {
            if let Ok(path) = key.get_value::<String, _>("SteamPath") {
                steam_roots.push(PathBuf::from(path));
            }
            if let Ok(exe) = key.get_value::<String, _>("SteamExe")
                && let Some(parent) = Path::new(&exe).parent()
            {
                steam_roots.push(parent.to_path_buf());
            }
        }

        // HKLM\SOFTWARE\WOW6432Node\Valve\Steam and HKLM\SOFTWARE\Valve\Steam
        for subkey in [r"SOFTWARE\WOW6432Node\Valve\Steam", r"SOFTWARE\Valve\Steam"] {
            if let Ok(key) =
                RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(subkey, KEY_READ)
                && let Ok(path) = key.get_value::<String, _>("InstallPath")
            {
                steam_roots.push(PathBuf::from(path));
            }
        }

        // Direct Steam App 236390 Uninstall registry entry
        for subkey in [
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 236390",
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 236390",
        ] {
            if let Ok(key) =
                RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(subkey, KEY_READ)
                && let Ok(loc) = key.get_value::<String, _>("InstallLocation")
                && !loc.trim().is_empty()
            {
                out.push((PathBuf::from(loc.trim()), InstallSource::Steam));
            }
        }

        for env_var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(env_var) {
                steam_roots.push(PathBuf::from(base).join("Steam"));
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            steam_roots.push(home.join(".local/share/Steam"));
            steam_roots.push(home.join(".steam/steam"));
            steam_roots.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
            steam_roots.push(home.join("Library/Application Support/Steam"));
        }
    }

    let mut libraries = Vec::new();
    for root in steam_roots {
        libraries.push(root.clone());
        for vdf_rel in ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"] {
            let vdf_path = root.join(vdf_rel);
            if let Ok(content) = fs::read_to_string(&vdf_path) {
                libraries.extend(parse_steam_library_folders(&content));
            }
        }
    }

    for lib in libraries {
        let steamapps = lib.join("steamapps");
        // Check appmanifest_236390.acf for exact installdir first.
        let acf = steamapps.join(format!("appmanifest_{WT_STEAM_APP_ID}.acf"));
        if let Ok(content) = fs::read_to_string(&acf)
            && let Some(installdir) = parse_steam_app_manifest_installdir(&content)
        {
            out.push((
                steamapps.join("common").join(installdir),
                InstallSource::Steam,
            ));
        }
        out.push((
            steamapps.join("common").join("War Thunder"),
            InstallSource::Steam,
        ));
    }
}

fn collect_gaijin_candidates(out: &mut Vec<(PathBuf, InstallSource)>) {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

        // Uninstall registry entries across HKCU and HKLM (64-bit & WOW6432Node).
        let uninstall_roots = [
            (
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
        ];

        for (hive, path) in uninstall_roots {
            let Ok(root_key) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ) else {
                continue;
            };
            for sub_name in root_key.enum_keys().flatten() {
                let Ok(sub) = root_key.open_subkey_with_flags(&sub_name, KEY_READ) else {
                    continue;
                };
                let display_name = sub
                    .get_value::<String, _>("DisplayName")
                    .unwrap_or_default();
                let publisher = sub.get_value::<String, _>("Publisher").unwrap_or_default();
                let combined =
                    format!("{sub_name} {display_name} {publisher}").to_ascii_lowercase();
                if !combined.contains("war thunder") && !combined.contains("warthunder") {
                    continue;
                }
                let source = if sub_name.to_ascii_lowercase().starts_with("steam app") {
                    InstallSource::Steam
                } else {
                    InstallSource::Gaijin
                };

                if let Ok(loc) = sub.get_value::<String, _>("InstallLocation")
                    && !loc.trim().is_empty()
                {
                    out.push((PathBuf::from(clean_registry_path(&loc)), source));
                }
                for val_name in ["DisplayIcon", "UninstallString"] {
                    if let Ok(raw) = sub.get_value::<String, _>(val_name)
                        && let Some(dir) = extract_dir_from_command_or_icon(&raw)
                    {
                        out.push((dir, source));
                    }
                }
            }
        }

        // Gaijin-specific registry keys.
        for (hive, subkey) in [
            (HKEY_CURRENT_USER, r"Software\Gaijin\WarThunder"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\Gaijin\WarThunder"),
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Gaijin\WarThunder",
            ),
            (HKEY_CURRENT_USER, r"Software\Gaijin\NetAgent"),
        ] {
            if let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(subkey, KEY_READ) {
                for value_name in ["InstallDir", "InstallLocation", "Path", "GameDir", ""] {
                    if let Ok(val) = key.get_value::<String, _>(value_name)
                        && !val.trim().is_empty()
                    {
                        let cleaned = clean_registry_path(&val);
                        let p = PathBuf::from(&cleaned);
                        if p.is_file() {
                            if let Some(parent) = p.parent() {
                                out.push((parent.to_path_buf(), InstallSource::Gaijin));
                            }
                        } else {
                            out.push((p, InstallSource::Gaijin));
                        }
                    }
                }
            }
        }

        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local_path = PathBuf::from(local);
            out.push((local_path.join("WarThunder"), InstallSource::Gaijin));
            out.push((local_path.join("War Thunder"), InstallSource::Gaijin));
            out.push((
                local_path.join("Gaijin").join("WarThunder"),
                InstallSource::Gaijin,
            ));
        }

        for env_var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(env_var) {
                let base_path = PathBuf::from(base);
                out.push((base_path.join("WarThunder"), InstallSource::Gaijin));
                out.push((base_path.join("War Thunder"), InstallSource::Gaijin));
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            out.push((home.join("WarThunder"), InstallSource::Gaijin));
            out.push((home.join("War Thunder"), InstallSource::Gaijin));
            out.push((home.join(".local/share/WarThunder"), InstallSource::Gaijin));
        }
    }
}

fn collect_epic_candidates(out: &mut Vec<(PathBuf, InstallSource)>) {
    #[cfg(windows)]
    {
        let program_data = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let manifests_dir = program_data
            .join("Epic")
            .join("EpicGamesLauncher")
            .join("Data")
            .join("Manifests");
        let Ok(entries) = fs::read_dir(&manifests_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("item"))
                && let Ok(content) = fs::read_to_string(&path)
                && let Some(loc) = parse_epic_manifest(&content)
            {
                out.push((loc, InstallSource::Epic));
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = out;
    }
}

fn collect_common_drive_candidates(out: &mut Vec<(PathBuf, InstallSource)>) {
    #[cfg(windows)]
    {
        for drive_root in mounted_fixed_drives() {
            out.push((drive_root.join("War Thunder"), InstallSource::Gaijin));
            out.push((drive_root.join("WarThunder"), InstallSource::Gaijin));
            out.push((
                drive_root.join("Games").join("War Thunder"),
                InstallSource::Gaijin,
            ));
            out.push((
                drive_root.join("Games").join("WarThunder"),
                InstallSource::Gaijin,
            ));
            out.push((
                drive_root
                    .join("SteamLibrary")
                    .join("steamapps")
                    .join("common")
                    .join("War Thunder"),
                InstallSource::Steam,
            ));
            out.push((
                drive_root
                    .join("Steam")
                    .join("steamapps")
                    .join("common")
                    .join("War Thunder"),
                InstallSource::Steam,
            ));
            out.push((
                drive_root
                    .join("Program Files (x86)")
                    .join("Steam")
                    .join("steamapps")
                    .join("common")
                    .join("War Thunder"),
                InstallSource::Steam,
            ));
            out.push((
                drive_root
                    .join("Program Files")
                    .join("Steam")
                    .join("steamapps")
                    .join("common")
                    .join("War Thunder"),
                InstallSource::Steam,
            ));
            out.push((
                drive_root
                    .join("Program Files")
                    .join("Epic Games")
                    .join("WarThunder"),
                InstallSource::Epic,
            ));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = out;
    }
}

#[cfg(windows)]
fn mounted_fixed_drives() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    // DRIVE_FIXED = 3, DRIVE_REMOVABLE = 2 (we only probe fixed drives to avoid slow USB/CD-ROM/network stalls).
    const DRIVE_FIXED: u32 = 3;

    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit) as char;
        let root_w: [u16; 4] = [letter as u16, b':' as u16, b'\\' as u16, 0];
        let dtype = unsafe { GetDriveTypeW(root_w.as_ptr()) };
        if dtype == DRIVE_FIXED {
            drives.push(PathBuf::from(format!("{letter}:\\")));
        }
    }
    drives
}

#[cfg(windows)]
fn expand_userprofile_var(raw: &str) -> String {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let profile_str = profile.to_string_lossy();
        raw.replace("%USERPROFILE%", &profile_str)
            .replace("%UserProfile%", &profile_str)
    } else {
        raw.to_owned()
    }
}

#[cfg(windows)]
fn clean_registry_path(raw: &str) -> String {
    raw.trim().trim_matches('"').to_owned()
}

#[cfg(windows)]
fn extract_dir_from_command_or_icon(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        let before_comma = trimmed.split(',').next().unwrap_or(trimmed);
        // Handle unquoted paths ending in .exe even with spaces.
        if let Some(idx) = before_comma.to_ascii_lowercase().find(".exe") {
            &before_comma[..idx + 4]
        } else {
            before_comma.split_whitespace().next()?
        }
    };
    let exe_path = Path::new(exe_str.trim());
    let parent = exe_path.parent()?;
    if parent.as_os_str().is_empty() {
        None
    } else {
        Some(parent.to_path_buf())
    }
}
