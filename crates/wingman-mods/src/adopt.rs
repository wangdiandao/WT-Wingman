//! Unified two-stage local game surface scanner and non-destructive adoption pipeline.
//!
//! Stage 1 ([`scan_local_game_surfaces`]) is strictly read-only and inspects all 6 official
//! War Thunder user-customization surfaces without mutating `<WT_ROOT>` or `UserSights/`.
//!
//! Stage 2 ([`commit_adopt_candidates`]) copies only user-selected candidates into the managed
//! `library/` directory (and returns localization overlay metadata so UI layers can launch
//! 3-way Diff Review cleanly).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{BlkKind, SightBlkInfo, classify_blk_bytes, read_config_switches};
use wingman_config::{
    DataPaths, DeploymentLedger, HangarRecord, ManagedSurface, MissionRecord, ModKind, ModLibrary,
    SightRecord, SightScope, SkinRecord, SoundDomainTag, SoundModRecord, normalize_ledger_key,
};
use wingman_game::GamePaths;
use wingman_loc::{LocalizationBlk, validate_lang_relative_entry};

use crate::deployer::ReconcileReport;
use crate::error::ModsError;
use crate::importer::{
    ImportedMod, existing_hangar_ids, existing_mission_ids, existing_sight_ids,
    existing_skin_deploy_folders, existing_skin_ids, existing_sound_ids, generate_unique_mod_id,
    unix_timestamp_secs,
};
use crate::preview::{MAX_PREVIEW_INPUT_BYTES, save_preview_from_bytes};
use crate::sight::{normalize_sight_scope, patch_sight_dir_match_exp_class};
use crate::skin::{compute_skin_dds_summary, unique_skin_deploy_folder_name};
use crate::sniff::{
    DuplicateMatchReason, ExistingModMatch, ImportVariant, VariantMetadata,
    compute_dir_fingerprint, detect_variant_matches, hash_manifest_entries,
};
use crate::sound::{classify_bank_domain, classify_bank_domains, is_valid_fmod_bank_header};

/// Minimum number of unmanaged vehicle target folders inside a single `UserSights/` root that
/// triggers aggregation into a single structured sight pack candidate.
const MULTI_VEHICLE_SIGHT_PACK_THRESHOLD: usize = 3;

/// Official War Thunder subdirectories inside `UserSights/` that store game-managed
/// built-in sight presets rather than custom user sight reticles.
const OFFICIAL_USER_SIGHTS_DIRS: &[&str] = &["tank_sight_presets"];

/// Known official War Thunder root `.blk` filenames excluded from custom hangar scanning.
const OFFICIAL_ROOT_BLK_FILES: &[&str] = &[
    "config.blk",
    "aces.blk",
    "launcher.blk",
    "dagor.blk",
    "settings.blk",
    "global.blk",
    "pc.blk",
    "gaijin_selfupdater.blk",
    "gjagent.blk",
    "bpreport.blk",
    "eac_launcher.blk",
    "be_launcher.blk",
    "updater.blk",
];

/// Non-fatal diagnostic warning attached to an [`AdoptCandidate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdoptWarning {
    /// Skin folder starts with `template_` (War Thunder's stock sample skin generator output).
    TemplateSkinFolder,
    /// One or more textures referenced by a skin `.blk` are missing on disk.
    MissingSkinTextures { missing: Vec<String> },
    /// One or more `.bank` files failed FMOD header validation (empty or invalid magic).
    InvalidBankFiles { files: Vec<String> },
    /// One or more `.bank` files were found inside a subdirectory of `sound/mod/` (War Thunder
    /// only loads top-level `sound/mod/*.bank`).
    NestedSoundBankFiles { files: Vec<String> },
    /// Bare sight `.blk` file(s) lack a populated `matchExpClass` block.
    SightMissingMatchExpClass { blk_files: Vec<String> },
    /// Sight file(s) match War Thunder's stock auto-generated grid sight template
    /// (`sight_1.blk` with no custom drawing geometry).
    TemplateSightFile,
    /// One or more binary (compiled) `.blk` files were encountered and skipped.
    BinaryBlkSkipped { files: Vec<String> },
}

/// Real file-derived category metadata attached to an [`AdoptCandidate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdoptCandidateMetadata {
    Skin {
        vehicle_ids: Vec<String>,
        blk_files: Vec<String>,
        missing_textures: Vec<String>,
        is_template_folder: bool,
        /// Actual folder containing the skin `.blk` & textures (unwrapped 1-level wrapper if any).
        effective_skin_dir: PathBuf,
    },
    Sound {
        bank_files: Vec<String>,
        domain_tags: Vec<SoundDomainTag>,
    },
    Sight {
        blk_files: Vec<String>,
        scope: SightScope,
        has_usersights_structure: bool,
        vehicle_targets: Vec<String>,
        source_sights_root: PathBuf,
        is_aggregated_pack: bool,
    },
    Mission {
        mission_blks: Vec<String>,
        companion_csvs: Vec<String>,
        has_custom_content: bool,
    },
    Hangar {
        entry_blk: String,
        mission_blk: Option<String>,
        is_active_in_config: bool,
    },
    Localization {
        localization_blk: PathBuf,
        overlay_csv_rel_paths: Vec<String>,
        resolved_csv_paths: Vec<PathBuf>,
    },
}

/// Single unmanaged local mod discovered during Stage 1 ([`scan_local_game_surfaces`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptCandidate {
    /// Deterministic identifier unique within a [`LocalScanReport`].
    pub id: String,
    /// Official mod category.
    pub kind: ModKind,
    /// Clean human-readable display name derived strictly from real file/folder/domain names.
    pub display_name: String,
    /// Primary path on disk inside `<WT_ROOT>` or `UserSights/`.
    pub source_path: PathBuf,
    /// Additional companion or grouped file paths belonging to this candidate (e.g. grouped
    /// `.bank` files, companion `usr_*.csv`, sibling `hangarMission` `.blk`, aggregated sight
    /// `.blk`s, or localization overlay CSVs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_source_paths: Vec<PathBuf>,
    /// Total byte size of files belonging to this candidate.
    pub byte_size: u64,
    /// Total number of files belonging to this candidate.
    pub file_count: usize,
    /// Whether this candidate should be pre-checked in the `AdoptSheet` confirmation UI.
    /// Defaults to `false` for library duplicates, stock `template_*` skin folders, and
    /// unmodified stock `sight_1.blk` templates.
    pub selected_by_default: bool,
    /// Real file-derived category metadata.
    pub metadata: AdoptCandidateMetadata,
    /// Non-fatal diagnostic warnings surfaced during scanning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<AdoptWarning>,
    /// Existing managed library mods that match this candidate (identical content, same name,
    /// bank overlap, etc.).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub existing_matches: Vec<ExistingModMatch>,
    /// Deterministic content fingerprint used for library deduplication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_fingerprint: Option<String>,
}

/// Reason why a local file or folder was skipped during scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptSkipReason {
    /// Already deployed and tracked by WT-Wingman's [`DeploymentLedger`].
    ManagedByLedger,
    /// Byte-for-byte identical mod content already exists in the managed [`ModLibrary`].
    AlreadyInLibrary,
    /// Recognized official War Thunder file (e.g. `config.blk`, `aces.blk`).
    OfficialGameFile,
    /// Empty directory with no mod payload.
    EmptyDirectory,
    /// File or directory did not contain a valid, recognizable mod payload.
    InvalidOrUnrecognized,
}

/// Record of a local path skipped during [`scan_local_game_surfaces`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptSkippedItem {
    pub kind: ModKind,
    pub path: PathBuf,
    pub reason: AdoptSkipReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Read-only Stage 1 report returned by [`scan_local_game_surfaces`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalScanReport {
    /// Scanned `<WT_ROOT>` directory, if provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_dir: Option<PathBuf>,
    /// Deduplicated list of `UserSights` root directories actually scanned.
    #[serde(default)]
    pub scanned_user_sights_dirs: Vec<PathBuf>,
    /// Optional category filter applied to this scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_kind: Option<ModKind>,
    /// Unmanaged local mod candidates ready for user review and selective adoption.
    #[serde(default)]
    pub candidates: Vec<AdoptCandidate>,
    /// Local files/folders skipped during scanning (managed by ledger, official files, invalid).
    #[serde(default)]
    pub skipped: Vec<AdoptSkippedItem>,
    /// Active custom `hangarBlk` value currently set in `<WT_ROOT>/config.blk`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_hangar_blk: Option<String>,
}

impl LocalScanReport {
    /// Returns the total number of discovered candidates.
    #[must_use]
    pub fn candidate_count(&self) -> usize {
        self.candidates.len()
    }

    /// Returns the IDs of all candidates pre-selected by default.
    #[must_use]
    pub fn default_selected_ids(&self) -> Vec<String> {
        self.candidates
            .iter()
            .filter(|c| c.selected_by_default)
            .map(|c| c.id.clone())
            .collect()
    }

    /// Returns candidates belonging to `kind`.
    #[must_use]
    pub fn candidates_by_kind(&self, kind: ModKind) -> Vec<&AdoptCandidate> {
        self.candidates.iter().filter(|c| c.kind == kind).collect()
    }
}

/// Options controlling Stage 2 ([`commit_adopt_candidates`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AdoptCommitOptions {
    /// Optional current War Thunder client version recorded onto adopted sound mods.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_game_version: Option<String>,
    /// When `true` and committing bare sight `.blk` files targeting [`SightScope::AllTanks`],
    /// automatically inject standard ground `matchExpClass` entries.
    #[serde(default)]
    pub auto_add_match_exp_class: bool,
}

/// Third-party Paradigm A localization overlay surfaced by adoption so UI layers can open
/// 3-way Diff Review or import it cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptedLocCandidate {
    pub candidate_id: String,
    pub display_name: String,
    pub source_path: PathBuf,
    pub localization_blk: PathBuf,
    pub overlay_csv_rel_paths: Vec<String>,
    pub resolved_csv_paths: Vec<PathBuf>,
}

