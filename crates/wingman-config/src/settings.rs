use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ConfigError;
use crate::paths::DataPaths;
use crate::playset::{
    DeleteActiveFallback, Playset, generate_playset_id, validate_unique_playset_name,
};

/// Current schema version for `settings.toml` and `local.toml`.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// Default accent theme seed color (Avionics Blue, ARGB `0xFF4E9AF1`).
pub const DEFAULT_THEME_SEED: u32 = 0xFF4E_9AF1;

/// Application color scheme / theme mode preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Follow the operating system's light/dark theme.
    #[default]
    System,
    /// Always use the light color scheme.
    Light,
    /// Always use the dark color scheme.
    Dark,
}

/// Supported UI language codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

impl Language {
    /// Returns the BCP-47 locale tag (`"zh-CN"` or `"en-US"`).
    pub const fn as_tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }
}

/// Strategy used when deploying managed mods from the library into `<WT_ROOT>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DeployStrategy {
    /// Prefer zero-copy NTFS hardlinks / directory junctions on the same volume,
    /// falling back to verified copy across volumes.
    #[default]
    AutoHardlink,
    /// Always copy files into `<WT_ROOT>` even when on the same volume.
    AlwaysCopy,
}

/// Visual layout density preference stored in the local machine domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiDensity {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

/// How a War Thunder installation directory was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameDirSource {
    Steam,
    GaijinLauncher,
    Manual,
}

/// Record of a discovered or manually added War Thunder game directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedGameDirRecord {
    /// Root path containing `config.blk` and game binaries.
    pub path: PathBuf,
    /// Discovery source.
    pub source: GameDirSource,
    /// Game client version extracted from `content/pkg_main.ver` (if present).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Unix timestamp (seconds) when this directory was last verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verified_at: Option<u64>,
}

/// Persisted main window bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

/// Syncable configuration domain persisted in `settings.toml`.
///
/// Contains user preferences, deployment strategy, playset definitions, and the active
/// playset selection (`None` = Vanilla / 纯净模式).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncableConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub language: Language,
    #[serde(default)]
    pub deploy_strategy: DeployStrategy,
    /// Color scheme mode (`system`, `light`, or `dark`).
    #[serde(default)]
    pub theme_mode: ThemeMode,
    /// Accent seed color in ARGB `0xAARRGGBB` format (default Avionics Blue `0xFF4E_9AF1`).
    #[serde(default = "default_theme_seed")]
    pub theme_seed: u32,
    /// Active playset ID. `None` represents the built-in virtual **Vanilla (`纯净模式`)** state.
    #[serde(default)]
    pub active_playset_id: Option<String>,
    /// User-defined named playsets.
    #[serde(default)]
    pub playsets: Vec<Playset>,
}

impl Default for SyncableConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            language: Language::default(),
            deploy_strategy: DeployStrategy::default(),
            theme_mode: ThemeMode::default(),
            theme_seed: DEFAULT_THEME_SEED,
            active_playset_id: None,
            playsets: Vec::new(),
        }
    }
}

impl SyncableConfig {
    /// Returns `true` when WT-Wingman is in Vanilla (`纯净模式`).
    pub fn is_vanilla(&self) -> bool {
        self.active_playset_id.is_none()
    }

    /// Returns all named playsets.
    pub fn list_playsets(&self) -> &[Playset] {
        &self.playsets
    }

    /// Finds a playset by its ID.
    pub fn get_playset(&self, id: &str) -> Option<&Playset> {
        self.playsets.iter().find(|p| p.id == id)
    }

    /// Mutably finds a playset by its ID.
    pub fn get_playset_mut(&mut self, id: &str) -> Option<&mut Playset> {
        self.playsets.iter_mut().find(|p| p.id == id)
    }

    /// Returns the currently active playset, or `None` when in Vanilla (`纯净模式`).
    pub fn active_playset(&self) -> Option<&Playset> {
        let id = self.active_playset_id.as_deref()?;
        self.get_playset(id)
    }

    /// Sets the active playset (`None` enters Vanilla / 纯净模式).
    pub fn set_active_playset(&mut self, id: Option<&str>) -> Result<(), ConfigError> {
        match id {
            None => {
                self.active_playset_id = None;
                Ok(())
            }
            Some(target) => {
                if self.get_playset(target).is_some() {
                    self.active_playset_id = Some(target.to_string());
                    Ok(())
                } else {
                    Err(ConfigError::PlaysetNotFound(target.to_string()))
                }
            }
        }
    }

    /// Creates a new playset with a unique non-empty name.
    pub fn create_playset(&mut self, name: impl AsRef<str>) -> Result<&Playset, ConfigError> {
        let clean_name = validate_unique_playset_name(name.as_ref(), &self.playsets, None)?;
        let id = generate_playset_id(&clean_name, &self.playsets);
        self.playsets.push(Playset::new(id, clean_name));
        Ok(self.playsets.last().expect("just pushed"))
    }

