use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ConfigError;

/// Current schema version for `ledger.json`.
pub const LEDGER_SCHEMA_VERSION: u32 = 1;

/// Official War Thunder user-content surface managed by WT-Wingman.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedSurface {
    UserSkins,
    SoundMod,
    UserSights,
    Lang,
    Hangar,
    UserMissions,
}

impl ManagedSurface {
    /// Returns the expected top-level relative directory prefix inside `<WT_ROOT>`.
    pub const fn root_prefix(self) -> &'static str {
        match self {
            Self::UserSkins => "UserSkins",
            Self::SoundMod => "sound/mod",
            Self::UserSights => "UserSights",
            Self::Lang => "lang",
            Self::Hangar => "",
            Self::UserMissions => "UserMissions",
        }
    }
}

/// Physical mechanism used to deploy a file or directory into `<WT_ROOT>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployMethod {
    Hardlink,
    Symlink,
    Junction,
    Copy,
    Compiled,
    BlkPatch,
}

/// Single path deployed by WT-Wingman inside `<WT_ROOT>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployedEntry {
    /// Path relative to `<WT_ROOT>` using forward-slash normalized components (e.g. `sound/mod/crew.bank`).
    pub relative_path: PathBuf,
    /// Official War Thunder custom surface this path belongs to.
    pub surface: ManagedSurface,
    /// Owning mod ID in [`crate::ModLibrary`].
    pub mod_id: String,
    /// Deployment method used.
    pub method: DeployMethod,
    /// Size in bytes at deployment time.
    pub byte_size: u64,
    /// Unix timestamp (seconds) when deployed.
    pub deployed_at: u64,
    /// Whether `relative_path` represents a directory (e.g. a directory junction).
    #[serde(default)]
    pub is_dir: bool,
    /// Managed library source path (file or directory) that produced this deployed entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<PathBuf>,
    /// Modification timestamp (Unix seconds) of `source_path` at deployment time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_mtime_secs: Option<u64>,
}

/// Tracks every path deployed by WT-Wingman into `<WT_ROOT>` so playset switches and
/// Vanilla (`纯净模式`) transitions remove ONLY WT-Wingman-managed paths safely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentLedger {
    #[serde(default = "default_ledger_schema_version")]
    pub schema_version: u32,
    /// The `<WT_ROOT>` directory these entries were deployed into.
    #[serde(default)]
    pub game_dir: Option<PathBuf>,
    /// The effective `UserSights` root directory used for `ManagedSurface::UserSights` entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_sights_dir: Option<PathBuf>,
    /// The playset ID that produced the current deployed state (`None` = Vanilla).
    #[serde(default)]
    pub active_playset_id: Option<String>,
    /// Every file or directory placed into `<WT_ROOT>` by WT-Wingman.
    #[serde(default)]
    pub entries: Vec<DeployedEntry>,
    /// `file:t="%lang/..."` relative values appended to `<WT_ROOT>/lang/localization.blk`
    /// by WT-Wingman (e.g. `%lang/wt_wingman/NewZh_units.csv`).
    #[serde(default)]
    pub managed_blk_entries: Vec<String>,
    /// Ordered list of localization mod IDs currently mounted in `lang/wt_wingman/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managed_loc_mod_ids: Vec<String>,
    /// Per-mod source fingerprints (`"<id>:<len>:<mtime>"`) corresponding to `managed_loc_mod_ids`,
    /// enabling diff-based reconciliation to skip `localization.blk` / CSV rebuilds when unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managed_loc_fingerprints: Vec<String>,
    /// Fingerprint of active custom localization overrides so localization deployment skips
    /// rebuilds when unrelated state (such as favorites) changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_overrides_fingerprint: Option<String>,
    /// Whether WT-Wingman currently owns the `hangarBlk` entry in `<WT_ROOT>/config.blk`.
    ///
    /// When `false`, WT-Wingman never strips a pre-existing player-configured `hangarBlk`
    /// when reconciling with no active custom hangar or after an aborted hangar deploy.
    #[serde(default)]
    pub hangar_blk_managed: bool,
}

impl Default for DeploymentLedger {
    fn default() -> Self {
        Self {
            schema_version: LEDGER_SCHEMA_VERSION,
            game_dir: None,
            user_sights_dir: None,
            active_playset_id: None,
            entries: Vec::new(),
            managed_blk_entries: Vec::new(),
            managed_loc_mod_ids: Vec::new(),
            managed_loc_fingerprints: Vec::new(),
            loc_overrides_fingerprint: None,
            hangar_blk_managed: false,
        }
    }
}