/// Result returned by Stage 2 ([`commit_adopt_candidates`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptCommitReport {
    /// Mods safely copied into the managed library (Skins, Sounds, Sights, Hangars, Missions).
    #[serde(default)]
    pub adopted: Vec<ImportedMod>,
    /// Selected localization overlay candidates returned with source path/metadata for Diff Review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loc_candidates: Vec<AdoptedLocCandidate>,
    /// Candidates that failed to commit, as `(candidate_id, error_message)` pairs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<(String, String)>,
    /// Playset ID into which adopted mods were enabled (populated by `WingmanCore`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_in_playset_id: Option<String>,
    /// Scoped reconciliation report if adopted mods were enabled in the active playset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile_report: Option<ReconcileReport>,
}

/// Stage 1: Strictly read-only scan of all 6 official War Thunder local customization surfaces.
///
/// Never mutates `<WT_ROOT>` or any `UserSights/` directory.
pub fn scan_local_game_surfaces(
    game_paths: Option<&GamePaths>,
    user_sights_dirs: &[PathBuf],
    library: &ModLibrary,
    ledger: &DeploymentLedger,
    filter_kind: Option<ModKind>,
) -> Result<LocalScanReport, ModsError> {
    let mut report = LocalScanReport {
        game_dir: game_paths.map(|gp| gp.root().to_path_buf()),
        filter_kind,
        ..LocalScanReport::default()
    };

    let want = |k: ModKind| filter_kind.is_none() || filter_kind == Some(k);

    if let Some(gp) = game_paths {
        let ledger_matches_game = ledger
            .game_dir
            .as_deref()
            .is_some_and(|ld| paths_equal_normalized(ld, gp.root()));

        if want(ModKind::Skin) {
            scan_skins_surface(gp, library, ledger, ledger_matches_game, &mut report)?;
        }
        if want(ModKind::Sound) {
            scan_sounds_surface(gp, library, ledger, ledger_matches_game, &mut report)?;
        }
        if want(ModKind::Mission) {
            scan_missions_surface(gp, library, ledger, ledger_matches_game, &mut report)?;
        }
        if want(ModKind::Hangar) {
            scan_hangars_surface(gp, library, ledger, ledger_matches_game, &mut report)?;
        }
        if want(ModKind::Localization) {
            scan_localization_surface(gp, ledger, ledger_matches_game, &mut report)?;
        }
    }

    if want(ModKind::Sight) {
        let deduped_sights_dirs = dedup_existing_dirs(user_sights_dirs);
        report.scanned_user_sights_dirs = deduped_sights_dirs.clone();
        scan_sights_surfaces(&deduped_sights_dirs, library, ledger, &mut report)?;
    }

    // Omit candidates whose content is already byte-for-byte present in the managed library so
    // re-scanning after non-destructive adoption does not resurface already-adopted mods.
    let mut filtered_candidates = Vec::with_capacity(report.candidates.len());
    for cand in report.candidates.drain(..) {
        if let Some(matched) = cand
            .existing_matches
            .iter()
            .find(|m| matches!(m.reason, DuplicateMatchReason::IdenticalContent))
        {
            report.skipped.push(AdoptSkippedItem {
                kind: cand.kind,
                path: cand.source_path,
                reason: AdoptSkipReason::AlreadyInLibrary,
                detail: Some(matched.display_name.clone()),
            });
        } else {
            filtered_candidates.push(cand);
        }
    }
    report.candidates = filtered_candidates;

    Ok(report)
}

/// Stage 2: Safely copies selected candidates from `report` into `<data_paths>/library/` and
/// registers them in `library`.
///
/// Strictly read-only with respect to `<WT_ROOT>` and `UserSights/`. Localization candidates are
/// returned in [`AdoptCommitReport::loc_candidates`] with their source paths/metadata so UI layers
/// can open 3-way Diff Review or import them cleanly.
pub fn commit_adopt_candidates(
    report: &LocalScanReport,
    selected_ids: &[String],
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    options: &AdoptCommitOptions,
) -> Result<AdoptCommitReport, ModsError> {
    let wanted: HashSet<&str> = selected_ids.iter().map(String::as_str).collect();
    if wanted.is_empty() {
        return Ok(AdoptCommitReport::default());
    }

    let chosen: Vec<&AdoptCandidate> = report
        .candidates
        .iter()
        .filter(|c| wanted.contains(c.id.as_str()))
        .collect();
    if chosen.is_empty() {
        return Ok(AdoptCommitReport::default());
    }

    let needs_library_dirs = chosen.iter().any(|c| c.kind != ModKind::Localization);
    if needs_library_dirs {
        data_paths.ensure_dirs()?;
    }

    let imported_at = unix_timestamp_secs();
    let previews_dir = data_paths.previews_dir();
    let mut commit_report = AdoptCommitReport::default();

    for cand in chosen {
        match &cand.metadata {
            AdoptCandidateMetadata::Skin {
                vehicle_ids,
                blk_files,
                missing_textures,
                effective_skin_dir,
                ..
            } => {
                match commit_skin_candidate(
                    cand,
                    effective_skin_dir,
                    vehicle_ids,
                    blk_files,
                    missing_textures,
                    data_paths,
                    &previews_dir,
                    library,
                    imported_at,
                ) {
                    Ok(rec) => commit_report.adopted.push(ImportedMod::Skin(rec)),
                    Err(err) => commit_report
                        .failed
                        .push((cand.id.clone(), err.to_string())),
                }
            }
            AdoptCandidateMetadata::Sound {
                bank_files,
                domain_tags,
            } => {
                match commit_sound_candidate(
                    cand,
                    bank_files,
                    domain_tags,
                    data_paths,
                    library,
                    options,
                    imported_at,
                ) {
                    Ok(rec) => commit_report.adopted.push(ImportedMod::Sound(rec)),
                    Err(err) => commit_report
                        .failed
                        .push((cand.id.clone(), err.to_string())),
                }
            }
            AdoptCandidateMetadata::Sight {
                blk_files,
                scope,
                has_usersights_structure,
                source_sights_root,
                ..
            } => {
                match commit_sight_candidate(
                    cand,
                    blk_files,
                    scope,
                    *has_usersights_structure,
                    source_sights_root,
                    data_paths,
                    library,
                    options,
                    imported_at,
                ) {
                    Ok(rec) => commit_report.adopted.push(ImportedMod::Sight(rec)),
                    Err(err) => commit_report
                        .failed
                        .push((cand.id.clone(), err.to_string())),
                }
            }
            AdoptCandidateMetadata::Mission {
                mission_blks,
                companion_csvs,
                has_custom_content,
            } => {
                match commit_mission_candidate(
                    cand,
                    mission_blks,
                    companion_csvs,
                    *has_custom_content,
                    data_paths,
                    library,
                    imported_at,
                ) {
                    Ok(rec) => commit_report.adopted.push(ImportedMod::Mission(rec)),
                    Err(err) => commit_report
                        .failed
                        .push((cand.id.clone(), err.to_string())),
                }
            }
            AdoptCandidateMetadata::Hangar {
                entry_blk,
                mission_blk,
                ..
            } => {
                match commit_hangar_candidate(
                    cand,
                    entry_blk,
                    mission_blk.as_deref(),
                    data_paths,
                    library,
                    imported_at,
                ) {
                    Ok(rec) => commit_report.adopted.push(ImportedMod::Hangar(rec)),
                    Err(err) => commit_report
                        .failed
                        .push((cand.id.clone(), err.to_string())),
                }
            }
            AdoptCandidateMetadata::Localization {
                localization_blk,
                overlay_csv_rel_paths,
                resolved_csv_paths,
            } => {
                commit_report.loc_candidates.push(AdoptedLocCandidate {
                    candidate_id: cand.id.clone(),
                    display_name: cand.display_name.clone(),
                    source_path: cand.source_path.clone(),
                    localization_blk: localization_blk.clone(),
                    overlay_csv_rel_paths: overlay_csv_rel_paths.clone(),
                    resolved_csv_paths: resolved_csv_paths.clone(),
                });
            }
        }
    }

    Ok(commit_report)
}

// ============================================================================
// Surface 1: Skins (`<WT_ROOT>/UserSkins/`)
// ============================================================================

