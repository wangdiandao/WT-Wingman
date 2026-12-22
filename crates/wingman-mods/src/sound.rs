use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_config::{ModLibrary, SoundDomainTag};

/// Known War Thunder FMOD language / nation suffixes ordered longest-first so compound suffixes
/// like `_en_us` strip cleanly before `_en`.
const SOUND_LOCALE_SUFFIXES: &[&str] = &[
    "_en_au", "_en_us", "_en_za", "_en_gb", "_zh_cn", "_zh_tw", "_zhhx", "_zh", "_cn", "_en",
    "_ru", "_de", "_jp", "_fr", "_it", "_sv", "_sw", "_he", "_il", "_pl", "_ko", "_cz", "_hu",
    "_tr", "_th", "_vi", "_pt", "_sp", "_es", "_sr", "_lt", "_ar", "_fi", "_nl", "_hi", "_uk",
    "_us", "_ua",
];

/// Classifies a War Thunder FMOD `.bank` or `.assets.bank` filename into its real audio domain.
#[must_use]
pub fn classify_bank_domain(filename: &str) -> SoundDomainTag {
    let base_name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let lower = base_name.to_ascii_lowercase();

    let stripped_ext = lower
        .strip_suffix(".assets.bank")
        .or_else(|| lower.strip_suffix(".bank"))
        .unwrap_or(&lower);
    let mut stem = stripped_ext.trim_start_matches('_').to_string();

    // Strip longest matching country/language suffix if present.
    for suffix in SOUND_LOCALE_SUFFIXES {
        if let Some(trimmed) = stem.strip_suffix(suffix)
            && !trimmed.is_empty()
        {
            stem = trimmed.to_string();
            break;
        }
    }

    if stem.starts_with("crew_dialogs")
        || stem == "dialogs_chat"
        || stem == "infantry_voices"
        || stem.contains("crew_voice")
    {
        return SoundDomainTag::Crew;
    }
    if stem.contains("vws")
        || stem.contains("rwr")
        || stem.contains("betty")
        || stem.contains("rita")
        || stem.contains("voice_warning")
        || stem.contains("warning_system")
    {
        return SoundDomainTag::Vws;
    }
    if stem.contains("radio") || stem.starts_with("dialogs_wopl") {
        return SoundDomainTag::Radio;
    }
    if stem == "aircraft_gui" || stem.ends_with("_gui") || stem == "gui" {
        return SoundDomainTag::Ui;
    }
    if stem.ends_with("_weapons")
        || stem.ends_with("_guns")
        || stem.ends_with("_explosions")
        || stem.contains("weapon")
        || stem.contains("gun")
    {
        return SoundDomainTag::Weapons;
    }
    if stem.ends_with("_engines") || stem.ends_with("_engine") || stem.contains("engine") {
        return SoundDomainTag::Engines;
    }
    if stem.ends_with("_music") || stem == "music" {
        return SoundDomainTag::Music;
    }
    if stem.ends_with("_ambient") || stem == "ambient" {
        return SoundDomainTag::Ambient;
    }
    if stem.ends_with("_effects")
        || stem.ends_with("_effect")
        || stem.ends_with("_object_crash")
        || stem.ends_with("_common")
        || stem.contains("effect")
        || stem.contains("kill")
        || stem.contains("hit_feedback")
    {
        return SoundDomainTag::Effects;
    }

    SoundDomainTag::Other(if stem.is_empty() { lower } else { stem })
}

/// Performs a lightweight header check to verify that a `.bank` file carries a recognized FMOD /
/// RIFF / FSB5 magic signature rather than being an empty or corrupted placeholder.
#[must_use]
pub fn is_valid_fmod_bank_header(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 12];
    let Ok(n) = file.read(&mut header) else {
        return false;
    };
    if n < 4 {
        return false;
    }
    let sig = &header[..n];
    // FMOD Studio banks are RIFF containers (`RIFF....FEV `) or raw FSB5 (`FSB5`) / FMOD streams.
    sig.starts_with(b"RIFF") || sig.starts_with(b"FSB5") || sig.starts_with(b"FMOD")
}

/// Infers a deduplicated, deterministically sorted list of [`SoundDomainTag`]s from a set of
/// `.bank` filenames.
#[must_use]
pub fn classify_bank_domains(bank_files: &[String]) -> Vec<SoundDomainTag> {
    let tags: BTreeSet<SoundDomainTag> = bank_files
        .iter()
        .map(|name| classify_bank_domain(name))
        .collect();
    tags.into_iter().collect()
}

