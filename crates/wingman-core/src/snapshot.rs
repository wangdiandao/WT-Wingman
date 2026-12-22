use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use wingman_config::{
    AppSettings, HangarRecord, LocModRecord, MissionRecord, SightRecord, SkinRecord,
    SoundModRecord, StoreNotice, ThemeMode,
};
use wingman_game::{ConfigBlkStatus, DetectedInstallation, UserSightsLocation};
use wingman_loc::LocSourceSummary;
use wingman_mods::{BankConflict, BankPairMismatch, EffectiveBankEntry, SightConflict};

/// Summary of a user-defined playset for navigation / switcher UIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaysetSummary {
    pub id: String,
    pub name: String,
    pub is_active: bool,
    pub total_enabled_mods: usize,
    pub enabled_skins_count: usize,
    pub enabled_sounds_count: usize,
    pub enabled_sights_count: usize,
    pub enabled_locs_count: usize,
    pub enabled_hangars_count: usize,
    pub enabled_missions_count: usize,
}

/// Overview domain snapshot (`overview` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewSlice {
    pub game_dir: Option<PathBuf>,
    pub game_version: Option<String>,
    pub game_running: bool,
    pub running_processes: Vec<String>,
    pub config_blk: Option<ConfigBlkStatus>,
    /// Current `hangarBlk:t="..."` configured in `<WT_ROOT>/config.blk`, if any.
    pub hangar_blk: Option<String>,
    /// `None` represents the built-in virtual Vanilla (`纯净模式`) state.
    pub active_playset_id: Option<String>,
    pub active_playset_name: Option<String>,
    pub is_vanilla: bool,
    pub playsets: Vec<PlaysetSummary>,
    pub total_skins: usize,
    pub enabled_skins: usize,
    pub total_sounds: usize,
    pub enabled_sounds: usize,
    pub total_sights: usize,
    pub enabled_sights: usize,
    pub total_locs: usize,
    pub enabled_locs: usize,
    /// Total overridden localization cells in the active playset workspace.
    pub loc_modified_entries: usize,
    /// Number of distinct official CSV files overridden in the active playset workspace.
    pub loc_modified_files: usize,
    pub hangars_total: usize,
    pub hangars_enabled: usize,
    pub missions_total: usize,
    pub missions_enabled: usize,
    pub sound_conflict_count: usize,
    pub library_total_bytes: u64,
    pub deployed_entry_count: usize,
    pub discovered_user_sights: Vec<UserSightsLocation>,
    pub active_user_sights_dir: Option<PathBuf>,
    /// Localized vehicle display names (`lowercase_vehicle_id -> localized_name`) dynamically
    /// loaded read-only from `<WT_ROOT>/lang/units.csv` for the active UI language.
    #[serde(default)]
    pub vehicle_names: Arc<BTreeMap<String, String>>,
}

/// Read projection of a single managed skin for the `skins` slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinViewItem {
    pub record: SkinRecord,
    pub enabled: bool,
    pub has_missing_textures: bool,
    /// Real localized vehicle display names resolved from `<WT_ROOT>/lang/units.csv` when present.
    #[serde(default)]
    pub vehicle_display_names: Vec<String>,
    /// Absolute path to the main preview image on disk under `<data_root>/previews/`, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<PathBuf>,
    /// Absolute path to the lightweight `.thumb` preview on disk (falls back to `preview_path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_path: Option<PathBuf>,
    /// Persisted `[width, height]` pixel dimensions of the preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
    /// Concise primary DDS texture resolution & compression summary (e.g. `"8K · BC7"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dds_summary: Option<String>,
}

/// Skins domain snapshot (`skins` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinsSlice {
    pub items: Vec<SkinViewItem>,
    pub total_count: usize,
    pub enabled_count: usize,
}