fn scan_skins_surface(
    game_paths: &GamePaths,
    library: &ModLibrary,
    ledger: &DeploymentLedger,
    ledger_matches_game: bool,
    report: &mut LocalScanReport,
) -> Result<(), ModsError> {
    let user_skins = game_paths.user_skins_dir();
    if !user_skins.is_dir() {
        return Ok(());
    }

    let managed_skin_roots: HashSet<String> = if ledger_matches_game {
        ledger
            .entries_for_surface(ManagedSurface::UserSkins)
            .filter_map(|e| {
                let key = normalize_ledger_key(&e.relative_path);
                key.strip_prefix("userskins/")
                    .and_then(|rest| rest.split('/').next())
                    .map(str::to_owned)
            })
            .collect()
    } else {
        HashSet::new()
    };

    let mut entries: Vec<PathBuf> = fs::read_dir(&user_skins)
        .map_err(|e| ModsError::io(&user_skins, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    let mut seq = 0usize;
    for entry in entries {
        if !entry.is_dir() {
            continue;
        }
        let Some(folder_name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if managed_skin_roots.contains(&folder_name.to_ascii_lowercase()) {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Skin,
                path: entry,
                reason: AdoptSkipReason::ManagedByLedger,
                detail: None,
            });
            continue;
        }

        let is_template_folder = folder_name.to_ascii_lowercase().starts_with("template_");

        // Inspect depth-0 skin `.blk`s first; if none, unwrap 1-level wrapper subfolder(s).
        if let Some(inspected) = inspect_skin_folder(&entry) {
            let cand = build_skin_candidate(
                seq,
                folder_name,
                &entry,
                &entry,
                is_template_folder,
                inspected,
                library,
            );
            seq += 1;
            report.candidates.push(cand);
            continue;
        }

        // Check 1-level nested wrapper directories.
        let mut child_dirs: Vec<PathBuf> = fs::read_dir(&entry)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        child_dirs.sort();

        let mut found_nested = Vec::new();
        for child in child_dirs {
            if let Some(inspected) = inspect_skin_folder(&child) {
                found_nested.push((child, inspected));
            }
        }

        if found_nested.is_empty() {
            let is_empty = fs::read_dir(&entry)
                .ok()
                .is_some_and(|mut it| it.next().is_none());
            if is_template_folder {
                // Surface stock/empty `template_*` folders with warning & unchecked by default.
                let cand = AdoptCandidate {
                    id: format!("adopt-skin-{seq}"),
                    kind: ModKind::Skin,
                    display_name: folder_name.to_owned(),
                    source_path: entry.clone(),
                    extra_source_paths: Vec::new(),
                    byte_size: 0,
                    file_count: 0,
                    selected_by_default: false,
                    metadata: AdoptCandidateMetadata::Skin {
                        vehicle_ids: Vec::new(),
                        blk_files: Vec::new(),
                        missing_textures: Vec::new(),
                        is_template_folder: true,
                        effective_skin_dir: entry,
                    },
                    warnings: vec![AdoptWarning::TemplateSkinFolder],
                    existing_matches: Vec::new(),
                    content_fingerprint: None,
                };
                seq += 1;
                report.candidates.push(cand);
            } else {
                report.skipped.push(AdoptSkippedItem {
                    kind: ModKind::Skin,
                    path: entry,
                    reason: if is_empty {
                        AdoptSkipReason::EmptyDirectory
                    } else {
                        AdoptSkipReason::InvalidOrUnrecognized
                    },
                    detail: None,
                });
            }
            continue;
        }

        let single_nested = found_nested.len() == 1;
        for (child_dir, inspected) in found_nested {
            let label = if single_nested {
                folder_name.to_owned()
            } else {
                child_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(folder_name)
                    .to_owned()
            };
            let cand = build_skin_candidate(
                seq,
                &label,
                &child_dir,
                &child_dir,
                is_template_folder,
                inspected,
                library,
            );
            seq += 1;
            report.candidates.push(cand);
        }
    }

    Ok(())
}

struct InspectedSkinFolder {
    vehicle_ids: Vec<String>,
    blk_files: Vec<String>,
    texture_files: Vec<String>,
    missing_textures: Vec<String>,
    byte_size: u64,
    file_count: usize,
    binary_blks: Vec<String>,
}

fn inspect_skin_folder(dir: &Path) -> Option<InspectedSkinFolder> {
    let mut blk_paths = Vec::new();
    let mut existing_files_lower: HashSet<String> = HashSet::new();
    let mut texture_files = Vec::new();
    let mut all_files = Vec::new();
    collect_files_recursive_follow_none(dir, &mut all_files);

    let mut byte_size = 0u64;
    for path in &all_files {
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        byte_size = byte_size.saturating_add(meta.len());
        let Ok(rel) = path.strip_prefix(dir) else {
            continue;
        };
        let rel_fwd = path_to_forward_slashes(rel);
        let lower = rel_fwd.to_ascii_lowercase();
        let fname_lower = lower.rsplit('/').next().unwrap_or(&lower).to_owned();
        existing_files_lower.insert(fname_lower);
        existing_files_lower.insert(lower.clone());

        if !rel_fwd.contains('/') && lower.ends_with(".blk") {
            blk_paths.push((rel_fwd, path.clone()));
        } else if lower.ends_with(".dds") || lower.ends_with(".tga") {
            texture_files.push(rel_fwd);
        }
    }

    if blk_paths.is_empty() {
        return None;
    }

    let mut vehicle_ids = BTreeSet::new();
    let mut valid_blks = Vec::new();
    let mut missing_textures = BTreeSet::new();
    let mut binary_blks = Vec::new();

    for (rel_blk, full_path) in blk_paths {
        let Ok(bytes) = fs::read(&full_path) else {
            continue;
        };
        match classify_blk_bytes(&bytes, Some(&rel_blk)) {
            BlkKind::Skin(info) => {
                valid_blks.push(rel_blk);
                if let Some(vid) = info.vehicle_id {
                    vehicle_ids.insert(vid);
                }
                for tex in &info.referenced_textures {
                    let base = tex
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or(tex)
                        .trim()
                        .trim_end_matches('*');
                    if base.is_empty() {
                        continue;
                    }
                    let base_lower = base.to_ascii_lowercase();
                    let found_exact = existing_files_lower.contains(&base_lower);
                    let found_alt = if let Some(stem) = base_lower.strip_suffix(".tga") {
                        existing_files_lower.contains(&format!("{stem}.dds"))
                    } else if let Some(stem) = base_lower.strip_suffix(".dds") {
                        existing_files_lower.contains(&format!("{stem}.tga"))
                    } else {
                        false
                    };
                    if !found_exact && !found_alt {
                        missing_textures.insert(base.to_owned());
                    }
                }
            }
            BlkKind::Binary(_) => binary_blks.push(rel_blk),
            _ => {}
        }
    }

    if valid_blks.is_empty() {
        return None;
    }

    valid_blks.sort_by_key(|s| s.to_ascii_lowercase());
    texture_files.sort_by_key(|s| s.to_ascii_lowercase());

    Some(InspectedSkinFolder {
        vehicle_ids: vehicle_ids.into_iter().collect(),
        blk_files: valid_blks,
        texture_files,
        missing_textures: missing_textures.into_iter().collect(),
        byte_size,
        file_count: all_files.len(),
        binary_blks,
    })
}

fn build_skin_candidate(
    seq: usize,
    display_name: &str,
    source_path: &Path,
    effective_skin_dir: &Path,
    is_template_folder: bool,
    inspected: InspectedSkinFolder,
    library: &ModLibrary,
) -> AdoptCandidate {
    let fp = compute_dir_fingerprint(effective_skin_dir, ModKind::Skin);
    let probe_variant = ImportVariant {
        id: format!("adopt-skin-{seq}"),
        label: display_name.to_owned(),
        kind: ModKind::Skin,
        relative_root: PathBuf::new(),
        byte_size: inspected.byte_size,
        file_count: inspected.file_count,
        selected_by_default: true,
        metadata: VariantMetadata::Skin {
            vehicle_ids: inspected.vehicle_ids.clone(),
            blk_files: inspected.blk_files.clone(),
            texture_files: inspected.texture_files,
            missing_textures: inspected.missing_textures.clone(),
            preview_image: None,
        },
        content_fingerprint: fp.clone(),
        existing_matches: Vec::new(),
    };
    let existing_matches = detect_variant_matches(&probe_variant, Some(display_name), library);
    let is_duplicate = has_strong_duplicate(&existing_matches);

    let mut warnings = Vec::new();
    if is_template_folder {
        warnings.push(AdoptWarning::TemplateSkinFolder);
    }
    if !inspected.missing_textures.is_empty() {
        warnings.push(AdoptWarning::MissingSkinTextures {
            missing: inspected.missing_textures.clone(),
        });
    }
    if !inspected.binary_blks.is_empty() {
        warnings.push(AdoptWarning::BinaryBlkSkipped {
            files: inspected.binary_blks,
        });
    }

    AdoptCandidate {
        id: format!("adopt-skin-{seq}"),
        kind: ModKind::Skin,
        display_name: display_name.to_owned(),
        source_path: source_path.to_path_buf(),
        extra_source_paths: Vec::new(),
        byte_size: inspected.byte_size,
        file_count: inspected.file_count,
        selected_by_default: !is_template_folder && !is_duplicate,
        metadata: AdoptCandidateMetadata::Skin {
            vehicle_ids: inspected.vehicle_ids,
            blk_files: inspected.blk_files,
            missing_textures: inspected.missing_textures,
            is_template_folder,
            effective_skin_dir: effective_skin_dir.to_path_buf(),
        },
        warnings,
        existing_matches,
        content_fingerprint: fp,
    }
}

// ============================================================================
// Surface 2: Sounds (`<WT_ROOT>/sound/mod/`)
// ============================================================================

fn scan_sounds_surface(
    game_paths: &GamePaths,
    library: &ModLibrary,
    ledger: &DeploymentLedger,
    ledger_matches_game: bool,
    report: &mut LocalScanReport,
) -> Result<(), ModsError> {
    let sound_mod_dir = game_paths.sound_mod_dir();
    if !sound_mod_dir.is_dir() {
        return Ok(());
    }

    let managed_sound_keys: HashSet<String> = if ledger_matches_game {
        ledger
            .entries_for_surface(ManagedSurface::SoundMod)
            .map(|e| normalize_ledger_key(&e.relative_path))
            .collect()
    } else {
        HashSet::new()
    };

    let mut entries: Vec<PathBuf> = fs::read_dir(&sound_mod_dir)
        .map_err(|e| ModsError::io(&sound_mod_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    let mut valid_banks: Vec<(String, PathBuf, u64)> = Vec::new();
    let mut invalid_banks: Vec<String> = Vec::new();
    let mut nested_banks: Vec<String> = Vec::new();

    for entry in entries {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if entry.is_dir() {
            // Check subdirectories for misplaced `.bank` files.
            let mut sub_files = Vec::new();
            collect_files_recursive_follow_none(&entry, &mut sub_files);
            for sub in sub_files {
                if sub
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("bank"))
                    && let Ok(rel) = sub.strip_prefix(&sound_mod_dir)
                {
                    nested_banks.push(path_to_forward_slashes(rel));
                }
            }
            continue;
        }
        if !entry.is_file() {
            continue;
        }
        if !name.to_ascii_lowercase().ends_with(".bank") {
            continue;
        }
        let ledger_rel = PathBuf::from("sound").join("mod").join(name);
        if managed_sound_keys.contains(&normalize_ledger_key(&ledger_rel)) {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Sound,
                path: entry,
                reason: AdoptSkipReason::ManagedByLedger,
                detail: None,
            });
            continue;
        }

        let byte_size = fs::metadata(&entry).map(|m| m.len()).unwrap_or(0);
        if byte_size == 0 || !is_valid_fmod_bank_header(&entry) {
            invalid_banks.push(name.to_owned());
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Sound,
                path: entry,
                reason: AdoptSkipReason::InvalidOrUnrecognized,
                detail: Some("invalid FMOD .bank header".to_owned()),
            });
            continue;
        }
        valid_banks.push((name.to_owned(), entry, byte_size));
    }

    if valid_banks.is_empty() {
        return Ok(());
    }

    // Group unmanaged valid `.bank` files by primary `SoundDomainTag`.
    let mut groups: BTreeMap<SoundDomainTag, Vec<(String, PathBuf, u64)>> = BTreeMap::new();
    for (fname, path, size) in valid_banks {
        let tag = classify_bank_domain(&fname);
        groups.entry(tag).or_default().push((fname, path, size));
    }

    let existing_names_lower: HashSet<String> = library
        .sounds
        .iter()
        .map(|s| s.display_name.to_ascii_lowercase())
        .collect();
    let mut used_candidate_names: HashSet<String> = HashSet::new();

    for (idx, (domain, mut files)) in groups.into_iter().enumerate() {
        files.sort_by_key(|a| a.0.to_ascii_lowercase());

        let bank_files: Vec<String> = files.iter().map(|(n, _, _)| n.clone()).collect();
        let extra_paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let byte_size: u64 = files.iter().map(|(_, _, sz)| *sz).sum();
        let file_count = files.len();
        let domain_tags = classify_bank_domains(&bank_files);

        // Compute content fingerprint identical to `compute_dir_fingerprint(..., ModKind::Sound)`.
        let manifest: Vec<(String, u64, &Path)> = files
            .iter()
            .map(|(n, p, sz)| (n.to_ascii_lowercase(), *sz, p.as_path()))
            .collect();
        let fp = Some(hash_manifest_entries(manifest));

        let domain_label = sound_domain_display_label(&domain);
        let base_name = format!("Local Audio - {domain_label}");
        let display_name =
            unique_display_name(&base_name, &existing_names_lower, &mut used_candidate_names);

        let probe_variant = ImportVariant {
            id: format!("adopt-sound-{idx}"),
            label: display_name.clone(),
            kind: ModKind::Sound,
            relative_root: PathBuf::new(),
            byte_size,
            file_count,
            selected_by_default: true,
            metadata: VariantMetadata::Sound {
                bank_files: bank_files.clone(),
                domain_tags: domain_tags.clone(),
                preview_image: None,
            },
            content_fingerprint: fp.clone(),
            existing_matches: Vec::new(),
        };
        let existing_matches = detect_variant_matches(&probe_variant, Some(&display_name), library);
        let is_duplicate = existing_matches.iter().any(|m| {
            matches!(
                m.reason,
                DuplicateMatchReason::IdenticalContent
                    | DuplicateMatchReason::SameDisplayName
                    | DuplicateMatchReason::HighBankOverlap { .. }
            )
        });

        let mut warnings = Vec::new();
        if idx == 0 {
            if !invalid_banks.is_empty() {
                warnings.push(AdoptWarning::InvalidBankFiles {
                    files: invalid_banks.clone(),
                });
            }
            if !nested_banks.is_empty() {
                warnings.push(AdoptWarning::NestedSoundBankFiles {
                    files: nested_banks.clone(),
                });
            }
        }

        report.candidates.push(AdoptCandidate {
            id: format!("adopt-sound-{idx}"),
            kind: ModKind::Sound,
            display_name,
            source_path: sound_mod_dir.clone(),
            extra_source_paths: extra_paths,
            byte_size,
            file_count,
            selected_by_default: !is_duplicate,
            metadata: AdoptCandidateMetadata::Sound {
                bank_files,
                domain_tags,
            },
            warnings,
            existing_matches,
            content_fingerprint: fp,
        });
    }

    Ok(())
}

