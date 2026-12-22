use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ConfigError;

/// Current schema version for `library.json`.
pub const LIBRARY_SCHEMA_VERSION: u32 = 1;

const fn is_false(value: &bool) -> bool {
    !*value
}

/// Normalizes user-defined mod tags by trimming whitespace, dropping empty entries, and
/// deduplicating case-insensitively while preserving first-seen casing and order.
#[must_use]
pub fn normalize_mod_tags(raw_tags: Vec<String>) -> Vec<String> {
    let mut seen_lower = BTreeSet::new();
    let mut normalized = Vec::with_capacity(raw_tags.len());
    for raw in raw_tags {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if seen_lower.insert(lower) {
            normalized.push(trimmed.to_owned());
        }
    }
    normalized
}

/// Validates and trims an optional mod source URL.
///
/// `None` or whitespace-only strings normalize to `Ok(None)`. Non-empty strings must start with
/// `http://` or `https://` (case-insensitive) and contain a non-empty host after the scheme.
pub fn normalize_source_url(raw_url: Option<String>) -> Result<Option<String>, ConfigError> {
    let Some(raw) = raw_url else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    let Some(after_scheme) = rest else {
        return Err(ConfigError::InvalidSourceUrl(trimmed.to_owned()));
    };
    let host = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(ConfigError::InvalidSourceUrl(trimmed.to_owned()));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Supported War Thunder managed mod category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModKind {
    Skin,
    Sound,
    Sight,
    Localization,
    Hangar,
    Mission,
}

/// Managed UserSkin record storing only real metadata extracted from skin files/archives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinRecord {
    pub id: String,
    pub display_name: String,
    pub stored_path: PathBuf,
    pub byte_size: u64,
    pub imported_at: u64,
    /// Human-readable folder name deployed inside `<WT_ROOT>/UserSkins/` (shown in War Thunder's
    /// in-game camouflage dropdown). Falls back to `id` for legacy records when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deploy_folder_name: Option<String>,
    /// Vehicle IDs derived from `.blk` filenames (e.g. `j_35d`, `yak_3`).
    #[serde(default)]
    pub vehicle_ids: Vec<String>,
    /// Relative `.blk` manifest files inside the skin folder.
    #[serde(default)]
    pub blk_files: Vec<String>,
    /// Texture filenames referenced by `.blk` `replace_tex` entries that are missing on disk.
    #[serde(default)]
    pub missing_textures: Vec<String>,
    /// Relative preview image path under `<data_root>/previews/` (e.g. `skins/<id>.webp`).
    /// Never stored inside `<WT_ROOT>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    /// Persisted `[width, height]` pixel dimensions of the saved preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
    /// Whether the user favorited this skin.
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    /// Deduplicated, trimmed user-defined tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional user-provided `http://` or `https://` source URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    /// Persisted DDS texture summary (e.g. `"4K BC7"`) for zero-I/O startup snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dds_summary: Option<String>,
}

impl SkinRecord {
    /// Returns the folder name used when deploying this skin into `<WT_ROOT>/UserSkins/`.
    #[must_use]
    pub fn effective_deploy_folder(&self) -> &str {
        self.deploy_folder_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }
}

/// Real audio domain category inferred from FMOD `.bank` filenames.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundDomainTag {
    Crew,
    Radio,
    Vws,
    Weapons,
    Engines,
    Effects,
    Ui,
    Music,
    Ambient,
    Other(String),
}

/// Managed sound mod record storing only real metadata extracted from `.bank` files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundModRecord {
    pub id: String,
    pub display_name: String,
    pub stored_path: PathBuf,
    pub byte_size: u64,
    pub imported_at: u64,
    /// `.bank` filenames contained in this sound mod (e.g. `_crew_dialogs_ground_zh.bank`).
    #[serde(default)]
    pub bank_files: Vec<String>,
    /// Audio domain tags inferred from `bank_files`.
    #[serde(default)]
    pub domain_tags: Vec<SoundDomainTag>,
    /// War Thunder version recorded when this sound pack was imported or last verified compatible
    /// (e.g. `"2.63.0.21"`). Used to surface calm FMOD compatibility reminders after major updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_game_version: Option<String>,
    /// Relative preview image path under `<data_root>/previews/` (e.g. `sounds/<id>.webp`).
    /// Never stored inside `<WT_ROOT>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    /// Persisted `[width, height]` pixel dimensions of the saved preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
    /// Whether the user favorited this sound mod.
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    /// Deduplicated, trimmed user-defined tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional user-provided `http://` or `https://` source URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    /// FMOD Studio binary format version parsed from `.bank` `FMT ` chunk headers, if detected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fmod_format_version: Option<u32>,
    /// Deduplicated locale/nation tags extracted from `bank_files` (e.g. `["en", "zh"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locales: Vec<String>,
    /// Whether this sound mod bundles `masterbank.bank` or `masterbank.strings.bank` (high-risk).
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_masterbank: bool,
}

