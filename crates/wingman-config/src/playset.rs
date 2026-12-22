use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::ConfigError;
use crate::atomic::unix_timestamp_secs;
use crate::library::ModKind;

/// Display constant for the built-in virtual Vanilla (纯净模式) state.
///
/// Vanilla is represented by `active_playset_id == None` rather than a stored [`Playset`] record:
/// when active, WT-Wingman deploys zero mods and restores a clean game state.
pub const VANILLA_DISPLAY_NAME_ZH: &str = "纯净模式";
pub const VANILLA_DISPLAY_NAME_EN: &str = "Vanilla";

/// Named mod configuration preset ("Playset" / 播放集).
///
/// The virtual **Vanilla (`纯净模式`)** state is represented by `active_playset_id: None`
/// on [`crate::SyncableConfig`] / [`crate::AppSettings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playset {
    /// Stable unique identifier for this playset.
    pub id: String,
    /// Human-readable unique display name.
    pub name: String,
    /// Unix timestamp (seconds) when this playset was created.
    pub created_at: u64,
    /// Enabled skin mod IDs.
    #[serde(default)]
    pub enabled_skins: Vec<String>,
    /// Enabled sound mod IDs, ordered by priority (index `0` = highest priority).
    #[serde(default)]
    pub enabled_sounds: Vec<String>,
    /// Fine-grained disabled `.bank` filenames per sound mod ID (`sound_mod_id -> Vec<bank_name>`).
    #[serde(default)]
    pub disabled_sound_banks: BTreeMap<String, Vec<String>>,
    /// Enabled sight mod IDs.
    #[serde(default)]
    pub enabled_sights: Vec<String>,
    /// Enabled localization mod IDs, ordered by overlay priority.
    #[serde(default)]
    pub enabled_locs: Vec<String>,
    /// Enabled custom hangar mod ID (mutually exclusive — War Thunder supports only one `hangarBlk` at a time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_hangar: Option<String>,
    /// Enabled custom user mission / test-drive mod IDs (multi-select).
    #[serde(default)]
    pub enabled_missions: Vec<String>,
}