// ============================================================================
// Surface 3: Sights (all per-UID + legacy `UserSights/` directories)
// ============================================================================

fn scan_sights_surfaces(
    sights_dirs: &[PathBuf],
    library: &ModLibrary,
    ledger: &DeploymentLedger,
    report: &mut LocalScanReport,
) -> Result<(), ModsError> {
    let mut seq = 0usize;

    for sights_dir in sights_dirs {
        // CRITICAL: Only treat ledger `UserSights` entries as managed when `ledger.user_sights_dir`
        // matches the EXACT `sights_dir` currently being scanned (preventing cross-UID collisions).
        let ledger_matches_dir = ledger
            .user_sights_dir
            .as_deref()
            .is_some_and(|ld| paths_equal_normalized(ld, sights_dir));

        let managed_sight_keys: HashSet<String> = if ledger_matches_dir {
            ledger
                .entries_for_surface(ManagedSurface::UserSights)
                .map(|e| normalize_ledger_key(&e.relative_path))
                .collect()
        } else {
            HashSet::new()
        };

        let mut entries: Vec<PathBuf> = fs::read_dir(sights_dir)
            .map_err(|e| ModsError::io(sights_dir, e))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        entries.sort();

        // Collect root `.blk` files, `all_tanks` `.blk` files, and per-vehicle target folders.
        let mut root_blks: Vec<ScannedSightBlk> = Vec::new();
        let mut all_tanks_blks: Vec<ScannedSightBlk> = Vec::new();
        let mut vehicle_folders: Vec<(String, PathBuf, Vec<ScannedSightBlk>)> = Vec::new();

        for entry in entries {
            let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if entry.is_file() {
                if !name.to_ascii_lowercase().ends_with(".blk") {
                    continue;
                }
                let ledger_rel = PathBuf::from("UserSights").join(name);
                if managed_sight_keys.contains(&normalize_ledger_key(&ledger_rel)) {
                    report.skipped.push(AdoptSkippedItem {
                        kind: ModKind::Sight,
                        path: entry,
                        reason: AdoptSkipReason::ManagedByLedger,
                        detail: None,
                    });
                    continue;
                }
                if let Some(scanned) = inspect_sight_blk_file(&entry, name, sights_dir, report) {
                    root_blks.push(scanned);
                }
                continue;
            }

            if !entry.is_dir() {
                continue;
            }

            if is_official_user_sights_dir(name) {
                report.skipped.push(AdoptSkippedItem {
                    kind: ModKind::Sight,
                    path: entry,
                    reason: AdoptSkipReason::OfficialGameFile,
                    detail: Some("built-in sight presets directory".to_owned()),
                });
                continue;
            }

            let dir_rel = PathBuf::from("UserSights").join(name);
            if managed_sight_keys.contains(&normalize_ledger_key(&dir_rel)) {
                report.skipped.push(AdoptSkippedItem {
                    kind: ModKind::Sight,
                    path: entry,
                    reason: AdoptSkipReason::ManagedByLedger,
                    detail: None,
                });
                continue;
            }

            // Walk recursively inside `<target>/` to detect both 1-level `<target>/*.blk`
            // and nested `<target>/sub/*.blk`.
            let mut sub_files = Vec::new();
            collect_files_recursive_follow_none(&entry, &mut sub_files);
            sub_files.sort();

            let mut target_blks = Vec::new();
            for sub in sub_files {
                if !sub
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("blk"))
                {
                    continue;
                }
                let Ok(rel_from_sights) = sub.strip_prefix(sights_dir) else {
                    continue;
                };
                let ledger_rel = PathBuf::from("UserSights").join(rel_from_sights);
                if managed_sight_keys.contains(&normalize_ledger_key(&ledger_rel)) {
                    report.skipped.push(AdoptSkippedItem {
                        kind: ModKind::Sight,
                        path: sub,
                        reason: AdoptSkipReason::ManagedByLedger,
                        detail: None,
                    });
                    continue;
                }
                let rel_fwd = path_to_forward_slashes(rel_from_sights);
                if let Some(scanned) = inspect_sight_blk_file(&sub, &rel_fwd, sights_dir, report) {
                    target_blks.push(scanned);
                }
            }

            if target_blks.is_empty() {
                continue;
            }

            if name.eq_ignore_ascii_case("all_tanks") {
                all_tanks_blks.extend(target_blks);
            } else {
                vehicle_folders.push((name.to_owned(), entry, target_blks));
            }
        }

        // 1. Emit root `.blk` candidates.
        for blk in root_blks {
            let stem = blk
                .full_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&blk.rel_path)
                .to_owned();
            let cand = build_bare_sight_candidate(
                seq,
                stem,
                blk,
                SightScope::AllTanks,
                sights_dir,
                library,
            );
            seq += 1;
            report.candidates.push(cand);
        }

        // 2. Emit `all_tanks` candidates (unless aggregated with a multi-vehicle pack).
        let should_aggregate = vehicle_folders.len() >= MULTI_VEHICLE_SIGHT_PACK_THRESHOLD;
        if !should_aggregate {
            for blk in all_tanks_blks {
                let stem = blk
                    .full_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&blk.rel_path)
                    .to_owned();
                let cand = build_bare_sight_candidate(
                    seq,
                    stem,
                    blk,
                    SightScope::AllTanks,
                    sights_dir,
                    library,
                );
                seq += 1;
                report.candidates.push(cand);
            }

            for (vehicle_id, folder_path, blks) in vehicle_folders {
                let has_nested = blks.iter().any(|b| b.rel_path.matches('/').count() >= 2);
                if blks.len() == 1 && !has_nested {
                    let blk = blks.into_iter().next().expect("checked len == 1");
                    let stem = blk
                        .full_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&blk.rel_path);
                    let label = format!("{vehicle_id} - {stem}");
                    let cand = build_bare_sight_candidate(
                        seq,
                        label,
                        blk,
                        SightScope::Vehicles(vec![vehicle_id]),
                        sights_dir,
                        library,
                    );
                    seq += 1;
                    report.candidates.push(cand);
                } else {
                    let cand = build_structured_sight_candidate(
                        seq,
                        vehicle_id.clone(),
                        folder_path,
                        vec![vehicle_id],
                        blks,
                        sights_dir,
                        false,
                        library,
                    );
                    seq += 1;
                    report.candidates.push(cand);
                }
            }
        } else {
            // Aggregate >= 3 vehicle target folders (plus any `all_tanks` in the same root)
            // into a single structured `AdoptCandidate`.
            let mut targets: Vec<String> = vehicle_folders
                .iter()
                .map(|(vid, _, _)| vid.clone())
                .collect();
            let mut all_blks: Vec<ScannedSightBlk> = Vec::new();
            for (_, _, blks) in vehicle_folders {
                all_blks.extend(blks);
            }
            if !all_tanks_blks.is_empty() {
                targets.push("all_tanks".to_owned());
                all_blks.extend(all_tanks_blks);
            }
            targets.sort_by_key(|t| t.to_ascii_lowercase());

            let pack_name = derive_sights_pack_name(sights_dir);
            let cand = build_structured_sight_candidate(
                seq,
                pack_name,
                sights_dir.to_path_buf(),
                targets,
                all_blks,
                sights_dir,
                true,
                library,
            );
            seq += 1;
            report.candidates.push(cand);
        }
    }

    Ok(())
}

