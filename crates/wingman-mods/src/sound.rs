use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_config::{ModLibrary, SoundDomainTag};

/// Locale/nation tag extracted from a War Thunder FMOD `.bank` filename (e.g. `"zh"`, `"en_us"`,
/// `"ru"`, `"de"`, `"jp"`, `"fr"`).
pub type SoundLocaleTag = String;

/// Known War Thunder FMOD language / nation suffixes ordered longest-first so compound suffixes
/// like `_en_us` strip cleanly before `_en`.
const SOUND_LOCALE_SUFFIXES: &[&str] = &[
    "_en_au", "_en_us", "_en_za", "_en_gb", "_zh_cn", "_zh_tw", "_zhhx", "_zh", "_cn", "_en",
    "_ru", "_de", "_jp", "_fr", "_it", "_sv", "_sw", "_he", "_il", "_pl", "_ko", "_cz", "_hu",
    "_tr", "_th", "_vi", "_pt", "_sp", "_es", "_sr", "_lt", "_ar", "_fi", "_nl", "_hi", "_uk",
    "_us", "_ua",
];

/// Maximum number of RIFF chunks inspected when scanning a `.bank` file for its `FMT ` header.
const MAX_RIFF_CHUNKS_TO_SCAN: usize = 64;

/// Recognized binary container format of an FMOD `.bank` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmodBankContainer {
    /// Standard FMOD Studio RIFF `FEV ` bank container.
    RiffFev,
    /// Raw FMOD Sound Bank 5 (`FSB5`) audio container.
    Fsb5,
    /// Legacy or generic `FMOD` stream header.
    Fmod,
    /// Generic `RIFF` container without an `FEV ` form type.
    RiffOther,
}

/// Metadata parsed from an FMOD `.bank` file's binary RIFF/`FEV ` header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FmodBankHeaderInfo {
    /// Detected binary container kind.
    pub container: FmodBankContainer,
    /// Declared RIFF payload size from bytes 4..8, if this is a RIFF container.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub riff_size: Option<u32>,
    /// FMOD Studio bank format version parsed from the `FMT ` chunk (little-endian `u32`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_version: Option<u32>,
    /// Minimum compatible FMOD Studio format version from the `FMT ` chunk, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat_version: Option<u32>,
}

/// Splits a `.bank` filename into its normalized stem (with leading underscores, extension, and
/// trailing locale suffix removed) and optional [`SoundLocaleTag`].
fn split_bank_stem_and_locale(filename: &str) -> (String, Option<SoundLocaleTag>, String) {
    let base_name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let lower = base_name.to_ascii_lowercase();

    let stripped_ext = lower
        .strip_suffix(".assets.bank")
        .or_else(|| lower.strip_suffix(".strings.bank"))
        .or_else(|| lower.strip_suffix(".bank"))
        .unwrap_or(&lower);
    let stem = stripped_ext.trim_start_matches('_');

    for suffix in SOUND_LOCALE_SUFFIXES {
        if let Some(trimmed) = stem.strip_suffix(suffix)
            && !trimmed.is_empty()
        {
            let locale = suffix.trim_start_matches('_').to_string();
            return (trimmed.to_string(), Some(locale), lower);
        }
    }

    (stem.to_string(), None, lower)
}