    /// Renames an existing playset, enforcing non-empty uniqueness.
    pub fn rename_playset(
        &mut self,
        id: &str,
        new_name: impl AsRef<str>,
    ) -> Result<&Playset, ConfigError> {
        if self.get_playset(id).is_none() {
            return Err(ConfigError::PlaysetNotFound(id.to_string()));
        }
        let clean_name = validate_unique_playset_name(new_name.as_ref(), &self.playsets, Some(id))?;
        let ps = self
            .get_playset_mut(id)
            .ok_or_else(|| ConfigError::PlaysetNotFound(id.to_string()))?;
        ps.name = clean_name;
        Ok(ps)
    }

    /// Clones an existing playset under a new unique name, preserving all enabled mods
    /// (including hangar & missions), sound priority order, disabled sound banks, and
    /// localization order.
    pub fn clone_playset(
        &mut self,
        source_id: &str,
        new_name: impl AsRef<str>,
    ) -> Result<&Playset, ConfigError> {
        let source = self
            .get_playset(source_id)
            .ok_or_else(|| ConfigError::PlaysetNotFound(source_id.to_string()))?
            .clone();
        let clean_name = validate_unique_playset_name(new_name.as_ref(), &self.playsets, None)?;
        let id = generate_playset_id(&clean_name, &self.playsets);
        let mut cloned = Playset::new(id, clean_name);
        cloned.enabled_skins = source.enabled_skins;
        cloned.enabled_sounds = source.enabled_sounds;
        cloned.disabled_sound_banks = source.disabled_sound_banks;
        cloned.enabled_sights = source.enabled_sights;
        cloned.enabled_locs = source.enabled_locs;
        cloned.enabled_hangar = source.enabled_hangar;
        cloned.enabled_missions = source.enabled_missions;
        self.playsets.push(cloned);
        Ok(self.playsets.last().expect("just pushed"))
    }

    /// Duplicates an existing playset under a new unique name and ID, returning an owned clone of
    /// the newly created [`Playset`].
    pub fn duplicate_playset(
        &mut self,
        source_id: &str,
        new_name: impl AsRef<str>,
    ) -> Result<Playset, ConfigError> {
        self.clone_playset(source_id, new_name).cloned()
    }

    /// Deletes a playset by ID. If it was active, falls back cleanly to Vanilla (`None`).
    pub fn delete_playset(&mut self, id: &str) -> Result<Playset, ConfigError> {
        self.delete_playset_with_fallback(id, DeleteActiveFallback::Vanilla)
    }

    /// Deletes a playset by ID with a configurable fallback when deleting the active playset.
    pub fn delete_playset_with_fallback(
        &mut self,
        id: &str,
        fallback: DeleteActiveFallback,
    ) -> Result<Playset, ConfigError> {
        let pos = self
            .playsets
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| ConfigError::PlaysetNotFound(id.to_string()))?;
        let removed = self.playsets.remove(pos);

        if self.active_playset_id.as_deref() == Some(id) {
            self.active_playset_id = match fallback {
                DeleteActiveFallback::Vanilla => None,
                DeleteActiveFallback::FirstRemainingOrVanilla => {
                    self.playsets.first().map(|p| p.id.clone())
                }
            };
        }

        Ok(removed)
    }

    /// Validates invariants after deserialization (e.g. if `active_playset_id` points to
    /// a missing playset, safely falls back to Vanilla `None`).
    pub fn sanitize(&mut self) {
        if let Some(active) = &self.active_playset_id
            && !self.playsets.iter().any(|p| &p.id == active)
        {
            self.active_playset_id = None;
        }
    }
}

/// Local-machine configuration domain persisted in `local.toml`.
///
/// Contains machine-specific paths (`game_dir`, `known_game_dirs`, `backup_dir`),
/// window geometry, and visual density.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMachineConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub game_dir: Option<PathBuf>,
    #[serde(default)]
    pub known_game_dirs: Vec<DetectedGameDirRecord>,
    /// Managed library & backup root directory. Defaults under the application install directory
    /// (`<exe_dir>/WT-Wingman-Data`) with `library/` and `backups/` subdirectories inside.
    #[serde(default = "DataPaths::default_backup_dir")]
    pub backup_dir: PathBuf,
    #[serde(default)]
    pub window_geometry: Option<WindowGeometry>,
    #[serde(default)]
    pub ui_density: UiDensity,
    /// Additional `UserSights` directories to mirror deployed sights into (e.g. secondary accounts
    /// under `Saves/<UID>/production/UserSights`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_user_sights_dirs: Vec<PathBuf>,
    /// Optional explicit `UserSights` deployment directory override (e.g. selecting a specific
    /// account UID under `Saves/<UID>/production/UserSights`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_sights_dir_override: Option<PathBuf>,
    /// Whether WT-Wingman automatically checks GitHub Releases for updates on startup.
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Release version tag explicitly skipped by the user (without leading `v`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_update_version: Option<String>,
}