/// Deployment scope for a custom tank sight (`UserSights/`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "vehicles", rename_all = "snake_case")]
pub enum SightScope {
    /// Applies to all tanks (`UserSights/all_tanks/`).
    AllTanks,
    /// Bound to specific vehicle IDs (`UserSights/<vehicle_id>/`).
    Vehicles(Vec<String>),
}

/// Managed custom sight record storing only real metadata extracted from sight `.blk` files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightRecord {
    pub id: String,
    pub display_name: String,
    pub stored_path: PathBuf,
    pub byte_size: u64,
    pub imported_at: u64,
    /// `.blk` sight definition files inside the sight package.
    #[serde(default)]
    pub blk_files: Vec<String>,
    /// Target scope (`all_tanks` or specific vehicle IDs).
    pub scope: SightScope,
    /// `true` when imported with original `UserSights/<target>/` subdirectories preserved verbatim.
    #[serde(default)]
    pub has_usersights_structure: bool,
    /// Optional explicit subset of target subdirectories enabled for a structured `UserSights/`
    /// pack (`None` = deploy all supported subdirectories in the pack; `Some(vec)` = deploy only
    /// matching subdirectories, which may be empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_targets: Option<Vec<String>>,
    /// Relative preview image path under `<data_root>/previews/` (e.g. `sights/<id>.webp`).
    /// Never stored inside `<WT_ROOT>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    /// Persisted `[width, height]` pixel dimensions of the saved preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
    /// Whether the user favorited this sight.
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    /// Deduplicated, trimmed user-defined tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional user-provided `http://` or `https://` source URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

/// Community localization packaging paradigm detected on import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocParadigm {
    /// Paradigm A: Modular `localization.blk` overlay referencing custom subdir CSVs (e.g. `NewZh/`, `cnmod/`).
    ModularBlkOverlay,
    /// Paradigm B: Full official `lang/*.csv` replacement (e.g. `menu.csv`).
    FullCsvReplacement,
    /// Paradigm C: Multi-variant non-standard CSV files (e.g. `units战局无绰号.csv` / `units战局有绰号.csv`).
    MultiVariantCsv,
    /// Paradigm D: NaoFu WT Hub `pack.json` + CSV bundle.
    PackJsonBundle,
    /// User-authored declarative overlay created inside WT-Wingman (e.g. kill message presets).
    CustomOverlay,
}

/// Managed localization mod record storing only real metadata extracted from localization files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocModRecord {
    pub id: String,
    pub display_name: String,
    pub stored_path: PathBuf,
    pub byte_size: u64,
    pub imported_at: u64,
    /// Detected localization paradigm.
    pub paradigm: LocParadigm,
    /// Target official CSV filenames affected (e.g. `units.csv`, `menu.csv`).
    #[serde(default)]
    pub target_csv_files: Vec<String>,
    /// Total number of localization key-value entries in this mod.
    pub entry_count: usize,
    /// Relative CSV paths mounted in `localization.blk` (for Paradigm A modular packs, e.g. `NewZh/NewZh_units.csv`).
    #[serde(default)]
    pub modular_blk_files: Vec<String>,
    /// Real `name` field from `pack.json` if present (Paradigm D). Never fabricated when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_json_name: Option<String>,
    /// Real `kind` field from `pack.json` if present (Paradigm D). Never fabricated when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_json_kind: Option<String>,
}

/// Managed custom hangar record storing only real metadata extracted from hangar files/archives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HangarRecord {
    pub id: String,
    pub display_name: String,
    pub stored_path: PathBuf,
    #[serde(alias = "size_bytes")]
    pub byte_size: u64,
    pub imported_at: u64,
    /// Root hangar entry `.blk` filename (e.g. `island_block_v2.blk` or `testsite_hangar.blk`).
    pub entry_blk: String,
    /// Optional sibling hangar mission `.blk` filename (e.g. `testsite_hangar_mission.blk`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_blk: Option<String>,
    /// Whether this hangar bundles custom `content/` assets (e.g. `content/pkg_local/`).
    #[serde(default)]
    pub has_custom_content: bool,
    /// Total number of managed files in this hangar package.
    #[serde(default)]
    pub file_count: usize,
    /// Relative preview image path under `<data_root>/previews/` (e.g. `hangars/<id>.webp`).
    /// Never stored inside `<WT_ROOT>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    /// Persisted `[width, height]` pixel dimensions of the saved preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
    /// Whether the user favorited this hangar.
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    /// Deduplicated, trimmed user-defined tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional user-provided `http://` or `https://` source URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