/// Classifies a War Thunder FMOD `.bank` or `.assets.bank` filename into its real audio domain.
#[must_use]
pub fn classify_bank_domain(filename: &str) -> SoundDomainTag {
    let (stem, _locale, lower) = split_bank_stem_and_locale(filename);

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

/// Extracts the locale/nation tag (e.g. `"zh"`, `"en_us"`, `"ru"`, `"de"`, `"jp"`, `"fr"`) from a
/// War Thunder FMOD `.bank` or `.assets.bank` filename, if present.
#[must_use]
pub fn classify_bank_locale(filename: &str) -> Option<SoundLocaleTag> {
    split_bank_stem_and_locale(filename).1
}

/// Infers a deduplicated, deterministically sorted list of locale/nation tags from a set of
/// `.bank` filenames.
#[must_use]
pub fn classify_bank_locales(bank_files: &[String]) -> Vec<SoundLocaleTag> {
    let locales: BTreeSet<SoundLocaleTag> = bank_files
        .iter()
        .filter_map(|name| classify_bank_locale(name))
        .collect();
    locales.into_iter().collect()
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

/// Returns `true` if `filename` is a high-risk War Thunder master bank (`masterbank.bank` or
/// `masterbank.strings.bank`, case-insensitive).
#[must_use]
pub fn is_masterbank_file(filename: &str) -> bool {
    let base_name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    base_name.eq_ignore_ascii_case("masterbank.bank")
        || base_name.eq_ignore_ascii_case("masterbank.strings.bank")
}

/// Returns `true` if any entry in `bank_files` is a high-risk master bank file.
#[must_use]
pub fn has_masterbank(bank_files: &[String]) -> bool {
    bank_files.iter().any(|name| is_masterbank_file(name))
}

/// Maps a `.bank` filename to its paired `.assets.bank` partner, and vice versa.
///
/// Returns `None` for non-`.bank` filenames, `.strings.bank` files, or empty stems.
#[must_use]
pub fn paired_bank_name(filename: &str) -> Option<String> {
    let lower = filename.to_ascii_lowercase();
    let base_name = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);

    if base_name.ends_with(".assets.bank") {
        let base_stem_len = base_name.len() - ".assets.bank".len();
        if base_stem_len == 0 {
            return None;
        }
        let prefix_len = filename.len() - ".assets.bank".len();
        return Some(format!("{}.bank", &filename[..prefix_len]));
    }

    if base_name.ends_with(".strings.bank") {
        return None;
    }

    if base_name.ends_with(".bank") {
        let base_stem_len = base_name.len() - ".bank".len();
        if base_stem_len == 0 {
            return None;
        }
        let prefix_len = filename.len() - ".bank".len();
        return Some(format!("{}.assets.bank", &filename[..prefix_len]));
    }

    None
}

/// Expands a single bank filename to include its paired `.bank` / `.assets.bank` partner when that
/// partner is present in `available_banks`, allowing callers to toggle linked banks atomically.
#[must_use]
pub fn expand_paired_bank_names(bank_name: &str, available_banks: &[String]) -> Vec<String> {
    let mut result = Vec::with_capacity(2);
    let primary = available_banks
        .iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(bank_name))
        .cloned()
        .unwrap_or_else(|| bank_name.to_string());
    result.push(primary);

    if let Some(partner) = paired_bank_name(bank_name)
        && let Some(actual_partner) = available_banks
            .iter()
            .find(|candidate| candidate.eq_ignore_ascii_case(&partner))
        && !result
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(actual_partner))
    {
        result.push(actual_partner.clone());
    }

    result
}

/// Parses an FMOD `.bank` binary header from an in-memory byte slice.
///
/// Recognizes RIFF `FEV ` containers (scanning chunks for `FMT ` to extract `format_version` and
/// `compat_version`), raw `FSB5` banks, `FMOD` streams, and generic `RIFF` headers.
#[must_use]
pub fn inspect_fmod_bank_header_bytes(bytes: &[u8]) -> Option<FmodBankHeaderInfo> {
    if bytes.len() < 4 {
        return None;
    }
    if bytes.starts_with(b"FSB5") {
        return Some(FmodBankHeaderInfo {
            container: FmodBankContainer::Fsb5,
            riff_size: None,
            format_version: None,
            compat_version: None,
        });
    }
    if bytes.starts_with(b"FMOD") {
        return Some(FmodBankHeaderInfo {
            container: FmodBankContainer::Fmod,
            riff_size: None,
            format_version: None,
            compat_version: None,
        });
    }
    if !bytes.starts_with(b"RIFF") {
        return None;
    }

    let riff_size = bytes
        .get(4..8)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes);

    if bytes.len() < 12 || &bytes[8..12] != b"FEV " {
        return Some(FmodBankHeaderInfo {
            container: FmodBankContainer::RiffOther,
            riff_size,
            format_version: None,
            compat_version: None,
        });
    }

    let mut format_version = None;
    let mut compat_version = None;
    let mut offset: usize = 12;

    for _ in 0..MAX_RIFF_CHUNKS_TO_SCAN {
        let Some(chunk_hdr) = bytes.get(offset..offset + 8) else {
            break;
        };
        let chunk_id = &chunk_hdr[0..4];
        let chunk_size = u32::from_le_bytes([
            chunk_hdr[4],
            chunk_hdr[5],
            chunk_hdr[6],
            chunk_hdr[7],
        ]) as usize;
        let data_start = offset + 8;

        if chunk_id == b"FMT " {
            let available = bytes.len().saturating_sub(data_start).min(chunk_size);
            if available >= 4 {
                format_version = Some(u32::from_le_bytes([
                    bytes[data_start],
                    bytes[data_start + 1],
                    bytes[data_start + 2],
                    bytes[data_start + 3],
                ]));
            }
            if available >= 8 {
                compat_version = Some(u32::from_le_bytes([
                    bytes[data_start + 4],
                    bytes[data_start + 5],
                    bytes[data_start + 6],
                    bytes[data_start + 7],
                ]));
            }
            break;
        }

        let padded_size = chunk_size.saturating_add(chunk_size & 1);
        let Some(next_offset) = data_start.checked_add(padded_size) else {
            break;
        };
        if next_offset > bytes.len() {
            break;
        }
        offset = next_offset;
    }

    Some(FmodBankHeaderInfo {
        container: FmodBankContainer::RiffFev,
        riff_size,
        format_version,
        compat_version,
    })
}