/// Winning `.bank` file that will be deployed to `<WT_ROOT>/sound/mod/<bank_name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveBankEntry {
    /// Original filename of the `.bank` file (e.g. `aircraft_gui.bank`).
    pub bank_name: String,
    /// Owning sound mod ID (highest priority among enabled providers).
    pub winner_mod_id: String,
    /// Human-readable display name of the winning sound mod.
    pub winner_display_name: String,
    /// Full source file path inside the managed library.
    pub source_path: PathBuf,
    /// Inferred audio domain tag.
    pub domain_tag: SoundDomainTag,
}

/// Structured conflict record when 2+ enabled sound mods provide the same `.bank` filename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankConflict {
    /// Conflicting `.bank` filename.
    pub bank_name: String,
    /// Winning (highest-priority) mod ID.
    pub winner_mod_id: String,
    /// Winning mod display name.
    pub winner_display_name: String,
    /// Lower-priority mod IDs whose copy of this `.bank` is overridden.
    pub overridden_mod_ids: Vec<String>,
    /// Lower-priority mod display names matching `overridden_mod_ids`.
    pub overridden_display_names: Vec<String>,
    /// Inferred audio domain tag.
    pub domain_tag: SoundDomainTag,
}

/// Deterministic sound mod resolution graph for an active playset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundConflictGraph {
    /// Final winning `.bank` files to deploy into `sound/mod/`, sorted deterministically.
    pub effective_banks: Vec<EffectiveBankEntry>,
    /// All detected `.bank` overlaps across enabled sound mods, sorted deterministically.
    pub conflicts: Vec<BankConflict>,
}

/// Computes the deterministic winning `sound/mod/*.bank` deployment map and conflict list from
/// ordered enabled sound mod IDs (index `0` = highest priority) and per-mod disabled `.bank` sets.
#[must_use]
pub fn compute_sound_conflicts(
    enabled_sound_ids: &[String],
    library: &ModLibrary,
    disabled_banks: &BTreeMap<String, Vec<String>>,
) -> SoundConflictGraph {
    struct BankSlot {
        winner: EffectiveBankEntry,
        overridden_ids: Vec<String>,
        overridden_names: Vec<String>,
    }

    let mut slots: BTreeMap<String, BankSlot> = BTreeMap::new();
    let lookup = library.lookup();

    for mod_id in enabled_sound_ids {
        let Some(record) = lookup.get_sound(mod_id) else {
            continue;
        };
        let disabled_list = disabled_banks.get(mod_id);
        let disabled_set: Option<HashSet<String>> = disabled_list
            .filter(|list| list.len() > 8)
            .map(|list| list.iter().map(|d| d.to_ascii_lowercase()).collect());

        // Sort bank files within the mod for deterministic processing.
        let mut sorted_banks = record.bank_files.clone();
        sorted_banks.sort_by_key(|b| b.to_ascii_lowercase());

        for bank_name in sorted_banks {
            let key = bank_name.to_ascii_lowercase();
            let is_disabled = if let Some(set) = &disabled_set {
                set.contains(&key)
            } else {
                disabled_list
                    .is_some_and(|list| list.iter().any(|d| d.eq_ignore_ascii_case(&bank_name)))
            };
            if is_disabled {
                continue;
            }

            let source_path = record.stored_path.join(&bank_name);
            let domain_tag = classify_bank_domain(&bank_name);

            if let Some(existing) = slots.get_mut(&key) {
                if existing.winner.winner_mod_id != record.id
                    && !existing.overridden_ids.iter().any(|id| id == &record.id)
                {
                    existing.overridden_ids.push(record.id.clone());
                    existing.overridden_names.push(record.display_name.clone());
                }
            } else {
                slots.insert(
                    key,
                    BankSlot {
                        winner: EffectiveBankEntry {
                            bank_name,
                            winner_mod_id: record.id.clone(),
                            winner_display_name: record.display_name.clone(),
                            source_path,
                            domain_tag,
                        },
                        overridden_ids: Vec::new(),
                        overridden_names: Vec::new(),
                    },
                );
            }
        }
    }

    let mut effective_banks = Vec::with_capacity(slots.len());
    let mut conflicts = Vec::new();

    for (_, slot) in slots {
        if !slot.overridden_ids.is_empty() {
            conflicts.push(BankConflict {
                bank_name: slot.winner.bank_name.clone(),
                winner_mod_id: slot.winner.winner_mod_id.clone(),
                winner_display_name: slot.winner.winner_display_name.clone(),
                overridden_mod_ids: slot.overridden_ids,
                overridden_display_names: slot.overridden_names,
                domain_tag: slot.winner.domain_tag.clone(),
            });
        }
        effective_banks.push(slot.winner);
    }

    SoundConflictGraph {
        effective_banks,
        conflicts,
    }
}