struct ScannedSightBlk {
    rel_path: String,
    full_path: PathBuf,
    byte_size: u64,
    missing_match_exp_class: bool,
    is_stock_template: bool,
}

fn is_official_user_sights_dir(name: &str) -> bool {
    OFFICIAL_USER_SIGHTS_DIRS
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

fn is_stock_sight_template(path: &Path, info: &SightBlkInfo) -> bool {
    let is_stock_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("sight_1.blk"));
    is_stock_name
        && info.line_count == 0
        && info.circle_count == 0
        && info.text_count == 0
        && info.quad_count == 0
}

fn inspect_sight_blk_file(
    full_path: &Path,
    rel_path: &str,
    _sights_dir: &Path,
    report: &mut LocalScanReport,
) -> Option<ScannedSightBlk> {
    let bytes = fs::read(full_path).ok()?;
    let byte_size = bytes.len() as u64;
    match classify_blk_bytes(&bytes, Some(rel_path)) {
        BlkKind::Sight(info) => {
            let is_stock_template = is_stock_sight_template(full_path, &info);
            Some(ScannedSightBlk {
                rel_path: rel_path.to_owned(),
                full_path: full_path.to_path_buf(),
                byte_size,
                missing_match_exp_class: info.match_exp_classes.is_empty(),
                is_stock_template,
            })
        }
        BlkKind::Binary(_) => {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Sight,
                path: full_path.to_path_buf(),
                reason: AdoptSkipReason::InvalidOrUnrecognized,
                detail: Some("binary .blk".to_owned()),
            });
            None
        }
        _ => {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Sight,
                path: full_path.to_path_buf(),
                reason: AdoptSkipReason::InvalidOrUnrecognized,
                detail: None,
            });
            None
        }
    }
}