/// Inspects an FMOD `.bank` file on disk (read-only) to extract its container type and FMOD Studio
/// `FMT ` format version without loading the entire file into memory.
#[must_use]
pub fn inspect_fmod_bank_header(path: &Path) -> Option<FmodBankHeaderInfo> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok().map(|m| m.len());

    let mut header = [0u8; 12];
    let n = read_up_to(&mut file, &mut header)?;
    if n < 4 {
        return None;
    }
    let sig = &header[..n];

    if sig.starts_with(b"FSB5") {
        return Some(FmodBankHeaderInfo {
            container: FmodBankContainer::Fsb5,
            riff_size: None,
            format_version: None,
            compat_version: None,
        });
    }
    if sig.starts_with(b"FMOD") {
        return Some(FmodBankHeaderInfo {
            container: FmodBankContainer::Fmod,
            riff_size: None,
            format_version: None,
            compat_version: None,
        });
    }
    if !sig.starts_with(b"RIFF") {
        return None;
    }

    let riff_size = if n >= 8 {
        Some(u32::from_le_bytes([
            header[4], header[5], header[6], header[7],
        ]))
    } else {
        None
    };

    if n < 12 || &header[8..12] != b"FEV " {
        return Some(FmodBankHeaderInfo {
            container: FmodBankContainer::RiffOther,
            riff_size,
            format_version: None,
            compat_version: None,
        });
    }

    let mut format_version = None;
    let mut compat_version = None;
    let mut pos: u64 = 12;

    for _ in 0..MAX_RIFF_CHUNKS_TO_SCAN {
        let mut chunk_hdr = [0u8; 8];
        if read_up_to(&mut file, &mut chunk_hdr)? < 8 {
            break;
        }
        pos = pos.saturating_add(8);

        let chunk_id = &chunk_hdr[0..4];
        let chunk_size = u32::from_le_bytes([
            chunk_hdr[4],
            chunk_hdr[5],
            chunk_hdr[6],
            chunk_hdr[7],
        ]);

        if chunk_id == b"FMT " {
            let to_read = (chunk_size as usize).min(8);
            let mut fmt_buf = [0u8; 8];
            let got = read_up_to(&mut file, &mut fmt_buf[..to_read])?;
            if got >= 4 {
                format_version = Some(u32::from_le_bytes([
                    fmt_buf[0], fmt_buf[1], fmt_buf[2], fmt_buf[3],
                ]));
            }
            if got >= 8 {
                compat_version = Some(u32::from_le_bytes([
                    fmt_buf[4], fmt_buf[5], fmt_buf[6], fmt_buf[7],
                ]));
            }
            break;
        }

        let skip = u64::from(chunk_size).saturating_add(u64::from(chunk_size & 1));
        let Some(next_pos) = pos.checked_add(skip) else {
            break;
        };
        if let Some(len) = file_len
            && next_pos > len
        {
            break;
        }
        if file.seek(SeekFrom::Start(next_pos)).is_err() {
            break;
        }
        pos = next_pos;
    }

    Some(FmodBankHeaderInfo {
        container: FmodBankContainer::RiffFev,
        riff_size,
        format_version,
        compat_version,
    })
}