impl Default for LocalMachineConfig {
    fn default() -> Self {
        Self::with_backup_dir(DataPaths::default_backup_dir())
    }
}

impl LocalMachineConfig {
    /// Creates a [`LocalMachineConfig`] with an explicit `backup_dir`.
    pub fn with_backup_dir(backup_dir: impl Into<PathBuf>) -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            game_dir: None,
            known_game_dirs: Vec::new(),
            backup_dir: backup_dir.into(),
            window_geometry: None,
            ui_density: UiDensity::default(),
            extra_user_sights_dirs: Vec::new(),
            user_sights_dir_override: None,
            auto_check_updates: true,
            skipped_update_version: None,
        }
    }

    /// Upserts a detected game directory record (deduplicated by `path`).
    pub fn upsert_known_game_dir(&mut self, record: DetectedGameDirRecord) {
        if let Some(existing) = self
            .known_game_dirs
            .iter_mut()
            .find(|r| r.path == record.path)
        {
            *existing = record;
        } else {
            self.known_game_dirs.push(record);
        }
    }
}

/// Unified application settings projection combining [`SyncableConfig`] and [`LocalMachineConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub language: Language,
    pub game_dir: Option<PathBuf>,
    pub known_game_dirs: Vec<DetectedGameDirRecord>,
    pub backup_dir: PathBuf,
    pub deploy_strategy: DeployStrategy,
    /// Color scheme mode (`system`, `light`, or `dark`).
    #[serde(default)]
    pub theme_mode: ThemeMode,
    /// Accent seed color in ARGB `0xAARRGGBB` format (default Avionics Blue `0xFF4E_9AF1`).
    #[serde(default = "default_theme_seed")]
    pub theme_seed: u32,
    /// `None` = Vanilla (`纯净模式`), `Some(id)` = active playset.
    pub active_playset_id: Option<String>,
    #[serde(default)]
    pub ui_density: UiDensity,
    #[serde(default)]
    pub window_geometry: Option<WindowGeometry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_user_sights_dirs: Vec<PathBuf>,
    /// Whether WT-Wingman automatically checks GitHub Releases for updates on startup.
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Release version tag explicitly skipped by the user (without leading `v`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_update_version: Option<String>,
}

impl AppSettings {
    /// Builds a unified [`AppSettings`] view from the two persisted domains.
    pub fn from_domains(syncable: &SyncableConfig, local: &LocalMachineConfig) -> Self {
        Self {
            language: syncable.language,
            game_dir: local.game_dir.clone(),
            known_game_dirs: local.known_game_dirs.clone(),
            backup_dir: local.backup_dir.clone(),
            deploy_strategy: syncable.deploy_strategy,
            theme_mode: syncable.theme_mode,
            theme_seed: syncable.theme_seed,
            active_playset_id: syncable.active_playset_id.clone(),
            ui_density: local.ui_density,
            window_geometry: local.window_geometry,
            extra_user_sights_dirs: local.extra_user_sights_dirs.clone(),
            auto_check_updates: local.auto_check_updates,
            skipped_update_version: local.skipped_update_version.clone(),
        }
    }

    /// Applies this unified settings view back into the two persisted domains.
    pub fn apply_to_domains(
        &self,
        syncable: &mut SyncableConfig,
        local: &mut LocalMachineConfig,
    ) -> Result<(), ConfigError> {
        syncable.set_active_playset(self.active_playset_id.as_deref())?;
        syncable.language = self.language;
        syncable.deploy_strategy = self.deploy_strategy;
        syncable.theme_mode = self.theme_mode;
        syncable.theme_seed = self.theme_seed;
        local.game_dir = self.game_dir.clone();
        local.known_game_dirs = self.known_game_dirs.clone();
        local.backup_dir = self.backup_dir.clone();
        local.ui_density = self.ui_density;
        local.window_geometry = self.window_geometry;
        local.extra_user_sights_dirs = self.extra_user_sights_dirs.clone();
        local.auto_check_updates = self.auto_check_updates;
        local.skipped_update_version = self.skipped_update_version.clone();
        Ok(())
    }

    /// Returns `true` when in Vanilla (`纯净模式`).
    pub fn is_vanilla(&self) -> bool {
        self.active_playset_id.is_none()
    }
}

const fn default_schema_version() -> u32 {
    CONFIG_SCHEMA_VERSION
}

const fn default_theme_seed() -> u32 {
    DEFAULT_THEME_SEED
}

const fn default_true() -> bool {
    true
}