fn build_bare_sight_candidate(
    seq: usize,
    display_name: String,
    blk: ScannedSightBlk,
    scope: SightScope,
    sights_root: &Path,
    library: &ModLibrary,
) -> AdoptCandidate {
    let fname = blk
        .full_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&blk.rel_path)
        .to_owned();
    let fp = Some(hash_manifest_entries(vec![(
        fname.to_ascii_lowercase(),
        blk.byte_size,
        blk.full_path.as_path(),
    )]));

    let vehicle_targets = match &scope {
        SightScope::AllTanks => Vec::new(),
        SightScope::Vehicles(v) => v.clone(),
    };
    let probe_variant = ImportVariant {
        id: format!("adopt-sight-{seq}"),
        label: display_name.clone(),
        kind: ModKind::Sight,
        relative_root: PathBuf::new(),
        byte_size: blk.byte_size,
        file_count: 1,
        selected_by_default: true,
        metadata: VariantMetadata::Sight {
            blk_files: vec![fname.clone()],
            suggested_scope: scope.clone(),
            has_usersights_structure: false,
            vehicle_targets: vehicle_targets.clone(),
            missing_match_exp_class: blk.missing_match_exp_class,
        },
        content_fingerprint: fp.clone(),
        existing_matches: Vec::new(),
    };
    let existing_matches = detect_variant_matches(&probe_variant, Some(&display_name), library);
    let is_duplicate = has_strong_duplicate(&existing_matches);

    let mut warnings = Vec::new();
    if blk.is_stock_template {
        warnings.push(AdoptWarning::TemplateSightFile);
    }
    if scope == SightScope::AllTanks && blk.missing_match_exp_class {
        warnings.push(AdoptWarning::SightMissingMatchExpClass {
            blk_files: vec![fname.clone()],
        });
    }

    AdoptCandidate {
        id: format!("adopt-sight-{seq}"),
        kind: ModKind::Sight,
        display_name,
        source_path: blk.full_path.clone(),
        extra_source_paths: vec![blk.full_path],
        byte_size: blk.byte_size,
        file_count: 1,
        selected_by_default: !is_duplicate && !blk.is_stock_template,
        metadata: AdoptCandidateMetadata::Sight {
            blk_files: vec![fname],
            scope,
            has_usersights_structure: false,
            vehicle_targets,
            source_sights_root: sights_root.to_path_buf(),
            is_aggregated_pack: false,
        },
        warnings,
        existing_matches,
        content_fingerprint: fp,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_structured_sight_candidate(
    seq: usize,
    display_name: String,
    source_path: PathBuf,
    vehicle_targets: Vec<String>,
    mut blks: Vec<ScannedSightBlk>,
    sights_root: &Path,
    is_aggregated_pack: bool,
    library: &ModLibrary,
) -> AdoptCandidate {
    blks.sort_by_key(|a| a.rel_path.to_ascii_lowercase());
    let blk_files: Vec<String> = blks.iter().map(|b| b.rel_path.clone()).collect();
    let extra_paths: Vec<PathBuf> = blks.iter().map(|b| b.full_path.clone()).collect();
    let byte_size: u64 = blks.iter().map(|b| b.byte_size).sum();
    let file_count = blks.len();

    let manifest: Vec<(String, u64, &Path)> = blks
        .iter()
        .map(|b| {
            (
                b.rel_path.to_ascii_lowercase(),
                b.byte_size,
                b.full_path.as_path(),
            )
        })
        .collect();
    let fp = Some(hash_manifest_entries(manifest));

    let non_all_tanks: Vec<String> = vehicle_targets
        .iter()
        .filter(|t| !t.eq_ignore_ascii_case("all_tanks"))
        .cloned()
        .collect();
    let scope = if non_all_tanks.is_empty() {
        SightScope::AllTanks
    } else {
        SightScope::Vehicles(non_all_tanks)
    };

    let probe_variant = ImportVariant {
        id: format!("adopt-sight-{seq}"),
        label: display_name.clone(),
        kind: ModKind::Sight,
        relative_root: PathBuf::new(),
        byte_size,
        file_count,
        selected_by_default: true,
        metadata: VariantMetadata::Sight {
            blk_files: blk_files.clone(),
            suggested_scope: scope.clone(),
            has_usersights_structure: true,
            vehicle_targets: vehicle_targets.clone(),
            missing_match_exp_class: false,
        },
        content_fingerprint: fp.clone(),
        existing_matches: Vec::new(),
    };
    let existing_matches = detect_variant_matches(&probe_variant, Some(&display_name), library);
    let is_duplicate = has_strong_duplicate(&existing_matches);

    let all_stock_templates = !blks.is_empty() && blks.iter().all(|b| b.is_stock_template);
    let mut warnings = Vec::new();
    if all_stock_templates {
        warnings.push(AdoptWarning::TemplateSightFile);
    }

    AdoptCandidate {
        id: format!("adopt-sight-{seq}"),
        kind: ModKind::Sight,
        display_name,
        source_path,
        extra_source_paths: extra_paths,
        byte_size,
        file_count,
        selected_by_default: !is_duplicate && !all_stock_templates,
        metadata: AdoptCandidateMetadata::Sight {
            blk_files,
            scope,
            has_usersights_structure: true,
            vehicle_targets,
            source_sights_root: sights_root.to_path_buf(),
            is_aggregated_pack,
        },
        warnings,
        existing_matches,
        content_fingerprint: fp,
    }
}

fn derive_sights_pack_name(sights_dir: &Path) -> String {
    // Check for `.../Saves/<UID>/production/UserSights`.
    let comps: Vec<String> = sights_dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    for win in comps.windows(4) {
        if win[0].eq_ignore_ascii_case("saves")
            && win[2].eq_ignore_ascii_case("production")
            && win[3].eq_ignore_ascii_case("usersights")
            && !win[1].is_empty()
        {
            return format!("UserSights Pack ({})", win[1]);
        }
    }
    "UserSights Pack".to_owned()
}

// ============================================================================
// Surface 4: Missions (`<WT_ROOT>/UserMissions/`)
// ============================================================================

fn scan_missions_surface(
    game_paths: &GamePaths,
    library: &ModLibrary,
    ledger: &DeploymentLedger,
    ledger_matches_game: bool,
    report: &mut LocalScanReport,
) -> Result<(), ModsError> {
    let missions_dir = game_paths.user_missions_dir();
    if !missions_dir.is_dir() {
        return Ok(());
    }

    let managed_keys: HashSet<String> = if ledger_matches_game {
        ledger
            .entries_for_surface(ManagedSurface::UserMissions)
            .map(|e| normalize_ledger_key(&e.relative_path))
            .collect()
    } else {
        HashSet::new()
    };
    let managed_roots: HashSet<String> = managed_keys
        .iter()
        .filter_map(|key| key.strip_prefix("usermissions/"))
        .filter_map(|rest| rest.split('/').next())
        .map(str::to_owned)
        .collect();

    let mut entries: Vec<PathBuf> = fs::read_dir(&missions_dir)
        .map_err(|e| ModsError::io(&missions_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    // Collect unmanaged top-level CSVs (`usr_*.csv` etc.) for companion binding to loose `.blk`s.
    let mut loose_csvs: Vec<(String, PathBuf, u64)> = Vec::new();
    for entry in &entries {
        if !entry.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.to_ascii_lowercase().ends_with(".csv") {
            continue;
        }
        let rel = PathBuf::from("UserMissions").join(name);
        if managed_keys.contains(&normalize_ledger_key(&rel)) {
            continue;
        }
        let size = fs::metadata(entry).map(|m| m.len()).unwrap_or(0);
        loose_csvs.push((name.to_owned(), entry.clone(), size));
    }

    let mut seq = 0usize;
    for entry in entries {
        let Some(name) = entry
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned)
        else {
            continue;
        };
        let rel = PathBuf::from("UserMissions").join(&name);
        if managed_keys.contains(&normalize_ledger_key(&rel))
            || managed_roots.contains(&name.to_ascii_lowercase())
        {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Mission,
                path: entry,
                reason: AdoptSkipReason::ManagedByLedger,
                detail: None,
            });
            continue;
        }

        if entry.is_file() {
            if !name.to_ascii_lowercase().ends_with(".blk") {
                continue;
            }
            let Ok(bytes) = fs::read(&entry) else {
                continue;
            };
            if !matches!(classify_blk_bytes(&bytes, Some(&name)), BlkKind::Mission(_)) {
                report.skipped.push(AdoptSkippedItem {
                    kind: ModKind::Mission,
                    path: entry,
                    reason: AdoptSkipReason::InvalidOrUnrecognized,
                    detail: Some("not a valid BlkKind::Mission".to_owned()),
                });
                continue;
            }

            let stem = entry
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&name)
                .to_owned();
            let stem_lower = stem.to_ascii_lowercase();

            // Automatically bind companion `usr_<stem>.csv` / `<stem>.csv` / `usr_<stem>_*.csv`.
            let mut companion_csvs = Vec::new();
            let mut extra_paths = Vec::new();
            let mut byte_size = bytes.len() as u64;
            let mut manifest: Vec<(String, u64, &Path)> =
                vec![(name.to_ascii_lowercase(), byte_size, entry.as_path())];

            for (csv_name, csv_path, csv_size) in &loose_csvs {
                let csv_lower = csv_name.to_ascii_lowercase();
                let is_match = csv_lower == format!("usr_{stem_lower}.csv")
                    || csv_lower == format!("{stem_lower}.csv")
                    || csv_lower.starts_with(&format!("usr_{stem_lower}_"));
                if is_match {
                    companion_csvs.push(csv_name.clone());
                    extra_paths.push(csv_path.clone());
                    byte_size = byte_size.saturating_add(*csv_size);
                    manifest.push((csv_lower, *csv_size, csv_path.as_path()));
                }
            }

            let fp = Some(hash_manifest_entries(manifest));
            let file_count = 1 + companion_csvs.len();
            let probe_variant = ImportVariant {
                id: format!("adopt-mission-{seq}"),
                label: stem.clone(),
                kind: ModKind::Mission,
                relative_root: PathBuf::new(),
                byte_size,
                file_count,
                selected_by_default: true,
                metadata: VariantMetadata::Mission {
                    mission_blks: vec![name.to_owned()],
                    has_loc_csv: !companion_csvs.is_empty(),
                    has_custom_content: false,
                    file_count,
                },
                content_fingerprint: fp.clone(),
                existing_matches: Vec::new(),
            };
            let existing_matches = detect_variant_matches(&probe_variant, Some(&stem), library);
            let is_duplicate = has_strong_duplicate(&existing_matches);

            report.candidates.push(AdoptCandidate {
                id: format!("adopt-mission-{seq}"),
                kind: ModKind::Mission,
                display_name: stem,
                source_path: entry,
                extra_source_paths: extra_paths,
                byte_size,
                file_count,
                selected_by_default: !is_duplicate,
                metadata: AdoptCandidateMetadata::Mission {
                    mission_blks: vec![name.to_owned()],
                    companion_csvs,
                    has_custom_content: false,
                },
                warnings: Vec::new(),
                existing_matches,
                content_fingerprint: fp,
            });
            seq += 1;
        } else if entry.is_dir() {
            let mut all_files = Vec::new();
            collect_files_recursive_follow_none(&entry, &mut all_files);
            all_files.sort();
            if all_files.is_empty() {
                report.skipped.push(AdoptSkippedItem {
                    kind: ModKind::Mission,
                    path: entry,
                    reason: AdoptSkipReason::EmptyDirectory,
                    detail: None,
                });
                continue;
            }

            let mut mission_blks = Vec::new();
            let mut companion_csvs = Vec::new();
            let mut has_custom_content = false;
            let mut byte_size = 0u64;

            for file in &all_files {
                let Ok(meta) = fs::metadata(file) else {
                    continue;
                };
                byte_size = byte_size.saturating_add(meta.len());
                let Ok(rel_sub) = file.strip_prefix(&entry) else {
                    continue;
                };
                let rel_fwd = path_to_forward_slashes(rel_sub);
                let lower = rel_fwd.to_ascii_lowercase();
                if lower.starts_with("content/") {
                    has_custom_content = true;
                }
                if lower.ends_with(".blk") {
                    if let Ok(bytes) = fs::read(file)
                        && matches!(
                            classify_blk_bytes(&bytes, Some(&rel_fwd)),
                            BlkKind::Mission(_)
                        )
                    {
                        mission_blks.push(rel_fwd);
                    }
                } else if lower.ends_with(".csv") {
                    companion_csvs.push(rel_fwd);
                }
            }

            if mission_blks.is_empty() {
                report.skipped.push(AdoptSkippedItem {
                    kind: ModKind::Mission,
                    path: entry,
                    reason: AdoptSkipReason::InvalidOrUnrecognized,
                    detail: Some("no valid BlkKind::Mission .blk found".to_owned()),
                });
                continue;
            }

            mission_blks.sort_by_key(|s| s.to_ascii_lowercase());
            companion_csvs.sort_by_key(|s| s.to_ascii_lowercase());
            let file_count = all_files.len();
            let fp = compute_dir_fingerprint(&entry, ModKind::Mission);

            let probe_variant = ImportVariant {
                id: format!("adopt-mission-{seq}"),
                label: name.to_owned(),
                kind: ModKind::Mission,
                relative_root: PathBuf::new(),
                byte_size,
                file_count,
                selected_by_default: true,
                metadata: VariantMetadata::Mission {
                    mission_blks: mission_blks.clone(),
                    has_loc_csv: !companion_csvs.is_empty(),
                    has_custom_content,
                    file_count,
                },
                content_fingerprint: fp.clone(),
                existing_matches: Vec::new(),
            };
            let existing_matches = detect_variant_matches(&probe_variant, Some(&name), library);
            let is_duplicate = has_strong_duplicate(&existing_matches);

            report.candidates.push(AdoptCandidate {
                id: format!("adopt-mission-{seq}"),
                kind: ModKind::Mission,
                display_name: name.to_owned(),
                source_path: entry,
                extra_source_paths: Vec::new(),
                byte_size,
                file_count,
                selected_by_default: !is_duplicate,
                metadata: AdoptCandidateMetadata::Mission {
                    mission_blks,
                    companion_csvs,
                    has_custom_content,
                },
                warnings: Vec::new(),
                existing_matches,
                content_fingerprint: fp,
            });
            seq += 1;
        }
    }

    Ok(())
}

// ============================================================================
// Surface 5: Hangars (`<WT_ROOT>/*.blk` + `config.blk` `hangarBlk`)
// ============================================================================