/// Reads up to `buf.len()` bytes from `reader`, retrying on `Interrupted` until either `buf` is
/// filled or EOF is reached.
fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> Option<usize> {
    let mut total = 0;
    while total < buf.len() {
        match reader.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    Some(total)
}

/// Performs a lightweight header check to verify that a `.bank` file carries a recognized FMOD /
/// RIFF / FSB5 magic signature rather than being an empty or corrupted placeholder.
#[must_use]
pub fn is_valid_fmod_bank_header(path: &Path) -> bool {
    inspect_fmod_bank_header(path).is_some()
}

/// Inspects `<WT_ROOT>/sound/masterbank.bank` (read-only) to determine the game's FMOD Studio bank
/// format version.
#[must_use]
pub fn inspect_game_fmod_version(game_root: &Path) -> Option<u32> {
    let sound_dir = game_root.join("sound");
    let primary = sound_dir.join("masterbank.bank");
    if primary.is_file() {
        return inspect_fmod_bank_header(&primary).and_then(|info| info.format_version);
    }
    let fallback = sound_dir.join("MasterBank.bank");
    if fallback.is_file() {
        return inspect_fmod_bank_header(&fallback).and_then(|info| info.format_version);
    }
    None
}

/// Returns `true` when a bank with FMOD format version `bank_ver` can be loaded by a game runtime
/// at `game_ver`.
///
/// FMOD Studio runtimes are backwards-compatible with older bank format versions (`bank_ver <=
/// game_ver`) but reject banks built with a newer format version (`bank_ver > game_ver`). Zero
/// versions are treated as invalid.
#[must_use]
pub const fn is_fmod_version_compatible(bank_ver: u32, game_ver: u32) -> bool {
    bank_ver > 0 && game_ver > 0 && bank_ver <= game_ver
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

/// Reason why a `.bank` / `.assets.bank` pair is mismatched in the active sound playset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BankPairMismatchKind {
    /// `foo.bank` and `foo.assets.bank` are served by two different sound mods.
    SplitAcrossMods,
    /// One file in the pair is enabled while its partner in the same mod is disabled.
    PartnerDisabledInSameMod,
}

/// Structured mismatch record when a `.bank` and its `.assets.bank` partner are split across
/// different mods or half-disabled within the same mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankPairMismatch {
    /// Primary metadata bank filename (e.g. `foo.bank`).
    pub bank_name: String,
    /// Paired assets bank filename (e.g. `foo.assets.bank`).
    pub assets_bank_name: String,
    /// Mod ID serving `bank_name`, if enabled in the effective deployment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank_mod_id: Option<String>,
    /// Display name of the mod serving `bank_name`, if enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank_mod_display_name: Option<String>,
    /// Mod ID serving `assets_bank_name`, if enabled in the effective deployment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets_mod_id: Option<String>,
    /// Display name of the mod serving `assets_bank_name`, if enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets_mod_display_name: Option<String>,
    /// Specific mismatch cause.
    pub kind: BankPairMismatchKind,
    /// Inferred audio domain tag for the bank pair.
    pub domain_tag: SoundDomainTag,
}

/// Deterministic sound mod resolution graph for an active playset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundConflictGraph {
    /// Final winning `.bank` files to deploy into `sound/mod/`, sorted deterministically.
    pub effective_banks: Vec<EffectiveBankEntry>,
    /// All detected `.bank` overlaps across enabled sound mods, sorted deterministically.
    pub conflicts: Vec<BankConflict>,
    /// Detected `.bank` <-> `.assets.bank` pair mismatches across or within enabled mods.
    #[serde(default)]
    pub pair_mismatches: Vec<BankPairMismatch>,
}