/// Read projection of a single managed sound mod for the `sounds` slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundViewItem {
    pub record: SoundModRecord,
    pub enabled: bool,
    /// `Some(0)` = highest priority among enabled sound mods; `None` if disabled.
    pub priority_index: Option<usize>,
    pub disabled_banks: Vec<String>,
    pub conflicting_banks: Vec<String>,
    /// `true` when War Thunder has advanced to a newer major.minor release than
    /// `record.verified_game_version`.
    #[serde(default)]
    pub is_version_stale: bool,
    /// FMOD Studio bank format version parsed from the sound mod's `.bank` header, if detected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fmod_format_version: Option<u32>,
    /// `true` when `fmod_format_version` is incompatible with the game's `masterbank.bank`
    /// FMOD format version.
    #[serde(default)]
    pub fmod_incompatible: bool,
    /// Language/locale tags inferred from the sound mod's `.bank` filenames.
    #[serde(default)]
    pub locales: Vec<String>,
    /// `true` when the sound mod ships a `masterbank*.bank` file.
    #[serde(default)]
    pub has_masterbank: bool,
    /// Absolute path to the main preview image on disk under `<data_root>/previews/`, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<PathBuf>,
    /// Absolute path to the lightweight `.thumb` preview on disk (falls back to `preview_path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_path: Option<PathBuf>,
    /// Persisted `[width, height]` pixel dimensions of the preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
}

/// Sounds domain snapshot (`sounds` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundsSlice {
    pub items: Vec<SoundViewItem>,
    pub conflicts: Vec<BankConflict>,
    pub effective_banks: Vec<EffectiveBankEntry>,
    pub total_count: usize,
    pub enabled_count: usize,
    /// Number of enabled sound mods whose `verified_game_version` predates the current client
    /// major.minor version.
    #[serde(default)]
    pub stale_count: usize,
    /// FMOD Studio bank format version detected from `<WT_ROOT>/sound/masterbank.bank`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_fmod_version: Option<u32>,
    /// Detected `.bank` <-> `.assets.bank` pair mismatches across or within enabled sound mods.
    #[serde(default)]
    pub pair_mismatches: Vec<BankPairMismatch>,
}

/// Read projection of a single managed sight for the `sights` slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightViewItem {
    pub record: SightRecord,
    pub enabled: bool,
    /// Absolute path to the main preview image on disk under `<data_root>/previews/`, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<PathBuf>,
    /// Absolute path to the lightweight `.thumb` preview on disk (falls back to `preview_path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_path: Option<PathBuf>,
    /// Persisted `[width, height]` pixel dimensions of the preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
}

/// Sights domain snapshot (`sights` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightsSlice {
    pub items: Vec<SightViewItem>,
    pub total_count: usize,
    pub enabled_count: usize,
    /// Detected `(target_dir, blk_name)` overlaps across enabled sights in the viewed playset.
    #[serde(default)]
    pub sight_conflicts: Vec<SightConflict>,
}

/// Summary of an official War Thunder CSV file inside `<WT_ROOT>/lang/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocFileSummary {
    pub file_name: String,
    pub base_entry_count: usize,
    pub modified_count: usize,
}

/// Read projection of a single managed localization mod for the `localization` slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocViewItem {
    pub record: LocModRecord,
    pub enabled: bool,
    pub priority_index: Option<usize>,
}

/// Localization domain snapshot (`localization` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocSlice {
    pub items: Vec<LocViewItem>,
    pub has_lang_dir: bool,
    pub has_localization_blk: bool,
    pub mounted_blk_entries: Vec<String>,
    pub total_count: usize,
    pub enabled_count: usize,
    /// Official CSV files available in `<WT_ROOT>/lang/` (modified-first sorted).
    pub csv_files: Vec<LocFileSummary>,
    /// Available language column names across `<WT_ROOT>/lang/*.csv`.
    pub languages: Vec<String>,
    /// Active origin source batches in the viewed playset workspace (`Manual` + imported packs).
    pub sources: Vec<LocSourceSummary>,
    /// Total overridden cells in the viewed playset workspace.
    pub modified_entry_count: usize,
    /// Number of distinct CSV files with overrides in the viewed playset workspace.
    pub modified_file_count: usize,
    /// Total bookmarked favorite entries in the viewed playset workspace.
    pub favorite_entry_count: usize,
    /// Byte size of the viewed playset's workspace JSON on disk.
    pub workspace_byte_size: u64,
    /// `true` when `<WT_ROOT>/lang/` CSV base files or game version have changed since the base
    /// catalog was last loaded.
    #[serde(default)]
    pub base_stale: bool,
}