/// Managed custom user mission / test-drive record storing only real metadata extracted from
/// mission files/archives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionRecord {
    pub id: String,
    pub display_name: String,
    pub stored_path: PathBuf,
    #[serde(alias = "size_bytes")]
    pub byte_size: u64,
    pub imported_at: u64,
    /// Relative `.blk` mission filenames inside this mission package.
    #[serde(default)]
    pub mission_blks: Vec<String>,
    /// Whether this mission bundles custom localization CSV file(s) (`usr_*.csv`).
    #[serde(default)]
    pub has_loc_csv: bool,
    /// Whether this mission bundles custom `content/` assets.
    #[serde(default)]
    pub has_custom_content: bool,
    /// Total number of managed files in this mission package.
    #[serde(default)]
    pub file_count: usize,
    /// Relative preview image path under `<data_root>/previews/` (e.g. `missions/<id>.webp`).
    /// Never stored inside `<WT_ROOT>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    /// Persisted `[width, height]` pixel dimensions of the saved preview image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_dimensions: Option<[u32; 2]>,
    /// Whether the user favorited this mission.
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    /// Deduplicated, trimmed user-defined tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional user-provided `http://` or `https://` source URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

/// Persistent registry of all managed mods in the WT-Wingman library (`library.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModLibrary {
    #[serde(default = "default_library_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub skins: Vec<SkinRecord>,
    #[serde(default)]
    pub sounds: Vec<SoundModRecord>,
    #[serde(default)]
    pub sights: Vec<SightRecord>,
    #[serde(default)]
    pub locs: Vec<LocModRecord>,
    #[serde(default)]
    pub hangars: Vec<HangarRecord>,
    #[serde(default)]
    pub missions: Vec<MissionRecord>,
}

impl Default for ModLibrary {
    fn default() -> Self {
        Self {
            schema_version: LIBRARY_SCHEMA_VERSION,
            skins: Vec::new(),
            sounds: Vec::new(),
            sights: Vec::new(),
            locs: Vec::new(),
            hangars: Vec::new(),
            missions: Vec::new(),
        }
    }
}

impl ModLibrary {
    /// Inserts or updates a skin record by `id`.
    pub fn upsert_skin(&mut self, record: SkinRecord) {
        if let Some(slot) = self.skins.iter_mut().find(|r| r.id == record.id) {
            *slot = record;
        } else {
            self.skins.push(record);
        }
    }

    /// Removes a skin record by `id`, returning it if found.
    pub fn remove_skin(&mut self, id: &str) -> Option<SkinRecord> {
        let pos = self.skins.iter().position(|r| r.id == id)?;
        Some(self.skins.remove(pos))
    }

    /// Gets a skin record by `id`.
    pub fn get_skin(&self, id: &str) -> Option<&SkinRecord> {
        self.skins.iter().find(|r| r.id == id)
    }

    /// Gets a mutable skin record by `id`.
    pub fn get_skin_mut(&mut self, id: &str) -> Option<&mut SkinRecord> {
        self.skins.iter_mut().find(|r| r.id == id)
    }

    /// Inserts or updates a sound mod record by `id`.
    pub fn upsert_sound(&mut self, record: SoundModRecord) {
        if let Some(slot) = self.sounds.iter_mut().find(|r| r.id == record.id) {
            *slot = record;
        } else {
            self.sounds.push(record);
        }
    }

    /// Removes a sound mod record by `id`, returning it if found.
    pub fn remove_sound(&mut self, id: &str) -> Option<SoundModRecord> {
        let pos = self.sounds.iter().position(|r| r.id == id)?;
        Some(self.sounds.remove(pos))
    }

    /// Gets a sound mod record by `id`.
    pub fn get_sound(&self, id: &str) -> Option<&SoundModRecord> {
        self.sounds.iter().find(|r| r.id == id)
    }

    /// Gets a mutable sound mod record by `id`.
    pub fn get_sound_mut(&mut self, id: &str) -> Option<&mut SoundModRecord> {
        self.sounds.iter_mut().find(|r| r.id == id)
    }

    /// Inserts or updates a sight record by `id`.
    pub fn upsert_sight(&mut self, record: SightRecord) {
        if let Some(slot) = self.sights.iter_mut().find(|r| r.id == record.id) {
            *slot = record;
        } else {
            self.sights.push(record);
        }
    }

