use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Current schema version for `library.json`.
pub const LIBRARY_SCHEMA_VERSION: u32 = 1;

/// Managed UserSkin record storing only real metadata extracted from skin files/archives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinRecord {
    pub id: String,
    pub display_name: String,
    pub stored_path: PathBuf,
    pub byte_size: u64,
    pub imported_at: u64,
    /// Vehicle IDs derived from `.blk` filenames (e.g. `j_35d`, `yak_3`).
    #[serde(default)]
    pub vehicle_ids: Vec<String>,
    /// Relative `.blk` manifest files inside the skin folder.
    #[serde(default)]
    pub blk_files: Vec<String>,
    /// Texture filenames referenced by `.blk` `replace_tex` entries that are missing on disk.
    #[serde(default)]
    pub missing_textures: Vec<String>,
}

/// Real audio domain category inferred from FMOD `.bank` filenames.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundDomainTag {
    Crew,
    Radio,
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
}

impl Default for ModLibrary {
    fn default() -> Self {
        Self {
            schema_version: LIBRARY_SCHEMA_VERSION,
            skins: Vec::new(),
            sounds: Vec::new(),
            sights: Vec::new(),
            locs: Vec::new(),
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

    /// Returns total managed byte size across all registered mods.
    pub fn total_byte_size(&self) -> u64 {
        let skins: u64 = self.skins.iter().map(|r| r.byte_size).sum();
        let sounds: u64 = self.sounds.iter().map(|r| r.byte_size).sum();
        let sights: u64 = self.sights.iter().map(|r| r.byte_size).sum();
        let locs: u64 = self.locs.iter().map(|r| r.byte_size).sum();
        skins + sounds + sights + locs
    }

    /// Returns sets of all valid IDs per mod category for pruning stale playset references.
    pub fn valid_id_sets(
        &self,
    ) -> (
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
        )
    }
}

const fn default_library_schema_version() -> u32 {
    LIBRARY_SCHEMA_VERSION
}