/// Computes the deterministic winning `sound/mod/*.bank` deployment map, conflict list, and
/// `.bank` <-> `.assets.bank` pair mismatch diagnostics from ordered enabled sound mod IDs (index
/// `0` = highest priority) and per-mod disabled `.bank` sets.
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
    // Tracks per-mod disabled banks (lowercase key -> original filename) that actually belong to
    // that mod, so we can detect half-disabled `.bank`/`.assets.bank` pairs within the same mod.
    let mut disabled_by_mod: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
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
                disabled_by_mod
                    .entry(record.id.clone())
                    .or_default()
                    .entry(key)
                    .or_insert(bank_name);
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

    let mut mismatch_map: BTreeMap<String, BankPairMismatch> = BTreeMap::new();

    for (key, slot) in &slots {
        let Some(partner_name) = paired_bank_name(&slot.winner.bank_name) else {
            continue;
        };
        let partner_key = partner_name.to_ascii_lowercase();
        let is_assets_slot = key.ends_with(".assets.bank");
        let canonical_key = if is_assets_slot {
            partner_key.clone()
        } else {
            key.clone()
        };

        if let Some(partner_slot) = slots.get(&partner_key) {
            if slot.winner.winner_mod_id != partner_slot.winner.winner_mod_id {
                let (bank_slot, assets_slot) = if is_assets_slot {
                    (partner_slot, slot)
                } else {
                    (slot, partner_slot)
                };
                mismatch_map
                    .entry(canonical_key)
                    .or_insert_with(|| BankPairMismatch {
                        bank_name: bank_slot.winner.bank_name.clone(),
                        assets_bank_name: assets_slot.winner.bank_name.clone(),
                        bank_mod_id: Some(bank_slot.winner.winner_mod_id.clone()),
                        bank_mod_display_name: Some(bank_slot.winner.winner_display_name.clone()),
                        assets_mod_id: Some(assets_slot.winner.winner_mod_id.clone()),
                        assets_mod_display_name: Some(
                            assets_slot.winner.winner_display_name.clone(),
                        ),
                        kind: BankPairMismatchKind::SplitAcrossMods,
                        domain_tag: bank_slot.winner.domain_tag.clone(),
                    });
            }
        } else if let Some(disabled_map) = disabled_by_mod.get(&slot.winner.winner_mod_id)
            && let Some(disabled_partner_name) = disabled_map.get(&partner_key)
        {
            mismatch_map
                .entry(canonical_key)
                .or_insert_with(|| if is_assets_slot {
                    BankPairMismatch {
                        bank_name: disabled_partner_name.clone(),
                        assets_bank_name: slot.winner.bank_name.clone(),
                        bank_mod_id: None,
                        bank_mod_display_name: None,
                        assets_mod_id: Some(slot.winner.winner_mod_id.clone()),
                        assets_mod_display_name: Some(slot.winner.winner_display_name.clone()),
                        kind: BankPairMismatchKind::PartnerDisabledInSameMod,
                        domain_tag: slot.winner.domain_tag.clone(),
                    }
                } else {
                    BankPairMismatch {
                        bank_name: slot.winner.bank_name.clone(),
                        assets_bank_name: disabled_partner_name.clone(),
                        bank_mod_id: Some(slot.winner.winner_mod_id.clone()),
                        bank_mod_display_name: Some(slot.winner.winner_display_name.clone()),
                        assets_mod_id: None,
                        assets_mod_display_name: None,
                        kind: BankPairMismatchKind::PartnerDisabledInSameMod,
                        domain_tag: slot.winner.domain_tag.clone(),
                    }
                });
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
        pair_mismatches: mismatch_map.into_values().collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use wingman_config::SoundModRecord;

    use super::*;

    /// Builds a synthetic RIFF `FEV ` binary buffer with arbitrary chunks.
    fn build_synthetic_riff_fev(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(b"FEV ");
        for (id, payload) in chunks {
            body.extend_from_slice(*id);
            body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            body.extend_from_slice(payload);
            if payload.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn make_sound_record(id: &str, name: &str, banks: &[&str]) -> SoundModRecord {
        let bank_files: Vec<String> = banks.iter().map(|s| (*s).to_string()).collect();
        SoundModRecord {
            id: id.into(),
            display_name: name.into(),
            stored_path: PathBuf::from(format!("/lib/{id}")),
            byte_size: 1024,
            imported_at: 1,
            domain_tags: classify_bank_domains(&bank_files),
            locales: classify_bank_locales(&bank_files),
            has_masterbank: has_masterbank(&bank_files),
            bank_files,
            verified_game_version: None,
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: Vec::new(),
            source_url: None,
            fmod_format_version: None,
        }
    }

    #[test]
    fn inspect_fmod_bank_header_parses_riff_fev_fmt_chunk() {
        let mut fmt_payload = Vec::new();
        fmt_payload.extend_from_slice(&0x8fu32.to_le_bytes()); // format_version = 143
        fmt_payload.extend_from_slice(&0x7cu32.to_le_bytes()); // compat_version = 124
        let bank_bytes = build_synthetic_riff_fev(&[
            (b"JUNK", b"odd"), // odd-sized chunk tests 1-byte RIFF padding alignment
            (b"FMT ", &fmt_payload),
            (b"SND ", b"audio-data"),
        ]);

        let info_mem = inspect_fmod_bank_header_bytes(&bank_bytes).expect("valid RIFF FEV");
        assert_eq!(info_mem.container, FmodBankContainer::RiffFev);
        assert_eq!(info_mem.format_version, Some(0x8f));
        assert_eq!(info_mem.compat_version, Some(0x7c));
        assert_eq!(info_mem.riff_size, Some((bank_bytes.len() - 8) as u32));

        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("test.bank");
        fs::write(&path, &bank_bytes).unwrap();

        let info_disk = inspect_fmod_bank_header(&path).expect("valid bank on disk");
        assert_eq!(info_disk, info_mem);
        assert!(is_valid_fmod_bank_header(&path));
    }

    #[test]
    fn inspect_fmod_bank_header_handles_fsb5_fmod_and_invalid_headers() {
        let tmp = TempDir::new().unwrap();

        let fsb_path = tmp.path().join("raw.bank");
        fs::write(&fsb_path, b"FSB5\x01\x00\x00\x00").unwrap();
        let fsb_info = inspect_fmod_bank_header(&fsb_path).unwrap();
        assert_eq!(fsb_info.container, FmodBankContainer::Fsb5);
        assert_eq!(fsb_info.format_version, None);
        assert!(is_valid_fmod_bank_header(&fsb_path));

        let fmod_path = tmp.path().join("legacy.bank");
        fs::write(&fmod_path, b"FMODstream").unwrap();
        let fmod_info = inspect_fmod_bank_header(&fmod_path).unwrap();
        assert_eq!(fmod_info.container, FmodBankContainer::Fmod);
        assert!(is_valid_fmod_bank_header(&fmod_path));

        let wav_path = tmp.path().join("other.bank");
        fs::write(&wav_path, b"RIFF\x24\x00\x00\x00WAVE").unwrap();
        let wav_info = inspect_fmod_bank_header(&wav_path).unwrap();
        assert_eq!(wav_info.container, FmodBankContainer::RiffOther);
        assert_eq!(wav_info.format_version, None);
        assert!(is_valid_fmod_bank_header(&wav_path));

        let bad_path = tmp.path().join("corrupt.bank");
        fs::write(&bad_path, b"NOT_A_BANK").unwrap();
        assert!(inspect_fmod_bank_header(&bad_path).is_none());
        assert!(!is_valid_fmod_bank_header(&bad_path));

        let short_path = tmp.path().join("tiny.bank");
        fs::write(&short_path, b"RI").unwrap();
        assert!(inspect_fmod_bank_header(&short_path).is_none());
        assert!(!is_valid_fmod_bank_header(&short_path));
    }

    #[test]
    fn inspect_game_fmod_version_and_compatibility_checks() {
        let tmp = TempDir::new().unwrap();
        let sound_dir = tmp.path().join("sound");
        fs::create_dir_all(&sound_dir).unwrap();

        // Missing masterbank -> None
        assert_eq!(inspect_game_fmod_version(tmp.path()), None);

        let fmt_payload = 143u32.to_le_bytes();
        let masterbank = build_synthetic_riff_fev(&[(b"FMT ", &fmt_payload)]);
        fs::write(sound_dir.join("masterbank.bank"), &masterbank).unwrap();

        let game_ver = inspect_game_fmod_version(tmp.path()).expect("game version");
        assert_eq!(game_ver, 143);

        assert!(is_fmod_version_compatible(143, game_ver));
        assert!(is_fmod_version_compatible(140, game_ver));
        assert!(!is_fmod_version_compatible(149, game_ver));
        assert!(!is_fmod_version_compatible(0, game_ver));
        assert!(!is_fmod_version_compatible(143, 0));
    }

    #[test]
    fn classify_bank_locale_and_locales_preserve_tags() {
        assert_eq!(
            classify_bank_locale("_crew_dialogs_ground_zh.bank").as_deref(),
            Some("zh")
        );
        assert_eq!(
            classify_bank_locale("_crew_dialogs_ground_zh.assets.bank").as_deref(),
            Some("zh")
        );
        assert_eq!(
            classify_bank_locale("sub/dir/_crew_dialogs_air_en_us.bank").as_deref(),
            Some("en_us")
        );
        assert_eq!(
            classify_bank_locale("_crew_dialogs_ground_ru.bank").as_deref(),
            Some("ru")
        );
        assert_eq!(
            classify_bank_locale("_crew_dialogs_ground_de.bank").as_deref(),
            Some("de")
        );
        assert_eq!(
            classify_bank_locale("_crew_dialogs_ground_jp.bank").as_deref(),
            Some("jp")
        );
        assert_eq!(
            classify_bank_locale("_crew_dialogs_ground_fr.bank").as_deref(),
            Some("fr")
        );
        assert_eq!(classify_bank_locale("aircraft_gui.bank"), None);
        assert_eq!(classify_bank_locale("zh.bank"), None);

        let locales = classify_bank_locales(&[
            "_crew_dialogs_ground_zh.bank".into(),
            "_crew_dialogs_ground_zh.assets.bank".into(),
            "_crew_dialogs_ground_en_us.bank".into(),
            "_crew_dialogs_ground_jp.bank".into(),
            "aircraft_gui.bank".into(),
        ]);
        assert_eq!(locales, vec!["en_us", "jp", "zh"]);
    }

    #[test]
    fn paired_bank_name_and_expand_paired_bank_names_work() {
        assert_eq!(
            paired_bank_name("_crew_dialogs_ground_zh.bank").as_deref(),
            Some("_crew_dialogs_ground_zh.assets.bank")
        );
        assert_eq!(
            paired_bank_name("_crew_dialogs_ground_zh.assets.bank").as_deref(),
            Some("_crew_dialogs_ground_zh.bank")
        );
        assert_eq!(paired_bank_name("masterbank.strings.bank"), None);
        assert_eq!(paired_bank_name("readme.txt"), None);
        assert_eq!(paired_bank_name(".bank"), None);
        assert_eq!(paired_bank_name(".assets.bank"), None);

        let available = vec![
            "_crew_dialogs_ground_zh.bank".to_string(),
            "_crew_dialogs_ground_zh.assets.bank".to_string(),
            "music.bank".to_string(),
        ];
        assert_eq!(
            expand_paired_bank_names("_crew_dialogs_ground_zh.bank", &available),
            vec![
                "_crew_dialogs_ground_zh.bank",
                "_crew_dialogs_ground_zh.assets.bank"
            ]
        );
        assert_eq!(
            expand_paired_bank_names("_crew_dialogs_ground_zh.assets.bank", &available),
            vec![
                "_crew_dialogs_ground_zh.assets.bank",
                "_crew_dialogs_ground_zh.bank"
            ]
        );
        assert_eq!(
            expand_paired_bank_names("music.bank", &available),
            vec!["music.bank"]
        );
    }

    #[test]
    fn compute_sound_conflicts_detects_cross_mod_and_half_disabled_pair_mismatches() {
        let mut lib = ModLibrary::default();
        lib.upsert_sound(make_sound_record(
            "mod-a",
            "Mod A",
            &[
                "_crew_dialogs_ground_zh.bank",
                "tanks_weapons.bank",
                "tanks_weapons.assets.bank",
            ],
        ));
        lib.upsert_sound(make_sound_record(
            "mod-b",
            "Mod B",
            &[
                "_crew_dialogs_ground_zh.bank",
                "_crew_dialogs_ground_zh.assets.bank",
            ],
        ));

        // 1. Cross-mod split: mod-a wins `_crew_dialogs_ground_zh.bank`, mod-b wins
        //    `_crew_dialogs_ground_zh.assets.bank`. `tanks_weapons` pair is intact in mod-a.
        let graph = compute_sound_conflicts(
            &["mod-a".into(), "mod-b".into()],
            &lib,
            &BTreeMap::new(),
        );
        assert_eq!(graph.pair_mismatches.len(), 1);
        let m = &graph.pair_mismatches[0];
        assert_eq!(m.kind, BankPairMismatchKind::SplitAcrossMods);
        assert_eq!(m.bank_name, "_crew_dialogs_ground_zh.bank");
        assert_eq!(m.assets_bank_name, "_crew_dialogs_ground_zh.assets.bank");
        assert_eq!(m.bank_mod_id.as_deref(), Some("mod-a"));
        assert_eq!(m.assets_mod_id.as_deref(), Some("mod-b"));

        // 2. Single-mod half-disabled: disable `tanks_weapons.assets.bank` in mod-a.
        let mut disabled = BTreeMap::new();
        disabled.insert("mod-a".into(), vec!["tanks_weapons.assets.bank".into()]);
        let graph2 = compute_sound_conflicts(&["mod-a".into()], &lib, &disabled);
        assert_eq!(graph2.pair_mismatches.len(), 1);
        let m2 = &graph2.pair_mismatches[0];
        assert_eq!(m2.kind, BankPairMismatchKind::PartnerDisabledInSameMod);
        assert_eq!(m2.bank_name, "tanks_weapons.bank");
        assert_eq!(m2.assets_bank_name, "tanks_weapons.assets.bank");
        assert_eq!(m2.bank_mod_id.as_deref(), Some("mod-a"));
        assert_eq!(m2.assets_mod_id, None);

        // 3. Disabling both paired banks atomically yields zero mismatches.
        let mut disabled_both = BTreeMap::new();
        disabled_both.insert(
            "mod-a".into(),
            expand_paired_bank_names(
                "tanks_weapons.bank",
                &lib.get_sound("mod-a").unwrap().bank_files,
            ),
        );
        let graph3 = compute_sound_conflicts(&["mod-a".into()], &lib, &disabled_both);
        assert!(graph3.pair_mismatches.is_empty());
    }

    #[test]
    fn masterbank_detection_identifies_high_risk_files() {
        assert!(is_masterbank_file("masterbank.bank"));
        assert!(is_masterbank_file("MasterBank.BANK"));
        assert!(is_masterbank_file("sound/mod/masterbank.strings.bank"));
        assert!(!is_masterbank_file("aircraft_gui.bank"));
        assert!(!is_masterbank_file("my_masterbank_fix.bank"));

        assert!(has_masterbank(&[
            "aircraft_gui.bank".into(),
            "masterbank.bank".into(),
        ]));
        assert!(has_masterbank(&["masterbank.strings.bank".into()]));
        assert!(!has_masterbank(&[
            "aircraft_gui.bank".into(),
            "music.bank".into(),
        ]));
    }

    #[test]
    fn sound_conflict_graph_serde_backwards_compatible_without_pair_mismatches() {
        let legacy_json = r#"{"effective_banks":[],"conflicts":[]}"#;
        let parsed: SoundConflictGraph = serde_json::from_str(legacy_json).unwrap();
        assert!(parsed.effective_banks.is_empty());
        assert!(parsed.conflicts.is_empty());
        assert!(parsed.pair_mismatches.is_empty());
    }

    #[test]
    fn sound_mod_record_serde_backwards_compatible_and_skips_defaults() {
        let legacy_json = r#"{
            "id": "snd-legacy",
            "display_name": "Legacy Pack",
            "stored_path": "/lib/snd-legacy",
            "byte_size": 512,
            "imported_at": 1700000000,
            "bank_files": ["_crew_dialogs_ground_zh.bank"],
            "domain_tags": ["crew"]
        }"#;
        let parsed: SoundModRecord = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.fmod_format_version, None);
        assert!(parsed.locales.is_empty());
        assert!(!parsed.has_masterbank);

        let reserialized = serde_json::to_string(&parsed).unwrap();
        assert!(!reserialized.contains("fmod_format_version"));
        assert!(!reserialized.contains("locales"));
        assert!(!reserialized.contains("has_masterbank"));
    }
}