    /// Removes a sight record by `id`, returning it if found.
    pub fn remove_sight(&mut self, id: &str) -> Option<SightRecord> {
        let pos = self.sights.iter().position(|r| r.id == id)?;
        Some(self.sights.remove(pos))
    }

    /// Gets a sight record by `id`.
    pub fn get_sight(&self, id: &str) -> Option<&SightRecord> {
        self.sights.iter().find(|r| r.id == id)
    }

    /// Gets a mutable sight record by `id`.
    pub fn get_sight_mut(&mut self, id: &str) -> Option<&mut SightRecord> {
        self.sights.iter_mut().find(|r| r.id == id)
    }

    /// Inserts or updates a localization mod record by `id`.
    pub fn upsert_loc(&mut self, record: LocModRecord) {
        if let Some(slot) = self.locs.iter_mut().find(|r| r.id == record.id) {
            *slot = record;
        } else {
            self.locs.push(record);
        }
    }

    /// Removes a localization mod record by `id`, returning it if found.
    pub fn remove_loc(&mut self, id: &str) -> Option<LocModRecord> {
        let pos = self.locs.iter().position(|r| r.id == id)?;
        Some(self.locs.remove(pos))
    }

    /// Gets a localization mod record by `id`.
    pub fn get_loc(&self, id: &str) -> Option<&LocModRecord> {
        self.locs.iter().find(|r| r.id == id)
    }

    /// Gets a mutable localization mod record by `id`.
    pub fn get_loc_mut(&mut self, id: &str) -> Option<&mut LocModRecord> {
        self.locs.iter_mut().find(|r| r.id == id)
    }

    /// Inserts or updates a hangar record by `id`.
    pub fn upsert_hangar(&mut self, record: HangarRecord) {
        if let Some(slot) = self.hangars.iter_mut().find(|r| r.id == record.id) {
            *slot = record;
        } else {
            self.hangars.push(record);
        }
    }

    /// Removes a hangar record by `id`, returning it if found.
    pub fn remove_hangar(&mut self, id: &str) -> Option<HangarRecord> {
        let pos = self.hangars.iter().position(|r| r.id == id)?;
        Some(self.hangars.remove(pos))
    }

    /// Gets a hangar record by `id`.
    pub fn get_hangar(&self, id: &str) -> Option<&HangarRecord> {
        self.hangars.iter().find(|r| r.id == id)
    }

    /// Gets a mutable hangar record by `id`.
    pub fn get_hangar_mut(&mut self, id: &str) -> Option<&mut HangarRecord> {
        self.hangars.iter_mut().find(|r| r.id == id)
    }

    /// Inserts or updates a mission record by `id`.
    pub fn upsert_mission(&mut self, record: MissionRecord) {
        if let Some(slot) = self.missions.iter_mut().find(|r| r.id == record.id) {
            *slot = record;
        } else {
            self.missions.push(record);
        }
    }

    /// Removes a mission record by `id`, returning it if found.
    pub fn remove_mission(&mut self, id: &str) -> Option<MissionRecord> {
        let pos = self.missions.iter().position(|r| r.id == id)?;
        Some(self.missions.remove(pos))
    }

    /// Gets a mission record by `id`.
    pub fn get_mission(&self, id: &str) -> Option<&MissionRecord> {
        self.missions.iter().find(|r| r.id == id)
    }

    /// Gets a mutable mission record by `id`.
    pub fn get_mission_mut(&mut self, id: &str) -> Option<&mut MissionRecord> {
        self.missions.iter_mut().find(|r| r.id == id)
    }

    /// Returns total managed byte size across all registered mods.
    pub fn total_byte_size(&self) -> u64 {
        let skins: u64 = self.skins.iter().map(|r| r.byte_size).sum();
        let sounds: u64 = self.sounds.iter().map(|r| r.byte_size).sum();
        let sights: u64 = self.sights.iter().map(|r| r.byte_size).sum();
        let locs: u64 = self.locs.iter().map(|r| r.byte_size).sum();
        let hangars: u64 = self.hangars.iter().map(|r| r.byte_size).sum();
        let missions: u64 = self.missions.iter().map(|r| r.byte_size).sum();
        skins + sounds + sights + locs + hangars + missions
    }