fn scan_hangars_surface(
    game_paths: &GamePaths,
    library: &ModLibrary,
    ledger: &DeploymentLedger,
    ledger_matches_game: bool,
    report: &mut LocalScanReport,
) -> Result<(), ModsError> {
    let root = game_paths.root();
    if !root.is_dir() {
        return Ok(());
    }

    // Read current `config.blk` `hangarBlk` if present.
    let active_hangar_blk = fs::read_to_string(game_paths.config_blk())
        .ok()
        .and_then(|text| read_config_switches(&text).ok())
        .and_then(|sw| sw.hangar_blk)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    report.active_hangar_blk = active_hangar_blk.clone();

    let active_hangar_fname_lower = active_hangar_blk.as_deref().map(|raw| {
        raw.rsplit(['/', '\\'])
            .next()
            .unwrap_or(raw)
            .to_ascii_lowercase()
    });

    let managed_hangar_keys: HashSet<String> = if ledger_matches_game {
        ledger
            .entries_for_surface(ManagedSurface::Hangar)
            .map(|e| normalize_ledger_key(&e.relative_path))
            .collect()
    } else {
        HashSet::new()
    };

    let mut entries: Vec<PathBuf> = fs::read_dir(root)
        .map_err(|e| ModsError::io(root, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("blk"))
        })
        .collect();
    entries.sort();

    let mut hangar_candidates: Vec<AdoptCandidate> = Vec::new();
    let mut seq = 0usize;

    for entry in entries {
        let Some(fname) = entry
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned)
        else {
            continue;
        };
        let fname_lower = fname.to_ascii_lowercase();

        if OFFICIAL_ROOT_BLK_FILES
            .iter()
            .any(|off| off.eq_ignore_ascii_case(&fname))
        {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Hangar,
                path: entry,
                reason: AdoptSkipReason::OfficialGameFile,
                detail: None,
            });
            continue;
        }

        if managed_hangar_keys.contains(&normalize_ledger_key(Path::new(&fname))) {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Hangar,
                path: entry,
                reason: AdoptSkipReason::ManagedByLedger,
                detail: None,
            });
            continue;
        }

        let Ok(bytes) = fs::read(&entry) else {
            continue;
        };
        let BlkKind::Hangar(info) = classify_blk_bytes(&bytes, Some(&fname)) else {
            continue;
        };

        let mut extra_paths = Vec::new();
        let mut mission_blk: Option<String> = None;
        let mut byte_size = bytes.len() as u64;
        let mut manifest: Vec<(String, u64, &Path)> =
            vec![(fname_lower.clone(), byte_size, entry.as_path())];

        // Bind sibling `hangarMission` `.blk` if present at `<WT_ROOT>` and not ledger-managed.
        if let Some(ref mission_ref) = info.hangar_mission {
            let mission_fname = mission_ref
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(mission_ref)
                .trim();
            if !mission_fname.is_empty()
                && !mission_fname.eq_ignore_ascii_case(&fname)
                && !managed_hangar_keys.contains(&normalize_ledger_key(Path::new(mission_fname)))
            {
                let mission_path = root.join(mission_fname);
                if mission_path.is_file() {
                    let m_size = fs::metadata(&mission_path).map(|m| m.len()).unwrap_or(0);
                    byte_size = byte_size.saturating_add(m_size);
                    mission_blk = Some(mission_fname.to_owned());
                    extra_paths.push(mission_path);
                }
            }
        }
        if let (Some(m_name), Some(m_path)) = (&mission_blk, extra_paths.first()) {
            let m_size = fs::metadata(m_path).map(|m| m.len()).unwrap_or(0);
            manifest.push((m_name.to_ascii_lowercase(), m_size, m_path.as_path()));
        }

        let fp = Some(hash_manifest_entries(manifest));
        let stem = entry
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&fname)
            .to_owned();
        let is_active_in_config = active_hangar_fname_lower
            .as_deref()
            .is_some_and(|act| act == fname_lower);
        let file_count = 1 + extra_paths.len();

        let probe_variant = ImportVariant {
            id: format!("adopt-hangar-{seq}"),
            label: stem.clone(),
            kind: ModKind::Hangar,
            relative_root: PathBuf::new(),
            byte_size,
            file_count,
            selected_by_default: true,
            metadata: VariantMetadata::Hangar {
                entry_blk: fname.to_owned(),
                mission_blk: mission_blk.clone(),
                has_custom_content: false,
                file_count,
            },
            content_fingerprint: fp.clone(),
            existing_matches: Vec::new(),
        };
        let existing_matches = detect_variant_matches(&probe_variant, Some(&stem), library);
        let is_duplicate = has_strong_duplicate(&existing_matches);

        hangar_candidates.push(AdoptCandidate {
            id: format!("adopt-hangar-{seq}"),
            kind: ModKind::Hangar,
            display_name: stem,
            source_path: entry,
            extra_source_paths: extra_paths,
            byte_size,
            file_count,
            selected_by_default: !is_duplicate,
            metadata: AdoptCandidateMetadata::Hangar {
                entry_blk: fname.to_owned(),
                mission_blk,
                is_active_in_config,
            },
            warnings: Vec::new(),
            existing_matches,
            content_fingerprint: fp,
        });
        seq += 1;
    }

    // Highlight active hangar first.
    hangar_candidates.sort_by(|a, b| {
        let a_active = matches!(
            a.metadata,
            AdoptCandidateMetadata::Hangar {
                is_active_in_config: true,
                ..
            }
        );
        let b_active = matches!(
            b.metadata,
            AdoptCandidateMetadata::Hangar {
                is_active_in_config: true,
                ..
            }
        );
        b_active.cmp(&a_active).then_with(|| {
            a.display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase())
        })
    });

    report.candidates.extend(hangar_candidates);
    Ok(())
}

// ============================================================================
// Surface 6: Localization (`<WT_ROOT>/lang/localization.blk`)
// ============================================================================

fn scan_localization_surface(
    game_paths: &GamePaths,
    ledger: &DeploymentLedger,
    ledger_matches_game: bool,
    report: &mut LocalScanReport,
) -> Result<(), ModsError> {
    let lang_dir = game_paths.lang_dir();
    let loc_blk_path = game_paths.localization_blk();
    if !loc_blk_path.is_file() {
        return Ok(());
    }

    let Ok(parsed) = LocalizationBlk::parse_file(&loc_blk_path) else {
        return Ok(());
    };

    let managed_blk_set: HashSet<String> = if ledger_matches_game {
        ledger
            .managed_blk_entries
            .iter()
            .map(|e| {
                e.trim()
                    .trim_start_matches("%lang/")
                    .replace('\\', "/")
                    .to_ascii_lowercase()
            })
            .collect()
    } else {
        HashSet::new()
    };

    let mut groups: BTreeMap<String, Vec<(String, PathBuf, u64)>> = BTreeMap::new();
    for raw_rel in parsed.custom_overlay_entries() {
        let clean_rel = raw_rel.trim().replace('\\', "/");
        if validate_lang_relative_entry(&clean_rel).is_err() {
            continue;
        }
        let lower = clean_rel.to_ascii_lowercase();
        if lower.starts_with("wt_wingman/") || managed_blk_set.contains(&lower) {
            report.skipped.push(AdoptSkippedItem {
                kind: ModKind::Localization,
                path: lang_dir.join(clean_rel.replace('/', std::path::MAIN_SEPARATOR_STR)),
                reason: AdoptSkipReason::ManagedByLedger,
                detail: None,
            });
            continue;
        }

        let resolved = lang_dir.join(clean_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !resolved.is_file() {
            continue;
        }
        let size = fs::metadata(&resolved).map(|m| m.len()).unwrap_or(0);
        let group_key = if let Some((dir, _)) = clean_rel.split_once('/') {
            dir.to_owned()
        } else {
            resolved
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&clean_rel)
                .to_owned()
        };
        groups
            .entry(group_key)
            .or_default()
            .push((clean_rel, resolved, size));
    }

    for (idx, (group_name, mut files)) in groups.into_iter().enumerate() {
        files.sort_by_key(|a| a.0.to_ascii_lowercase());
        let overlay_csv_rel_paths: Vec<String> = files.iter().map(|(r, _, _)| r.clone()).collect();
        let resolved_csv_paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let byte_size: u64 = files.iter().map(|(_, _, sz)| *sz).sum();
        let file_count = files.len();

        let group_dir = lang_dir.join(&group_name);
        let source_path = if group_dir.is_dir() {
            group_dir
        } else {
            loc_blk_path.clone()
        };

        report.candidates.push(AdoptCandidate {
            id: format!("adopt-loc-{idx}"),
            kind: ModKind::Localization,
            display_name: group_name,
            source_path,
            extra_source_paths: resolved_csv_paths.clone(),
            byte_size,
            file_count,
            selected_by_default: true,
            metadata: AdoptCandidateMetadata::Localization {
                localization_blk: loc_blk_path.clone(),
                overlay_csv_rel_paths,
                resolved_csv_paths,
            },
            warnings: Vec::new(),
            existing_matches: Vec::new(),
            content_fingerprint: None,
        });
    }

    Ok(())
}

// ============================================================================
// Stage 2 Commit Helpers
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn commit_skin_candidate(
    cand: &AdoptCandidate,
    effective_skin_dir: &Path,
    vehicle_ids: &[String],
    blk_files: &[String],
    missing_textures: &[String],
    data_paths: &DataPaths,
    previews_dir: &Path,
    library: &mut ModLibrary,
    imported_at: u64,
) -> Result<SkinRecord, ModsError> {
    let id = generate_unique_mod_id("skin", &cand.display_name, existing_skin_ids(library));
    let deploy_folder = unique_skin_deploy_folder_name(
        &cand.display_name,
        &existing_skin_deploy_folders(library),
        &id,
    );
    let dest_dir = data_paths.skins_dir().join(&id);
    let byte_size = copy_dir_recursive(effective_skin_dir, &dest_dir)?;

    let (preview_image, preview_dimensions) =
        extract_preview_from_dir(effective_skin_dir, previews_dir, ModKind::Skin, &id);
    let dds_summary = compute_skin_dds_summary(&dest_dir);

    let rec = SkinRecord {
        id,
        display_name: cand.display_name.clone(),
        stored_path: dest_dir,
        byte_size,
        imported_at,
        deploy_folder_name: Some(deploy_folder),
        vehicle_ids: vehicle_ids.to_vec(),
        blk_files: blk_files.to_vec(),
        missing_textures: missing_textures.to_vec(),
        preview_image,
        preview_dimensions,
        favorite: false,
        tags: Vec::new(),
        source_url: None,
        dds_summary,
    };
    library.upsert_skin(rec.clone());
    Ok(rec)
}

fn commit_sound_candidate(
    cand: &AdoptCandidate,
    bank_files: &[String],
    domain_tags: &[SoundDomainTag],
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    options: &AdoptCommitOptions,
    imported_at: u64,
) -> Result<SoundModRecord, ModsError> {
    let id = generate_unique_mod_id("sound", &cand.display_name, existing_sound_ids(library));
    let dest_dir = data_paths.sounds_dir().join(&id);
    fs::create_dir_all(&dest_dir).map_err(|e| ModsError::io(&dest_dir, e))?;

    let mut total_bytes = 0u64;
    for src in &cand.extra_source_paths {
        let Some(fname) = src.file_name() else {
            continue;
        };
        let dst = dest_dir.join(fname);
        let copied = fs::copy(src, &dst).map_err(|e| ModsError::io(&dst, e))?;
        total_bytes = total_bytes.saturating_add(copied);
    }

    let fmod_format_version = bank_files.iter().find_map(|name| {
        crate::sound::inspect_fmod_bank_header(&dest_dir.join(name))
            .and_then(|info| info.format_version)
    });
    let locales = crate::sound::classify_bank_locales(bank_files);
    let has_masterbank = crate::sound::has_masterbank(bank_files);

    let rec = SoundModRecord {
        id,
        display_name: cand.display_name.clone(),
        stored_path: dest_dir,
        byte_size: total_bytes,
        imported_at,
        bank_files: bank_files.to_vec(),
        domain_tags: domain_tags.to_vec(),
        verified_game_version: options.current_game_version.clone(),
        fmod_format_version,
        locales,
        has_masterbank,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: Vec::new(),
        source_url: None,
    };
    library.upsert_sound(rec.clone());
    Ok(rec)
}