/// Read projection of a single managed custom hangar for the `hangars` slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HangarItem {
    pub record: HangarRecord,
    pub enabled: bool,
    /// Absolute path to the main preview image on disk under `<data_root>/previews/`, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<PathBuf>,
    /// Absolute path to the lightweight `.thumb` preview on disk (falls back to `preview_path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_path: Option<PathBuf>,
    /// Persisted `[width, height]` pixel dimensions of the preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
}

/// Alias matching `*ViewItem` naming across other slices.
pub type HangarViewItem = HangarItem;

/// Hangars domain snapshot (`hangars` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HangarsSlice {
    pub items: Vec<HangarItem>,
    /// ID of the currently enabled hangar in the active playset (at most one).
    pub active_hangar_id: Option<String>,
    /// Current `hangarBlk:t="..."` value configured in `<WT_ROOT>/config.blk`.
    pub active_hangar_blk: Option<String>,
    pub total_count: usize,
    pub enabled_count: usize,
}

/// Read projection of a single managed custom user mission / test drive for the `missions` slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionItem {
    pub record: MissionRecord,
    pub enabled: bool,
    /// Absolute path to the main preview image on disk under `<data_root>/previews/`, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<PathBuf>,
    /// Absolute path to the lightweight `.thumb` preview on disk (falls back to `preview_path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_path: Option<PathBuf>,
    /// Persisted `[width, height]` pixel dimensions of the preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
}

/// Alias matching `*ViewItem` naming across other slices.
pub type MissionViewItem = MissionItem;

/// Missions domain snapshot (`missions` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionsSlice {
    pub items: Vec<MissionItem>,
    pub total_count: usize,
    pub enabled_count: usize,
}

/// Settings & environment domain snapshot (`settings` page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsSlice {
    pub settings: AppSettings,
    pub data_root: PathBuf,
    pub library_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub discovered_installations: Vec<DetectedInstallation>,
    pub notices: Vec<StoreNotice>,
    /// Whether the managed library directory resides on the same filesystem volume as the active
    /// War Thunder installation (`Some(true)` = hardlink/junction eligible, `Some(false)` = cross-
    /// volume copy, `None` = game directory unset or check unavailable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_same_volume: Option<bool>,
}

impl SettingsSlice {
    /// Returns the configured color scheme / theme mode (`System` / `Light` / `Dark`).
    #[must_use]
    pub const fn theme_mode(&self) -> ThemeMode {
        self.settings.theme_mode
    }

    /// Returns the configured accent theme seed color (ARGB `0xAARRGGBB`).
    #[must_use]
    pub const fn theme_seed(&self) -> u32 {
        self.settings.theme_seed
    }
}

/// Immutable, domain-sliced application snapshot produced by [`crate::WingmanCore`].
///
/// Contains strictly real filesystem, configuration, game, and library state — zero mock data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSnapshot {
    pub revision: u64,
    pub overview: Arc<OverviewSlice>,
    pub skins: Arc<SkinsSlice>,
    pub sounds: Arc<SoundsSlice>,
    pub sights: Arc<SightsSlice>,
    pub localization: Arc<LocSlice>,
    pub hangars: Arc<HangarsSlice>,
    pub missions: Arc<MissionsSlice>,
    pub settings: Arc<SettingsSlice>,
}