    /// Builds a transient O(1) lookup index across all mod categories in this library.
    #[must_use]
    pub fn lookup(&self) -> LibraryLookup<'_> {
        LibraryLookup::new(self)
    }

    /// Returns sets of all valid IDs per mod category for pruning stale playset references.
    #[allow(clippy::type_complexity)]
    pub fn valid_id_sets(
        &self,
    ) -> (
        BTreeSet<String>,
        BTreeSet<String>,
        BTreeSet<String>,
        BTreeSet<String>,
        BTreeSet<String>,
        BTreeSet<String>,
    ) {
        (
            self.skins.iter().map(|r| r.id.clone()).collect(),
            self.sounds.iter().map(|r| r.id.clone()).collect(),
            self.sights.iter().map(|r| r.id.clone()).collect(),
            self.locs.iter().map(|r| r.id.clone()).collect(),
            self.hangars.iter().map(|r| r.id.clone()).collect(),
            self.missions.iter().map(|r| r.id.clone()).collect(),
        )
    }
}

/// Transient O(1) ID lookup index over a [`ModLibrary`].
///
/// Built in O(N) via [`ModLibrary::lookup`] so deployment and resolution paths avoid repeated O(N)
/// linear scans while [`ModLibrary`]'s public `Vec` fields remain freely mutable without stale
/// cache risks.
#[derive(Debug, Clone)]
pub struct LibraryLookup<'a> {
    skins: HashMap<&'a str, &'a SkinRecord>,
    sounds: HashMap<&'a str, &'a SoundModRecord>,
    sights: HashMap<&'a str, &'a SightRecord>,
    locs: HashMap<&'a str, &'a LocModRecord>,
    hangars: HashMap<&'a str, &'a HangarRecord>,
    missions: HashMap<&'a str, &'a MissionRecord>,
}

impl<'a> LibraryLookup<'a> {
    /// Builds O(1) lookup maps from `library` in a single O(N) pass per category.
    #[must_use]
    pub fn new(library: &'a ModLibrary) -> Self {
        let mut skins = HashMap::with_capacity(library.skins.len());
        for record in &library.skins {
            skins.entry(record.id.as_str()).or_insert(record);
        }

        let mut sounds = HashMap::with_capacity(library.sounds.len());
        for record in &library.sounds {
            sounds.entry(record.id.as_str()).or_insert(record);
        }

        let mut sights = HashMap::with_capacity(library.sights.len());
        for record in &library.sights {
            sights.entry(record.id.as_str()).or_insert(record);
        }

        let mut locs = HashMap::with_capacity(library.locs.len());
        for record in &library.locs {
            locs.entry(record.id.as_str()).or_insert(record);
        }

        let mut hangars = HashMap::with_capacity(library.hangars.len());
        for record in &library.hangars {
            hangars.entry(record.id.as_str()).or_insert(record);
        }

        let mut missions = HashMap::with_capacity(library.missions.len());
        for record in &library.missions {
            missions.entry(record.id.as_str()).or_insert(record);
        }

        Self {
            skins,
            sounds,
            sights,
            locs,
            hangars,
            missions,
        }
    }

    /// Gets a skin record by `id` in O(1) average time.
    #[must_use]
    pub fn get_skin(&self, id: &str) -> Option<&'a SkinRecord> {
        self.skins.get(id).copied()
    }

    /// Gets a sound mod record by `id` in O(1) average time.
    #[must_use]
    pub fn get_sound(&self, id: &str) -> Option<&'a SoundModRecord> {
        self.sounds.get(id).copied()
    }

    /// Gets a sight record by `id` in O(1) average time.
    #[must_use]
    pub fn get_sight(&self, id: &str) -> Option<&'a SightRecord> {
        self.sights.get(id).copied()
    }

    /// Gets a localization mod record by `id` in O(1) average time.
    #[must_use]
    pub fn get_loc(&self, id: &str) -> Option<&'a LocModRecord> {
        self.locs.get(id).copied()
    }

    /// Gets a hangar record by `id` in O(1) average time.
    #[must_use]
    pub fn get_hangar(&self, id: &str) -> Option<&'a HangarRecord> {
        self.hangars.get(id).copied()
    }

    /// Gets a mission record by `id` in O(1) average time.
    #[must_use]
    pub fn get_mission(&self, id: &str) -> Option<&'a MissionRecord> {
        self.missions.get(id).copied()
    }

    /// Returns `true` if a record of `kind` with `id` exists in this lookup index.
    #[must_use]
    pub fn contains(&self, kind: ModKind, id: &str) -> bool {
        match kind {
            ModKind::Skin => self.skins.contains_key(id),
            ModKind::Sound => self.sounds.contains_key(id),
            ModKind::Sight => self.sights.contains_key(id),
            ModKind::Localization => self.locs.contains_key(id),
            ModKind::Hangar => self.hangars.contains_key(id),
            ModKind::Mission => self.missions.contains_key(id),
        }
    }
}

const fn default_library_schema_version() -> u32 {
    LIBRARY_SCHEMA_VERSION
}