#[allow(clippy::too_many_arguments)]
fn commit_sight_candidate(
    cand: &AdoptCandidate,
    blk_files: &[String],
    scope: &SightScope,
    has_usersights_structure: bool,
    source_sights_root: &Path,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    options: &AdoptCommitOptions,
    imported_at: u64,
) -> Result<SightRecord, ModsError> {
    let id = generate_unique_mod_id("sight", &cand.display_name, existing_sight_ids(library));
    let dest_dir = data_paths.sights_dir().join(&id);
    fs::create_dir_all(&dest_dir).map_err(|e| ModsError::io(&dest_dir, e))?;

    let mut total_bytes = 0u64;
    if has_usersights_structure {
        for src in &cand.extra_source_paths {
            let rel = src.strip_prefix(source_sights_root).map_err(|_| {
                ModsError::InvalidImport(format!(
                    "sight file {} outside root {}",
                    src.display(),
                    source_sights_root.display()
                ))
            })?;
            let dst = dest_dir.join(rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| ModsError::io(parent, e))?;
            }
            let copied = fs::copy(src, &dst).map_err(|e| ModsError::io(&dst, e))?;
            total_bytes = total_bytes.saturating_add(copied);
        }
    } else {
        for src in &cand.extra_source_paths {
            let Some(fname) = src.file_name() else {
                continue;
            };
            let dst = dest_dir.join(fname);
            let copied = fs::copy(src, &dst).map_err(|e| ModsError::io(&dst, e))?;
            total_bytes = total_bytes.saturating_add(copied);
        }
        if *scope == SightScope::AllTanks && options.auto_add_match_exp_class {
            let patched = patch_sight_dir_match_exp_class(&dest_dir)?;
            total_bytes = patched.total_bytes;
        }
    }

    let normalized_scope = if has_usersights_structure {
        scope.clone()
    } else {
        normalize_sight_scope(scope.clone())
    };

    let rec = SightRecord {
        id,
        display_name: cand.display_name.clone(),
        stored_path: dest_dir,
        byte_size: total_bytes,
        imported_at,
        blk_files: blk_files.to_vec(),
        scope: normalized_scope,
        has_usersights_structure,
        selected_targets: None,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: Vec::new(),
        source_url: None,
    };
    library.upsert_sight(rec.clone());
    Ok(rec)
}

#[allow(clippy::too_many_arguments)]
fn commit_mission_candidate(
    cand: &AdoptCandidate,
    mission_blks: &[String],
    companion_csvs: &[String],
    has_custom_content: bool,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    imported_at: u64,
) -> Result<MissionRecord, ModsError> {
    let id = generate_unique_mod_id("mission", &cand.display_name, existing_mission_ids(library));
    let dest_dir = data_paths.missions_dir().join(&id);
    fs::create_dir_all(&dest_dir).map_err(|e| ModsError::io(&dest_dir, e))?;

    let (byte_size, file_count) = if cand.source_path.is_dir() {
        let bytes = copy_dir_recursive(&cand.source_path, &dest_dir)?;
        (bytes, cand.file_count)
    } else {
        let mut total = 0u64;
        let mut count = 0usize;
        if let Some(fname) = cand.source_path.file_name() {
            let dst = dest_dir.join(fname);
            total = total.saturating_add(
                fs::copy(&cand.source_path, &dst).map_err(|e| ModsError::io(&dst, e))?,
            );
            count += 1;
        }
        for companion in &cand.extra_source_paths {
            if let Some(fname) = companion.file_name() {
                let dst = dest_dir.join(fname);
                total = total
                    .saturating_add(fs::copy(companion, &dst).map_err(|e| ModsError::io(&dst, e))?);
                count += 1;
            }
        }
        (total, count)
    };

    let rec = MissionRecord {
        id,
        display_name: cand.display_name.clone(),
        stored_path: dest_dir,
        byte_size,
        imported_at,
        mission_blks: mission_blks.to_vec(),
        has_loc_csv: !companion_csvs.is_empty(),
        has_custom_content,
        file_count,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: Vec::new(),
        source_url: None,
    };
    library.upsert_mission(rec.clone());
    Ok(rec)
}

fn commit_hangar_candidate(
    cand: &AdoptCandidate,
    entry_blk: &str,
    mission_blk: Option<&str>,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    imported_at: u64,
) -> Result<HangarRecord, ModsError> {
    let id = generate_unique_mod_id("hangar", &cand.display_name, existing_hangar_ids(library));
    let dest_dir = data_paths.hangars_dir().join(&id);
    fs::create_dir_all(&dest_dir).map_err(|e| ModsError::io(&dest_dir, e))?;

    let mut total = 0u64;
    let mut count = 0usize;
    let entry_dst = dest_dir.join(entry_blk);
    total = total.saturating_add(
        fs::copy(&cand.source_path, &entry_dst).map_err(|e| ModsError::io(&entry_dst, e))?,
    );
    count += 1;

    for extra in &cand.extra_source_paths {
        if let Some(fname) = extra.file_name() {
            let dst = dest_dir.join(fname);
            total =
                total.saturating_add(fs::copy(extra, &dst).map_err(|e| ModsError::io(&dst, e))?);
            count += 1;
        }
    }

    let rec = HangarRecord {
        id,
        display_name: cand.display_name.clone(),
        stored_path: dest_dir,
        byte_size: total,
        imported_at,
        entry_blk: entry_blk.to_owned(),
        mission_blk: mission_blk.map(str::to_owned),
        has_custom_content: false,
        file_count: count,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: Vec::new(),
        source_url: None,
    };
    library.upsert_hangar(rec.clone());
    Ok(rec)
}

// ============================================================================
// Shared Utility Helpers
// ============================================================================

fn has_strong_duplicate(matches: &[ExistingModMatch]) -> bool {
    matches.iter().any(|m| {
        matches!(
            m.reason,
            DuplicateMatchReason::IdenticalContent
                | DuplicateMatchReason::SameDisplayName
                | DuplicateMatchReason::SameDeployFolder
        )
    })
}

fn sound_domain_display_label(tag: &SoundDomainTag) -> String {
    match tag {
        SoundDomainTag::Crew => "Crew Voices".to_owned(),
        SoundDomainTag::Radio => "Radio".to_owned(),
        SoundDomainTag::Vws => "VWS".to_owned(),
        SoundDomainTag::Weapons => "Weapons".to_owned(),
        SoundDomainTag::Engines => "Engines".to_owned(),
        SoundDomainTag::Effects => "Effects".to_owned(),
        SoundDomainTag::Ui => "UI".to_owned(),
        SoundDomainTag::Music => "Music".to_owned(),
        SoundDomainTag::Ambient => "Ambient".to_owned(),
        SoundDomainTag::Other(s) => s.clone(),
    }
}

fn unique_display_name(
    base: &str,
    existing_lower: &HashSet<String>,
    used_lower: &mut HashSet<String>,
) -> String {
    let base_lower = base.to_ascii_lowercase();
    if !existing_lower.contains(&base_lower) && !used_lower.contains(&base_lower) {
        used_lower.insert(base_lower);
        return base.to_owned();
    }
    for n in 2u32.. {
        let candidate = format!("{base} ({n})");
        let lower = candidate.to_ascii_lowercase();
        if !existing_lower.contains(&lower) && !used_lower.contains(&lower) {
            used_lower.insert(lower);
            return candidate;
        }
    }
    unreachable!()
}

fn paths_equal_normalized(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let norm = |p: &Path| -> String {
        let resolved = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = resolved.to_string_lossy().replace('\\', "/");
        let trimmed = s.strip_prefix("//?/").unwrap_or(&s).trim_end_matches('/');
        if cfg!(windows) {
            trimmed.to_ascii_lowercase()
        } else {
            trimmed.to_owned()
        }
    };
    norm(a) == norm(b)
}

fn dedup_existing_dirs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        if !out
            .iter()
            .any(|existing| paths_equal_normalized(existing, dir))
        {
            out.push(dir.clone());
        }
    }
    out
}

fn collect_files_recursive_follow_none(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            collect_files_recursive_follow_none(&path, out);
        } else if meta.is_file() {
            out.push(path);
        }
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<u64, ModsError> {
    fs::create_dir_all(dst).map_err(|e| ModsError::io(dst, e))?;
    let mut total_bytes = 0u64;
    let mut entries: Vec<PathBuf> = fs::read_dir(src)
        .map_err(|e| ModsError::io(src, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for entry in entries {
        let Some(name) = entry.file_name() else {
            continue;
        };
        let target = dst.join(name);
        let meta = fs::symlink_metadata(&entry).map_err(|e| ModsError::io(&entry, e))?;
        if meta.is_dir() {
            total_bytes = total_bytes.saturating_add(copy_dir_recursive(&entry, &target)?);
        } else if meta.is_file() {
            let copied = fs::copy(&entry, &target).map_err(|e| ModsError::io(&target, e))?;
            total_bytes = total_bytes.saturating_add(copied);
        }
    }
    Ok(total_bytes)
}

fn extract_preview_from_dir(
    dir: &Path,
    previews_dir: &Path,
    kind: ModKind,
    mod_id: &str,
) -> (Option<String>, Option<[u32; 2]>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return (None, None);
    };
    let mut imgs: Vec<PathBuf> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    let lower = e.to_ascii_lowercase();
                    matches!(lower.as_str(), "png" | "jpg" | "jpeg" | "webp")
                })
        })
        .collect();
    imgs.sort();
    for img in imgs {
        if let Ok(meta) = fs::metadata(&img)
            && meta.len() > 0
            && meta.len() <= MAX_PREVIEW_INPUT_BYTES as u64
            && let Ok(bytes) = fs::read(&img)
            && let Ok(saved) = save_preview_from_bytes(previews_dir, kind, mod_id, &bytes)
        {
            return (Some(saved.rel_path), Some(saved.dimensions));
        }
    }
    (None, None)
}

fn path_to_forward_slashes(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}