impl DeploymentLedger {
    /// Records (or updates) a deployed path after validating that `relative_path` is strictly
    /// relative with no parent-traversal (`..`), root, or drive prefix components.
    pub fn record_entry(&mut self, mut entry: DeployedEntry) -> Result<(), ConfigError> {
        entry.relative_path = validate_relative_path(&entry.relative_path)?;
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.relative_path == entry.relative_path)
        {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
        Ok(())
    }

    /// Removes a tracked entry by its relative path.
    pub fn remove_entry(&mut self, relative_path: &Path) -> Option<DeployedEntry> {
        let normalized = normalize_ledger_key(relative_path);
        let pos = self
            .entries
            .iter()
            .position(|e| normalize_ledger_key(&e.relative_path) == normalized)?;
        Some(self.entries.remove(pos))
    }

    /// Returns `true` if `relative_path` is tracked in this deployment ledger.
    pub fn is_managed_path(&self, relative_path: &Path) -> bool {
        let normalized = normalize_ledger_key(relative_path);
        self.entries
            .iter()
            .any(|e| normalize_ledger_key(&e.relative_path) == normalized)
    }

    /// Returns a set of normalized lowercase forward-slash relative paths for O(1) membership
    /// checks across all tracked ledger entries.
    #[must_use]
    pub fn managed_path_set(&self) -> HashSet<String> {
        self.entries
            .iter()
            .map(|e| normalize_ledger_key(&e.relative_path))
            .collect()
    }

    /// Iterates over all entries belonging to a specific [`ManagedSurface`].
    pub fn entries_for_surface(
        &self,
        surface: ManagedSurface,
    ) -> impl Iterator<Item = &DeployedEntry> {
        self.entries.iter().filter(move |e| e.surface == surface)
    }

    /// Iterates over all entries owned by `mod_id`.
    pub fn entries_for_mod<'a>(
        &'a self,
        mod_id: &'a str,
    ) -> impl Iterator<Item = &'a DeployedEntry> {
        self.entries.iter().filter(move |e| e.mod_id == mod_id)
    }

    /// Computes which currently managed entries should be removed when transitioning
    /// to a new set of `desired_paths` (passing an empty set produces all entries for Vanilla).
    pub fn stale_entries(&self, desired_paths: &BTreeSet<PathBuf>) -> Vec<&DeployedEntry> {
        let normalized_desired: HashSet<String> = desired_paths
            .iter()
            .map(|p| normalize_ledger_key(p))
            .collect();
        self.entries
            .iter()
            .filter(|e| !normalized_desired.contains(&normalize_ledger_key(&e.relative_path)))
            .collect()
    }

    /// Replaces all tracked entries in O(N) average time after validating every relative path
    /// (avoiding O(N²) duplicate scans when deploying multi-thousand-file packs).
    pub fn replace_entries(&mut self, entries: Vec<DeployedEntry>) -> Result<(), ConfigError> {
        let mut seen = HashSet::with_capacity(entries.len());
        let mut validated = Vec::with_capacity(entries.len());
        for mut entry in entries {
            entry.relative_path = validate_relative_path(&entry.relative_path)?;
            let key = normalize_ledger_key(&entry.relative_path);
            if seen.insert(key) {
                validated.push(entry);
            }
        }
        self.entries = validated;
        Ok(())
    }

    /// Replaces the list of WT-Wingman-managed `localization.blk` `locTable` entries.
    pub fn set_managed_blk_entries(&mut self, entries: Vec<String>) {
        self.managed_blk_entries = entries;
    }

    /// Clears all tracked entries (e.g. after completing a Vanilla rollback).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.managed_blk_entries.clear();
        self.managed_loc_mod_ids.clear();
        self.managed_loc_fingerprints.clear();
        self.loc_overrides_fingerprint = None;
        self.hangar_blk_managed = false;
        self.active_playset_id = None;
    }
}

/// Validates that `path` is a non-empty relative path with no `..`, root dir, or OS prefix.
pub fn validate_relative_path(path: &Path) -> Result<PathBuf, ConfigError> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(ConfigError::UnsafeRelativePath(path.to_path_buf()));
    }
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ConfigError::UnsafeRelativePath(path.to_path_buf()));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(ConfigError::UnsafeRelativePath(path.to_path_buf()));
    }
    Ok(clean)
}

/// Normalizes a path into a lowercase forward-slash ledger lookup key
/// (e.g. `UserSkins\MySkin` -> `userskins/myskin`).
#[must_use]
pub fn normalize_ledger_key(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

const fn default_ledger_schema_version() -> u32 {
    LEDGER_SCHEMA_VERSION
}