impl Playset {
    /// Creates a new empty playset with the given ID and name.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            created_at: unix_timestamp_secs(),
            enabled_skins: Vec::new(),
            enabled_sounds: Vec::new(),
            disabled_sound_banks: BTreeMap::new(),
            enabled_sights: Vec::new(),
            enabled_locs: Vec::new(),
            enabled_hangar: None,
            enabled_missions: Vec::new(),
        }
    }

    /// Enables or disables a skin mod inside this playset.
    pub fn set_skin_enabled(&mut self, mod_id: &str, enabled: bool) {
        toggle_vec_id(&mut self.enabled_skins, mod_id, enabled);
    }

    /// Enables or disables a sound mod inside this playset.
    ///
    /// Newly enabled sound mods are appended at the lowest priority (end of `enabled_sounds`).
    /// Per-bank customizations in `disabled_sound_banks` are preserved across disable/re-enable
    /// toggles and are only pruned when the sound mod is removed from the library.
    pub fn set_sound_enabled(&mut self, mod_id: &str, enabled: bool) {
        toggle_vec_id(&mut self.enabled_sounds, mod_id, enabled);
    }

    /// Reorders enabled sound mods according to `ordered_ids`.
    ///
    /// Any existing enabled sound mod not listed in `ordered_ids` is preserved at the end
    /// in its relative order; unknown IDs not currently enabled are ignored.
    pub fn reorder_sounds(&mut self, ordered_ids: &[String]) {
        reorder_vec_ids(&mut self.enabled_sounds, ordered_ids);
    }

    /// Moves an enabled sound mod to `target_index` (clamped to valid bounds).
    /// Returns `true` if the mod was present and moved.
    pub fn move_sound_priority(&mut self, mod_id: &str, target_index: usize) -> bool {
        move_vec_id(&mut self.enabled_sounds, mod_id, target_index)
    }

    /// Disables or re-enables a specific `.bank` file belonging to `sound_mod_id`.
    pub fn set_sound_bank_disabled(&mut self, sound_mod_id: &str, bank_name: &str, disabled: bool) {
        if disabled {
            let list = self
                .disabled_sound_banks
                .entry(sound_mod_id.to_string())
                .or_default();
            if !list.iter().any(|b| b.eq_ignore_ascii_case(bank_name)) {
                list.push(bank_name.to_string());
                list.sort();
            }
        } else if let Some(list) = self.disabled_sound_banks.get_mut(sound_mod_id) {
            list.retain(|b| !b.eq_ignore_ascii_case(bank_name));
            if list.is_empty() {
                self.disabled_sound_banks.remove(sound_mod_id);
            }
        }
    }

    /// Returns `true` if `bank_name` is disabled for `sound_mod_id`.
    pub fn is_sound_bank_disabled(&self, sound_mod_id: &str, bank_name: &str) -> bool {
        self.disabled_sound_banks
            .get(sound_mod_id)
            .is_some_and(|list| list.iter().any(|b| b.eq_ignore_ascii_case(bank_name)))
    }

    /// Enables or disables a sight mod inside this playset.
    pub fn set_sight_enabled(&mut self, mod_id: &str, enabled: bool) {
        toggle_vec_id(&mut self.enabled_sights, mod_id, enabled);
    }

    /// Enables or disables a localization mod inside this playset.
    pub fn set_loc_enabled(&mut self, mod_id: &str, enabled: bool) {
        toggle_vec_id(&mut self.enabled_locs, mod_id, enabled);
    }

    /// Reorders enabled localization mods according to `ordered_ids`.
    pub fn reorder_locs(&mut self, ordered_ids: &[String]) {
        reorder_vec_ids(&mut self.enabled_locs, ordered_ids);
    }

    /// Moves an enabled localization mod to `target_index` (clamped to valid bounds).
    pub fn move_loc_priority(&mut self, mod_id: &str, target_index: usize) -> bool {
        move_vec_id(&mut self.enabled_locs, mod_id, target_index)
    }

    /// Enables or disables a custom hangar inside this playset.
    ///
    /// Hangars are mutually exclusive: enabling sets `enabled_hangar = Some(mod_id)` (replacing any
    /// previously enabled hangar); disabling clears `enabled_hangar = None` if it matches `mod_id`.
    pub fn set_hangar_enabled(&mut self, mod_id: &str, enabled: bool) {
        if enabled {
            self.enabled_hangar = Some(mod_id.to_string());
        } else if self.enabled_hangar.as_deref() == Some(mod_id) {
            self.enabled_hangar = None;
        }
    }

    /// Enables or disables a custom mission / test drive inside this playset (multi-select).
    pub fn set_mission_enabled(&mut self, mod_id: &str, enabled: bool) {
        toggle_vec_id(&mut self.enabled_missions, mod_id, enabled);
    }

    /// Enables or disables any mod by [`ModKind`] inside this playset.
    pub fn toggle_mod(&mut self, kind: ModKind, mod_id: &str, enabled: bool) {
        match kind {
            ModKind::Skin => self.set_skin_enabled(mod_id, enabled),
            ModKind::Sound => self.set_sound_enabled(mod_id, enabled),
            ModKind::Sight => self.set_sight_enabled(mod_id, enabled),
            ModKind::Localization => self.set_loc_enabled(mod_id, enabled),
            ModKind::Hangar => self.set_hangar_enabled(mod_id, enabled),
            ModKind::Mission => self.set_mission_enabled(mod_id, enabled),
        }
    }

    /// Returns `true` if `mod_id` of `kind` is currently enabled in this playset.
    pub fn is_mod_enabled(&self, kind: ModKind, mod_id: &str) -> bool {
        match kind {
            ModKind::Skin => self.enabled_skins.iter().any(|id| id == mod_id),
            ModKind::Sound => self.enabled_sounds.iter().any(|id| id == mod_id),
            ModKind::Sight => self.enabled_sights.iter().any(|id| id == mod_id),
            ModKind::Localization => self.enabled_locs.iter().any(|id| id == mod_id),
            ModKind::Hangar => self.enabled_hangar.as_deref() == Some(mod_id),
            ModKind::Mission => self.enabled_missions.iter().any(|id| id == mod_id),
        }
    }

    /// Removes references to mod IDs that no longer exist in the library.
    pub fn prune_missing_mods(
        &mut self,
        valid_skins: &BTreeSet<String>,
        valid_sounds: &BTreeSet<String>,
        valid_sights: &BTreeSet<String>,
        valid_locs: &BTreeSet<String>,
        valid_hangars: &BTreeSet<String>,
        valid_missions: &BTreeSet<String>,
    ) {
        self.enabled_skins.retain(|id| valid_skins.contains(id));
        self.enabled_sounds.retain(|id| valid_sounds.contains(id));
        self.disabled_sound_banks
            .retain(|id, _| valid_sounds.contains(id));
        self.enabled_sights.retain(|id| valid_sights.contains(id));
        self.enabled_locs.retain(|id| valid_locs.contains(id));
        if let Some(id) = &self.enabled_hangar
            && !valid_hangars.contains(id)
        {
            self.enabled_hangar = None;
        }
        self.enabled_missions
            .retain(|id| valid_missions.contains(id));
    }

    /// Total number of enabled mods across all categories.
    pub fn total_enabled_mods(&self) -> usize {
        self.enabled_skins.len()
            + self.enabled_sounds.len()
            + self.enabled_sights.len()
            + self.enabled_locs.len()
            + usize::from(self.enabled_hangar.is_some())
            + self.enabled_missions.len()
    }
}

/// Strategy when deleting the currently active playset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeleteActiveFallback {
    /// Enter Vanilla (`纯净模式`, `active_playset_id = None`).
    #[default]
    Vanilla,
    /// Switch to the first remaining playset, or Vanilla (`None`) if none remain.
    FirstRemainingOrVanilla,
}

/// Validates and normalizes a playset name, ensuring uniqueness across `existing`.
pub(crate) fn validate_unique_playset_name(
    raw_name: &str,
    existing: &[Playset],
    ignore_id: Option<&str>,
) -> Result<String, ConfigError> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::EmptyPlaysetName);
    }
    let lowered = trimmed.to_lowercase();
    for ps in existing {
        if ignore_id.is_some_and(|skip| skip == ps.id) {
            continue;
        }
        if ps.name.trim().to_lowercase() == lowered {
            return Err(ConfigError::DuplicatePlaysetName(trimmed.to_string()));
        }
    }
    Ok(trimmed.to_string())
}

/// Generates a deterministic, URL-safe unique playset ID from its name and existing IDs.
pub(crate) fn generate_playset_id(name: &str, existing: &[Playset]) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else if c.is_whitespace() || c == '-' || c == '_' {
                '-'
            } else {
                '_'
            }
        })
        .collect();
    let compact: String = slug
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = if compact.is_empty() || compact.chars().all(|c| c == '_') {
        format!("playset-{}", unix_timestamp_secs())
    } else {
        format!("ps-{compact}")
    };

    if !existing.iter().any(|p| p.id == base) {
        return base;
    }
    for n in 2u32.. {
        let candidate = format!("{base}-{n}");
        if !existing.iter().any(|p| p.id == candidate) {
            return candidate;
        }
    }
    unreachable!("infinite counter")
}

fn toggle_vec_id(vec: &mut Vec<String>, mod_id: &str, enabled: bool) {
    if enabled {
        if !vec.iter().any(|id| id == mod_id) {
            vec.push(mod_id.to_string());
        }
    } else {
        vec.retain(|id| id != mod_id);
    }
}

fn reorder_vec_ids(vec: &mut Vec<String>, ordered_ids: &[String]) {
    let current_set: BTreeSet<String> = vec.iter().cloned().collect();
    let mut next = Vec::with_capacity(vec.len());
    let mut seen = BTreeSet::new();

    for id in ordered_ids {
        if current_set.contains(id) && seen.insert(id.clone()) {
            next.push(id.clone());
        }
    }
    for id in vec.iter() {
        if seen.insert(id.clone()) {
            next.push(id.clone());
        }
    }
    *vec = next;
}

fn move_vec_id(vec: &mut Vec<String>, mod_id: &str, target_index: usize) -> bool {
    let Some(pos) = vec.iter().position(|id| id == mod_id) else {
        return false;
    };
    let item = vec.remove(pos);
    let clamped = target_index.min(vec.len());
    vec.insert(clamped, item);
    true
}
