use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{
    BlkKind, HangarBlkInfo, MissionBlkInfo, SightBlkInfo, SightGeometry, SkinBlkInfo,
    classify_blk_bytes, parse_sight_geometry_from_bytes,
};
pub use wingman_config::ModKind;
use wingman_config::{LocParadigm, ModLibrary, SightScope, SoundDomainTag};
use wingman_loc::{DetectedLocPack, LocError, inspect_loc_directory};

use crate::archive::{
    ArchiveFormat, ExtractBudget, ExtractedFile, ExtractedSource, extract_source_in_dir,
};
use crate::error::ModsError;
use crate::preview::MAX_SNIFF_PREVIEW_BYTES;
use crate::skin::sanitize_deploy_folder_name;
use crate::sound::{classify_bank_domains, is_valid_fmod_bank_header};

/// Reason why a source was rejected by security or safety checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum RejectedReason {
    /// Archive or folder contained ONLY executable/script files (e.g. `#9211`).
    ExecutableOnly { executables: Vec<String> },
    /// Archive or folder contained no files at all.
    EmptyArchive,
}

/// Recognized War Thunder content kind that WT-Wingman intentionally does not manage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsupportedKind {
    /// Custom hangar (`#3133`, `#9069`).
    Hangar,
    /// Custom user mission or test-drive mission (`#7190`, `#677`).
    MissionOrTestDrive,
}

/// Reason why a recognized mod package is incomplete and cannot be imported as-is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum IncompleteReason {
    /// Texture files (`.dds` / `.tga`) were found with NO skin `.blk` manifest (e.g. `#9753`).
    SkinMissingBlk { texture_files: Vec<String> },
}

/// Non-fatal diagnostic warning surfaced during sniffing or importing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SniffWarning {
    /// Dangerous executables were stripped and NEVER extracted (e.g. `#7706` `点我安装.exe`).
    StrippedExecutables { files: Vec<String> },
    /// One or more textures referenced by a skin `.blk` are missing from the package.
    MissingSkinTextures {
        variant_id: String,
        missing: Vec<String>,
    },
    /// Bare sight `.blk` files do not contain a populated `matchExpClass { ... }` block;
    /// deploying to `all_tanks` may require choosing a specific vehicle scope.
    SightMissingMatchExpClass { blk_files: Vec<String> },
    /// Modular localization package contained extra CSVs not listed in `localization.blk`
    /// (e.g. `#8730` `cnmod_armour_class.csv`).
    UnreferencedLocCsvs { files: Vec<String> },
    /// A single-level nested archive was unwrapped automatically (e.g. `#9603`).
    UnwrappedNestedArchive { inner_archive: String },
    /// One or more textures referenced by a skin `.blk` exist with a mismatched extension
    /// (`.tga` vs `.dds`).
    SkinTextureExtensionMismatch {
        variant_id: String,
        mismatched: Vec<(String, String)>,
    },
    /// One or more binary (compiled) `.blk` files were encountered and skipped from text parsing.
    BinaryBlkSkipped { files: Vec<String> },
    /// One or more `.bank` files failed FMOD header validation (empty or unrecognized signature).
    InvalidBankFiles { files: Vec<String> },
}

/// Real file-derived metadata for an [`ImportVariant`]. Never contains fabricated fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VariantMetadata {
    Skin {
        vehicle_ids: Vec<String>,
        blk_files: Vec<String>,
        texture_files: Vec<String>,
        missing_textures: Vec<String>,
        preview_image: Option<String>,
    },
    Sound {
        bank_files: Vec<String>,
        domain_tags: Vec<SoundDomainTag>,
        preview_image: Option<String>,
    },
    Sight {
        blk_files: Vec<String>,
        suggested_scope: SightScope,
        has_usersights_structure: bool,
        vehicle_targets: Vec<String>,
        missing_match_exp_class: bool,
    },
    Localization {
        paradigm: LocParadigm,
        target_csv_files: Vec<String>,
        entry_count: usize,
        modular_blk_files: Vec<String>,
        pack_json_name: Option<String>,
        pack_json_kind: Option<String>,
        pack_json_author: Option<String>,
        selected_csv_rel_path: Option<String>,
    },
    Hangar {
        entry_blk: String,
        mission_blk: Option<String>,
        has_custom_content: bool,
        file_count: usize,
    },
    Mission {
        mission_blks: Vec<String>,
        has_loc_csv: bool,
        has_custom_content: bool,
        file_count: usize,
    },
}

/// Selectable unit discovered inside a mod package (single mod, multi-vehicle skin pack entry,
/// multi-version sound variant, or Paradigm C CSV variant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportVariant {
    /// Deterministic identifier within this sniff result.
    pub id: String,
    /// Human-readable label derived strictly from real directory/file/`pack.json` names.
    pub label: String,
    /// Mod category.
    pub kind: ModKind,
    /// Relative path inside the extracted source holding this variant's files (empty = root).
    pub relative_root: PathBuf,
    /// Total byte size of files belonging to this variant.
    pub byte_size: u64,
    /// Total number of files belonging to this variant.
    pub file_count: usize,
    /// Whether this variant should be pre-selected in an import confirmation UI.
    pub selected_by_default: bool,
    /// Real file-derived metadata for this variant.
    pub metadata: VariantMetadata,
    /// Lightweight deterministic content fingerprint derived from the variant's file manifest
    /// and sampled header bytes, used to distinguish identical re-imports from updated versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_fingerprint: Option<String>,
    /// Existing library mods matching this specific variant (populated by [`detect_existing_matches`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub existing_matches: Vec<ExistingModMatch>,
}

/// Top-level classification outcome produced by the content-based sniffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SniffOutcome {
    /// Ready to import one or more variants.
    Ready {
        kind: ModKind,
        variants: Vec<ImportVariant>,
        /// `true` when variants are mutually exclusive choices (e.g. `#7790` sound versions or
        /// `#8640` Paradigm C CSVs); `false` when multiple variants can be imported together
        /// (e.g. `#8539` 5-vehicle skin pack).
        mutually_exclusive: bool,
    },
    /// Recognized mod category, but missing required files (e.g. `#9753` skin missing `.blk`).
    Incomplete(IncompleteReason),
    /// Recognized War Thunder content outside WT-Wingman's scope (Hangar / Mission / TestDrive).
    Unsupported {
        kind: UnsupportedKind,
        detail: String,
    },
    /// Explicitly rejected for security or emptiness (e.g. `#9211` executable-only).
    Rejected(RejectedReason),
    /// No recognizable War Thunder mod payload was found.
    Unrecognized,
}

/// Reason an existing managed mod matched a newly sniffed package as a likely duplicate or update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum DuplicateMatchReason {
    /// Manifest and sampled file bytes match an existing managed mod identically.
    IdenticalContent,
    /// Normalized display name matches an existing mod of the same category.
    SameDisplayName,
    /// Skin deploy folder name matches an existing managed skin.
    SameDeployFolder,
    /// Skin shares at least one vehicle ID and has a similar name.
    SameVehicleAndSimilarName,
    /// Hangar shares the same root `entry_blk` filename.
    SameHangarEntryBlk,
    /// Sound mod shares a substantial overlap (`>= 50%`) of `.bank` filenames.
    HighBankOverlap {
        shared_banks: usize,
        total_incoming_banks: usize,
    },
    /// Mission package shares one or more mission `.blk` filenames.
    SameMissionBlk,
    /// Sight package shares one or more `.blk` filenames.
    SameSightBlk,
}

/// Existing library mod that appears to match a newly sniffed package (candidate for in-place
/// update / replacement).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingModMatch {
    /// Existing mod ID in [`ModLibrary`].
    pub mod_id: String,
    /// Current display name of the existing mod.
    pub display_name: String,
    /// Primary reason this existing mod matched.
    pub reason: DuplicateMatchReason,
}

/// Complete structured inspection result for an archive, folder, or single file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SniffResult {
    pub source_path: PathBuf,
    pub display_name: String,
    pub format: ArchiveFormat,
    pub outcome: SniffOutcome,
    pub warnings: Vec<SniffWarning>,
    pub total_files: usize,
    pub total_bytes: u64,
    /// Optional bundled preview image bytes extracted during sniffing (capped at 16 MiB) for
    /// instant pre-import UI display and auto-saving into `<data_root>/previews/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_bytes: Option<Vec<u8>>,
    /// Optional parsed sight reticle geometry (for [`ModKind::Sight`] packages) enabling live
    /// Canvas reticle preview in the import confirmation UI before committing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_sight_geometry: Option<SightGeometry>,
    /// Existing mods in the library that match this package (populated by `WingmanCore::sniff_path`
    /// or [`detect_existing_matches`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub existing_matches: Vec<ExistingModMatch>,
}

/// Alias matching planning/UI terminology for a sniffed import plan.
pub type ImportPlan = SniffResult;

/// Inspects any supported archive (`.zip`, `.rar`, `.7z`), raw directory, or single file
/// (`.blk`, `.csv`, `.bank`) using default security budgets.
pub fn sniff_path(path: &Path) -> Result<SniffResult, ModsError> {
    sniff_path_with_budget(path, ExtractBudget::default())
}

/// Inspects `path` enforcing a custom [`ExtractBudget`].
pub fn sniff_path_with_budget(
    path: &Path,
    budget: ExtractBudget,
) -> Result<SniffResult, ModsError> {
    let (_, sniffed) = sniff_path_staged(path, None, budget)?;
    Ok(sniffed)
}

/// Extracts `path` (optionally inside `staging_parent` so extracted files live on the same volume
/// as the managed library) and runs content-based sniffing, returning both the live
/// [`ExtractedSource`] handle and its [`SniffResult`].
///
/// Callers can keep [`ExtractedSource`] alive across import confirmation or localization diff
/// preview and pass it directly into [`crate::import_from_extracted`] or
/// [`crate::extract_loc_pack_for_diff_from_extracted`] to eliminate double archive extraction.
pub fn sniff_path_staged(
    path: &Path,
    staging_parent: Option<&Path>,
    budget: ExtractBudget,
) -> Result<(ExtractedSource, SniffResult), ModsError> {
    let extracted = extract_source_in_dir(path, staging_parent, budget)?;
    let sniffed = sniff_extracted(&extracted);
    Ok((extracted, sniffed))
}

/// Runs content-based disambiguation on an already extracted [`ExtractedSource`] and also returns
/// the cached [`DetectedLocPack`] if a localization directory was inspected, avoiding redundant
/// CSV re-parsing in subsequent diff or import calls.
pub fn sniff_extracted_with_loc_cache(
    extracted: &ExtractedSource,
) -> (SniffResult, Option<DetectedLocPack>) {
    let sniffed = sniff_extracted(extracted);
    let cached_loc = extracted.cached_loc_pack().cloned();
    (sniffed, cached_loc)
}

/// Runs content-based disambiguation on an already extracted [`ExtractedSource`].
pub fn sniff_extracted(extracted: &ExtractedSource) -> SniffResult {
    let display_name = derive_source_display_name(&extracted.source_path);
    let mut warnings = Vec::new();

    if !extracted.unwrapped_nested_archives.is_empty() {
        for inner in &extracted.unwrapped_nested_archives {
            warnings.push(SniffWarning::UnwrappedNestedArchive {
                inner_archive: inner.clone(),
            });
        }
    } else if let Some(inner) = &extracted.unwrapped_nested_archive {
        warnings.push(SniffWarning::UnwrappedNestedArchive {
            inner_archive: inner.clone(),
        });
    }
    if !extracted.stripped_executables.is_empty() {
        warnings.push(SniffWarning::StrippedExecutables {
            files: extracted.stripped_executables.clone(),
        });
    }

    let total_files = extracted.files.len();
    let total_bytes = extracted.total_bytes();

    // Priority 1: Pure executables (zero safe payload files, >=1 stripped executable) -> Rejected
    if extracted.files.is_empty() {
        let outcome = if !extracted.stripped_executables.is_empty() {
            SniffOutcome::Rejected(RejectedReason::ExecutableOnly {
                executables: extracted.stripped_executables.clone(),
            })
        } else {
            SniffOutcome::Rejected(RejectedReason::EmptyArchive)
        };
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome,
            warnings,
            total_files,
            total_bytes,
            preview_bytes: None,
            preview_sight_geometry: None,
            existing_matches: Vec::new(),
        };
    }

    // Collect key file groups once.
    let mut blk_files: Vec<&ExtractedFile> = Vec::new();
    let mut bank_files: Vec<&ExtractedFile> = Vec::new();
    let mut texture_files: Vec<&ExtractedFile> = Vec::new();
    let mut csv_files: Vec<&ExtractedFile> = Vec::new();
    let mut has_localization_blk = false;

    for f in &extracted.files {
        let lower = f.relative_path.to_ascii_lowercase();
        let fname = lower.rsplit('/').next().unwrap_or(&lower);
        if lower.ends_with(".blk") {
            if fname == "localization.blk" {
                has_localization_blk = true;
            }
            blk_files.push(f);
        } else if lower.ends_with(".bank") {
            bank_files.push(f);
        } else if lower.ends_with(".dds") || lower.ends_with(".tga") {
            texture_files.push(f);
        } else if lower.ends_with(".csv") {
            csv_files.push(f);
        }
    }

    // Classify `.blk` files per directory bucket so large packs never truncate distinct folders.
    let classified_blks = classify_blks_smart(&blk_files);

    // Surface binary (compiled) `.blk` files cleanly instead of silently ignoring them.
    let binary_blks: Vec<String> = classified_blks
        .iter()
        .filter(|(_, k)| matches!(k, BlkKind::Binary(_)))
        .map(|(f, _)| f.relative_path.clone())
        .collect();
    if !binary_blks.is_empty() {
        warnings.push(SniffWarning::BinaryBlkSkipped { files: binary_blks });
    }

    // Collect variants across ALL 6 categories so mixed-kind bundles (e.g. Skin + Sound + Loc)
    // emit selectable variants for every detected category rather than dropping lower-priority ones.
    let mut all_variants: Vec<ImportVariant> = Vec::new();
    let mut single_kind_mutually_exclusive = false;
    let mut detected_kinds: BTreeSet<ModKind> = BTreeSet::new();
    let mut preview_bytes: Option<Vec<u8>> = None;
    let mut preview_sight_geometry: Option<SightGeometry> = None;
    let mut final_display_name = display_name.clone();

    // 1. Hangars (`BlkKind::Hangar`)
    let hangar_blks: Vec<(&ExtractedFile, &HangarBlkInfo)> = classified_blks
        .iter()
        .filter_map(|(f, k)| match k {
            BlkKind::Hangar(info) => Some((*f, info)),
            _ => None,
        })
        .collect();

    let mut claimed_hangar_mission_paths: BTreeSet<String> = BTreeSet::new();
    if !hangar_blks.is_empty() {
        let (hangar_variants, hangar_exclusive, claimed_missions) = build_hangar_variants(
            &display_name,
            &hangar_blks,
            &classified_blks,
            &extracted.files,
        );
        claimed_hangar_mission_paths.extend(claimed_missions);
        if !hangar_variants.is_empty() {
            detected_kinds.insert(ModKind::Hangar);
            if hangar_exclusive {
                single_kind_mutually_exclusive = true;
            }
            if preview_bytes.is_none() {
                preview_bytes =
                    read_bundled_preview_bytes(&extracted.files, None, true, &BTreeSet::new());
            }
            all_variants.extend(hangar_variants);
        }
    }

    // 2. Missions / TestDrives (`BlkKind::Mission`, excluding sibling mission BLKs already claimed
    // by a Hangar entry).
    let mission_blks: Vec<(&ExtractedFile, &MissionBlkInfo)> = classified_blks
        .iter()
        .filter_map(|(f, k)| match k {
            BlkKind::Mission(info)
                if !claimed_hangar_mission_paths
                    .contains(&f.relative_path.to_ascii_lowercase()) =>
            {
                Some((*f, info))
            }
            _ => None,
        })
        .collect();

    if !mission_blks.is_empty() {
        let variant = build_mission_variant(&display_name, &mission_blks, &extracted.files);
        detected_kinds.insert(ModKind::Mission);
        if preview_bytes.is_none() {
            preview_bytes =
                read_bundled_preview_bytes(&extracted.files, None, true, &BTreeSet::new());
        }
        all_variants.push(variant);
    }

    // 3. Sound / Voice Mods (`.bank`)
    if !bank_files.is_empty() {
        let invalid_banks: Vec<String> = bank_files
            .iter()
            .filter(|f| f.byte_size == 0 || !is_valid_fmod_bank_header(&f.disk_path))
            .map(|f| f.relative_path.clone())
            .collect();
        if !invalid_banks.is_empty() {
            warnings.push(SniffWarning::InvalidBankFiles {
                files: invalid_banks,
            });
        }

        let (variants, mutually_exclusive) =
            build_sound_variants(&display_name, &bank_files, &extracted.files);
        if !variants.is_empty() {
            detected_kinds.insert(ModKind::Sound);
            if mutually_exclusive {
                single_kind_mutually_exclusive = true;
            }
            if preview_bytes.is_none() {
                let preferred_preview = variants
                    .iter()
                    .find(|v| v.selected_by_default)
                    .or_else(|| variants.first())
                    .and_then(|v| match &v.metadata {
                        VariantMetadata::Sound { preview_image, .. } => preview_image.as_deref(),
                        _ => None,
                    });
                preview_bytes = read_bundled_preview_bytes(
                    &extracted.files,
                    preferred_preview,
                    true,
                    &BTreeSet::new(),
                );
            }
            all_variants.extend(variants);
        }
    }

    // 4. Skins (`BlkKind::Skin`)
    let skin_blks: Vec<(&ExtractedFile, &SkinBlkInfo)> = classified_blks
        .iter()
        .filter_map(|(f, k)| match k {
            BlkKind::Skin(info) => Some((*f, info)),
            _ => None,
        })
        .collect();

    if !skin_blks.is_empty() {
        let referenced_tex_lower = collect_referenced_skin_textures_lower(&skin_blks);
        let variants = build_skin_variants(
            &display_name,
            &skin_blks,
            &extracted.files,
            &referenced_tex_lower,
            &mut warnings,
        );
        if !variants.is_empty() {
            detected_kinds.insert(ModKind::Skin);
            if preview_bytes.is_none() {
                let preferred_preview = variants
                    .iter()
                    .find(|v| v.selected_by_default)
                    .or_else(|| variants.first())
                    .and_then(|v| match &v.metadata {
                        VariantMetadata::Skin { preview_image, .. } => preview_image.as_deref(),
                        _ => None,
                    });
                preview_bytes = read_bundled_preview_bytes(
                    &extracted.files,
                    preferred_preview,
                    true,
                    &referenced_tex_lower,
                );
            }
            all_variants.extend(variants);
        }
    }

    // 5. Sights (`BlkKind::Sight`)
    let sight_blks: Vec<(&ExtractedFile, &SightBlkInfo)> = classified_blks
        .iter()
        .filter_map(|(f, k)| match k {
            BlkKind::Sight(info) => Some((*f, info)),
            _ => None,
        })
        .collect();

    if !sight_blks.is_empty() {
        // Only collect `.blk` files belonging to sight trees (avoid grabbing skin/hangar/mission BLKs
        // in mixed-kind bundles).
        let non_sight_blk_paths: BTreeSet<String> = classified_blks
            .iter()
            .filter(|(_, k)| {
                matches!(
                    k,
                    BlkKind::Hangar(_)
                        | BlkKind::Mission(_)
                        | BlkKind::Skin(_)
                        | BlkKind::LocalizationConfig(_)
                )
            })
            .map(|(f, _)| f.relative_path.to_ascii_lowercase())
            .collect();
        let candidate_sight_blks: Vec<&ExtractedFile> = blk_files
            .iter()
            .copied()
            .filter(|f| !non_sight_blk_paths.contains(&f.relative_path.to_ascii_lowercase()))
            .collect();

        let variant = build_sight_variant(
            &display_name,
            &candidate_sight_blks,
            &sight_blks,
            &mut warnings,
        );
        detected_kinds.insert(ModKind::Sight);
        if preview_bytes.is_none() {
            preview_bytes =
                read_bundled_preview_bytes(&extracted.files, None, true, &BTreeSet::new());
        }
        if preview_sight_geometry.is_none() {
            // Try each sampled sight BLK in order until one parses cleanly into reticle geometry.
            for (f, _) in &sight_blks {
                if let Ok(bytes) = fs::read(&f.disk_path)
                    && let Ok(geom) = parse_sight_geometry_from_bytes(&bytes)
                {
                    preview_sight_geometry = Some(geom);
                    break;
                }
            }
        }
        all_variants.push(variant);
    }

    // 6. Localization (`localization.blk` or non-mission `.csv` via `wingman-loc`)
    let mut only_mission_csvs_count: Option<usize> = None;
    if has_localization_blk || !csv_files.is_empty() {
        let loc_result = if let Some(cached) = extracted.cached_loc_pack() {
            Ok(cached.clone())
        } else {
            inspect_loc_directory(&extracted.root_dir)
        };
        match loc_result {
            Ok(detected) => {
                extracted.cache_loc_pack(detected.clone());
                if !detected.unreferenced_modular_csvs.is_empty() {
                    warnings.push(SniffWarning::UnreferencedLocCsvs {
                        files: detected
                            .unreferenced_modular_csvs
                            .iter()
                            .map(|(rel, _)| rel.clone())
                            .collect(),
                    });
                }
                let (variants, mutually_exclusive) = build_loc_variants(
                    &display_name,
                    &extracted.root_dir,
                    &detected,
                    total_bytes,
                    total_files,
                );
                if !variants.is_empty() {
                    detected_kinds.insert(ModKind::Localization);
                    if mutually_exclusive {
                        single_kind_mutually_exclusive = true;
                    }
                    if detected_kinds.len() == 1
                        && let Some(pack_name) = detected
                            .pack_json
                            .as_ref()
                            .and_then(|p| p.name.clone())
                            .filter(|s| !s.trim().is_empty())
                    {
                        final_display_name = pack_name;
                    }
                    all_variants.extend(variants);
                }
            }
            Err(LocError::OnlyMissionCsvsFound { count }) => {
                only_mission_csvs_count = Some(count);
            }
            Err(_) => {}
        }
    }

    if !all_variants.is_empty() {
        let primary_kind = all_variants[0].kind;
        let is_mixed = detected_kinds.len() > 1;
        let mutually_exclusive = if is_mixed {
            false
        } else {
            single_kind_mutually_exclusive
        };

        // Populate deterministic content fingerprints for every variant.
        for variant in &mut all_variants {
            variant.content_fingerprint = compute_variant_fingerprint(variant, &extracted.files);
        }

        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name: final_display_name,
            format: extracted.format,
            outcome: SniffOutcome::Ready {
                kind: primary_kind,
                variants: all_variants,
                mutually_exclusive,
            },
            warnings,
            total_files,
            total_bytes,
            preview_bytes,
            preview_sight_geometry,
            existing_matches: Vec::new(),
        };
    }

    // Incomplete Skin check: `.dds`/`.tga` textures present with NO skin `.blk` (e.g. `#9753`).
    if !texture_files.is_empty() && !has_localization_blk && csv_files.is_empty() {
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome: SniffOutcome::Incomplete(IncompleteReason::SkinMissingBlk {
                texture_files: texture_files
                    .iter()
                    .map(|f| f.relative_path.clone())
                    .collect(),
            }),
            warnings,
            total_files,
            total_bytes,
            preview_bytes: None,
            preview_sight_geometry: None,
            existing_matches: Vec::new(),
        };
    }

    if let Some(count) = only_mission_csvs_count {
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome: SniffOutcome::Unsupported {
                kind: UnsupportedKind::MissionOrTestDrive,
                detail: format!("Found only mission/test-drive CSV file(s) ({count})"),
            },
            warnings,
            total_files,
            total_bytes,
            preview_bytes: None,
            preview_sight_geometry: None,
            existing_matches: Vec::new(),
        };
    }

    SniffResult {
        source_path: extracted.source_path.clone(),
        display_name,
        format: extracted.format,
        outcome: SniffOutcome::Unrecognized,
        warnings,
        total_files,
        total_bytes,
        preview_bytes: None,
        preview_sight_geometry: None,
        existing_matches: Vec::new(),
    }
}

/// Classifies `.blk` files per directory bucket so large packs (such as `#7706`'s 4,103 `.blk`s
/// inside `Usersights/` or 100-vehicle skin packs) never drop distinct directories while keeping
/// sniffing fast.
fn classify_blks_smart<'a>(blk_files: &[&'a ExtractedFile]) -> Vec<(&'a ExtractedFile, BlkKind)> {
    const MAX_PER_NON_SIGHT_DIR: usize = 8;
    const MAX_TOTAL_NON_SIGHT_BUCKETS: usize = 256;
    const MAX_USERSIGHTS_SAMPLES: usize = 32;

    let mut results = Vec::new();
    let is_large = blk_files.len() > 64;

    let mut ordered: Vec<&'a ExtractedFile> = blk_files.to_vec();
    ordered.sort_by_key(|f| {
        let lower = f.relative_path.to_ascii_lowercase();
        let depth = lower.matches('/').count();
        let in_content = has_path_segment_ci(&lower, "content");
        (in_content, depth, lower)
    });

    let mut sampled_usersights = 0usize;
    let mut per_dir_counts: BTreeMap<String, usize> = BTreeMap::new();

    for file in ordered {
        let lower = file.relative_path.to_ascii_lowercase();
        let is_in_usersights = has_usersights_segment(&lower);
        let is_priority_name = lower.contains("hangar")
            || lower.contains("mission")
            || lower.ends_with("localization.blk");

        if is_large && !is_priority_name {
            if is_in_usersights {
                if sampled_usersights >= MAX_USERSIGHTS_SAMPLES {
                    continue;
                }
                sampled_usersights += 1;
            } else {
                let dir_key = parent_rel_dir(&lower);
                if !per_dir_counts.contains_key(&dir_key)
                    && per_dir_counts.len() >= MAX_TOTAL_NON_SIGHT_BUCKETS
                {
                    continue;
                }
                let count = per_dir_counts.entry(dir_key).or_default();
                if *count >= MAX_PER_NON_SIGHT_DIR {
                    continue;
                }
                *count += 1;
            }
        }

        if let Ok(bytes) = fs::read(&file.disk_path) {
            let kind = classify_blk_bytes(&bytes, Some(&file.relative_path));
            results.push((file, kind));
        }
    }

    results
}

fn build_hangar_variants(
    display_name: &str,
    hangar_blks: &[(&ExtractedFile, &HangarBlkInfo)],
    classified_blks: &[(&ExtractedFile, BlkKind)],
    all_files: &[ExtractedFile],
) -> (Vec<ImportVariant>, bool, BTreeSet<String>) {
    // Exclude `content/pkg_local/levels/*.blk` custom-level files (these are level assets, never
    // root hangar entry points). If every hangar-like BLK lives under `content/`, emit no hangar
    // variants so custom missions with level files are not misclassified as hangars.
    let outside_content: Vec<(&ExtractedFile, &HangarBlkInfo)> = hangar_blks
        .iter()
        .copied()
        .filter(|(f, _)| !has_path_segment_ci(&f.relative_path.to_ascii_lowercase(), "content"))
        .collect();
    if outside_content.is_empty() {
        return (Vec::new(), false, BTreeSet::new());
    }

    let non_content_hangars: Vec<(&ExtractedFile, &HangarBlkInfo)> = outside_content
        .iter()
        .copied()
        .filter(|(_, info)| !(info.custom_level_map.is_some() && info.hangar_mission.is_none()))
        .collect();

    let candidates: Vec<(&ExtractedFile, &HangarBlkInfo)> = if !non_content_hangars.is_empty() {
        non_content_hangars
    } else {
        // Fallback: pick the single best non-content hangar BLK.
        let best = outside_content
            .iter()
            .copied()
            .min_by_key(|(f, _)| {
                let lower = f.relative_path.to_ascii_lowercase();
                let depth = lower.matches('/').count();
                let has_hangar_name = file_name_str(&lower).contains("hangar");
                (depth, !has_hangar_name, lower)
            })
            .expect("outside_content is non-empty");
        vec![best]
    };

    // Group candidate hangar BLKs by their immediate directory; if multiple distinct directories
    // each hold a hangar entry (e.g. Day/hangar.blk vs Night/hangar.blk), emit mutually exclusive
    // variants.
    let mut by_dir: BTreeMap<String, Vec<(&ExtractedFile, &HangarBlkInfo)>> = BTreeMap::new();
    for (f, info) in candidates {
        by_dir
            .entry(parent_rel_dir(&f.relative_path))
            .or_default()
            .push((f, info));
    }

    let multi_hangar = by_dir.len() > 1;
    let mut variants = Vec::with_capacity(by_dir.len());
    let mut claimed_missions: BTreeSet<String> = BTreeSet::new();

    for (idx, (hangar_root, entries)) in by_dir.into_iter().enumerate() {
        let &(entry_file, entry_info) = entries
            .iter()
            .min_by_key(|(f, _)| {
                let lower = f.relative_path.to_ascii_lowercase();
                let has_hangar_name = file_name_str(&lower).contains("hangar");
                (!has_hangar_name, lower)
            })
            .expect("dir bucket is non-empty");

        let entry_blk = file_name_str(&entry_file.relative_path).to_string();

        // Resolve optional sibling hangar mission `.blk` referenced by `hangarMission:t=...` or
        // sitting next to `entry_blk` at the hangar root.
        let mut mission_blk: Option<String> = None;
        if let Some(raw_ref) = &entry_info.hangar_mission {
            let norm_ref = raw_ref.replace('\\', "/");
            let ref_base = file_name_str(&norm_ref);
            for f in all_files {
                let Some(sub) = strip_rel_prefix(&f.relative_path, &hangar_root) else {
                    continue;
                };
                if sub.eq_ignore_ascii_case(&norm_ref)
                    || (!sub.contains('/') && sub.eq_ignore_ascii_case(ref_base))
                {
                    mission_blk = Some(sub.to_string());
                    claimed_missions.insert(f.relative_path.to_ascii_lowercase());
                    break;
                }
            }
        }
        if mission_blk.is_none() {
            for (f, kind) in classified_blks {
                if matches!(kind, BlkKind::Mission(_))
                    && parent_rel_dir(&f.relative_path).eq_ignore_ascii_case(&hangar_root)
                {
                    let fname = file_name_str(&f.relative_path);
                    if !fname.eq_ignore_ascii_case(&entry_blk) {
                        mission_blk = Some(fname.to_string());
                        claimed_missions.insert(f.relative_path.to_ascii_lowercase());
                        break;
                    }
                }
            }
        }

        let payload = collect_hangar_payload_files(
            all_files,
            &hangar_root,
            &entry_blk,
            mission_blk.as_deref(),
        );
        let has_custom_content = payload
            .iter()
            .any(|(_, mapped)| starts_with_content_dir(mapped));
        let byte_size: u64 = payload.iter().map(|(f, _)| f.byte_size).sum();
        let file_count = payload.len();

        let label = if multi_hangar {
            derive_meaningful_dir_label(&hangar_root, display_name)
        } else {
            display_name.to_string()
        };

        variants.push(ImportVariant {
            id: format!("hangar-{idx}"),
            label,
            kind: ModKind::Hangar,
            relative_root: PathBuf::from(&hangar_root),
            byte_size,
            file_count,
            selected_by_default: idx == 0,
            metadata: VariantMetadata::Hangar {
                entry_blk,
                mission_blk,
                has_custom_content,
                file_count,
            },
            content_fingerprint: None,
            existing_matches: Vec::new(),
        });
    }

    (variants, multi_hangar, claimed_missions)
}

/// Collects the managed files belonging to a hangar package as `(source_file, mapped_relative_path)`.
///
/// Includes `<entry_blk>`, optional `<mission_blk>`, any sibling root `.blk` files, and any
/// `content/...` custom assets while excluding unrelated root readme/txt clutter.
pub(crate) fn collect_hangar_payload_files<'a>(
    all_files: &'a [ExtractedFile],
    hangar_root: &str,
    entry_blk: &str,
    mission_blk: Option<&str>,
) -> Vec<(&'a ExtractedFile, String)> {
    let mut out = Vec::new();
    for f in all_files {
        let Some(sub) = strip_rel_prefix(&f.relative_path, hangar_root) else {
            continue;
        };
        let include = starts_with_content_dir(sub)
            || sub.eq_ignore_ascii_case(entry_blk)
            || mission_blk.is_some_and(|m| sub.eq_ignore_ascii_case(m))
            || (!sub.contains('/') && sub.to_ascii_lowercase().ends_with(".blk"));
        if include {
            out.push((f, sub.to_string()));
        }
    }
    out.sort_by_key(|a| a.1.to_ascii_lowercase());
    out
}

fn build_mission_variant(
    display_name: &str,
    mission_blks_found: &[(&ExtractedFile, &MissionBlkInfo)],
    all_files: &[ExtractedFile],
) -> ImportVariant {
    let (relative_root, payload) =
        collect_mission_payload_files_scoped(all_files, mission_blks_found);

    let mut mission_blks = Vec::new();
    let mut has_loc_csv = false;
    let mut has_custom_content = false;
    let mut byte_size = 0u64;

    for (f, mapped) in &payload {
        byte_size = byte_size.saturating_add(f.byte_size);
        if starts_with_content_dir(mapped) {
            has_custom_content = true;
            continue;
        }
        let lower = mapped.to_ascii_lowercase();
        if lower.ends_with(".blk") {
            mission_blks.push(mapped.clone());
        } else if lower.ends_with(".csv") {
            has_loc_csv = true;
        }
    }
    mission_blks.sort_by_key(|s| s.to_ascii_lowercase());
    let file_count = payload.len();

    ImportVariant {
        id: "mission-0".to_string(),
        label: display_name.to_string(),
        kind: ModKind::Mission,
        relative_root: PathBuf::from(relative_root),
        byte_size,
        file_count,
        selected_by_default: true,
        metadata: VariantMetadata::Mission {
            mission_blks,
            has_loc_csv,
            has_custom_content,
            file_count,
        },
        content_fingerprint: None,
        existing_matches: Vec::new(),
    }
}

fn collect_mission_payload_files_scoped<'a>(
    all_files: &'a [ExtractedFile],
    mission_blks: &[(&ExtractedFile, &MissionBlkInfo)],
) -> (String, Vec<(&'a ExtractedFile, String)>) {
    // If there is an explicit `UserMissions/` segment, use the standard unwrapper.
    if all_files
        .iter()
        .any(|f| split_at_segment_ci(&f.relative_path, "usermissions").is_some())
    {
        return collect_mission_payload_files(all_files);
    }

    // In mixed-kind bundles where mission BLKs sit under a dedicated folder (e.g. `Mission/...`),
    // scope the mission payload to the common parent directory of the mission BLKs so sibling
    // skins/sounds are not swept into the mission payload.
    if let Some(common) =
        common_parent_dir(mission_blks.iter().map(|(f, _)| f.relative_path.as_str()))
        && !common.is_empty()
    {
        let mut out = Vec::new();
        for f in all_files {
            let Some(sub) = strip_rel_prefix(&f.relative_path, &common) else {
                continue;
            };
            if !sub.contains('/') && is_root_readme_clutter(sub) {
                continue;
            }
            out.push((f, sub.to_string()));
        }
        out.sort_by_key(|a| a.1.to_ascii_lowercase());
        return (common, out);
    }

    collect_mission_payload_files(all_files)
}

fn common_parent_dir<'a>(paths: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut common: Option<Vec<&'a str>> = None;
    for path in paths {
        let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let segs: Vec<&'a str> = if dir.is_empty() {
            Vec::new()
        } else {
            dir.split('/').collect()
        };
        match &mut common {
            None => common = Some(segs),
            Some(cur) => {
                let mut keep = 0;
                while keep < cur.len()
                    && keep < segs.len()
                    && cur[keep].eq_ignore_ascii_case(segs[keep])
                {
                    keep += 1;
                }
                cur.truncate(keep);
            }
        }
    }
    common.map(|segs| segs.join("/"))
}

/// Collects the managed files belonging to a custom mission / test-drive package as
/// `(source_file, mapped_relative_path)` along with the detected package root prefix.
///
/// Unwrapping rules:
/// - If a `UserMissions/` segment is present (e.g. `#7190` `UserMissions/NazisDownfall.blk` or
///   `Pack/UserMissions/...` + sibling `Pack/content/...`), unwraps `UserMissions/` so mission
///   `.blk` and `usr_*.csv` files sit cleanly at the library root while keeping sibling `content/`
///   assets under `content/...` and skipping root readme files outside `UserMissions/`.
/// - Otherwise, unwraps a redundant single top-level wrapper folder (e.g. `#677` `TankPolygon/...`),
///   preserving nested subdirectories (`_All tiers/`, etc.) and any `content/...` subtree.
pub(crate) fn collect_mission_payload_files(
    all_files: &[ExtractedFile],
) -> (String, Vec<(&ExtractedFile, String)>) {
    // 1. Check for an explicit `UserMissions/` directory segment.
    let um_prefix: Option<String> = all_files.iter().find_map(|f| {
        split_at_segment_ci(&f.relative_path, "usermissions").map(|(prefix, _)| prefix)
    });

    if let Some(prefix) = um_prefix {
        let mut out = Vec::new();
        for f in all_files {
            if let Some((p, after_um)) = split_at_segment_ci(&f.relative_path, "usermissions")
                && p.eq_ignore_ascii_case(&prefix)
            {
                out.push((f, after_um.to_string()));
                continue;
            }
            if let Some(sub) = strip_rel_prefix(&f.relative_path, &prefix)
                && starts_with_content_dir(sub)
            {
                out.push((f, sub.to_string()));
            }
        }
        out.sort_by_key(|a| a.1.to_ascii_lowercase());
        return (prefix, out);
    }

    // 2. Otherwise unwrap a single common wrapper folder if all files share one (and it's not `content`).
    let single_wrapper =
        detect_single_wrapper_dir(all_files).filter(|w| !w.eq_ignore_ascii_case("content"));
    let root_prefix = single_wrapper.unwrap_or_default();

    let mut out = Vec::new();
    for f in all_files {
        let Some(sub) = strip_rel_prefix(&f.relative_path, &root_prefix) else {
            continue;
        };
        // Skip loose root readme/link clutter while preserving all `.blk`, `.csv`, nested folders,
        // and `content/...` assets.
        if !sub.contains('/') && is_root_readme_clutter(sub) {
            continue;
        }
        out.push((f, sub.to_string()));
    }
    out.sort_by_key(|a| a.1.to_ascii_lowercase());
    (root_prefix, out)
}

fn build_sound_variants(
    display_name: &str,
    bank_files: &[&ExtractedFile],
    all_files: &[ExtractedFile],
) -> (Vec<ImportVariant>, bool) {
    // Group `.bank` files by their parent directory.
    let mut by_dir: BTreeMap<String, Vec<&ExtractedFile>> = BTreeMap::new();
    for &bf in bank_files {
        let dir = parent_rel_dir(&bf.relative_path);
        by_dir.entry(dir).or_default().push(bf);
    }

    // Check whether different subdirectories contain overlapping `.bank` filenames
    // (e.g. `#7790` has `v2.0旧版...` and `v2.3...` both containing `aircraft_gui.bank`).
    let mut seen_bank_names: BTreeMap<String, String> = BTreeMap::new();
    let mut has_duplicate_banks_across_dirs = false;
    for (dir, files) in &by_dir {
        for f in files {
            let fname_lower = file_name_str(&f.relative_path).to_ascii_lowercase();
            if let Some(prev_dir) = seen_bank_names.get(&fname_lower) {
                if prev_dir != dir {
                    has_duplicate_banks_across_dirs = true;
                    break;
                }
            } else {
                seen_bank_names.insert(fname_lower, dir.clone());
            }
        }
        if has_duplicate_banks_across_dirs {
            break;
        }
    }

    let empty_excluded = BTreeSet::new();
    let root_preview = find_preview_image(all_files, "", &empty_excluded);

    if has_duplicate_banks_across_dirs && by_dir.len() > 1 {
        let total_variants = by_dir.len();
        let mut variants = Vec::with_capacity(total_variants);
        for (idx, (dir, files)) in by_dir.into_iter().enumerate() {
            let mut banks: Vec<String> = files
                .iter()
                .map(|f| file_name_str(&f.relative_path).to_string())
                .collect();
            banks.sort_by_key(|b| b.to_ascii_lowercase());
            banks.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

            let domain_tags = classify_bank_domains(&banks);
            let byte_size: u64 = files.iter().map(|f| f.byte_size).sum();
            let preview = find_preview_image(all_files, &dir, &empty_excluded)
                .or_else(|| root_preview.clone());

            let label = derive_meaningful_dir_label(&dir, display_name);

            variants.push(ImportVariant {
                id: format!("sound-v{idx}"),
                label,
                kind: ModKind::Sound,
                relative_root: PathBuf::from(&dir),
                byte_size,
                file_count: files.len(),
                // Prefer the last sorted version (e.g. v2.3 over v2.0) by default.
                selected_by_default: idx + 1 == total_variants,
                metadata: VariantMetadata::Sound {
                    bank_files: banks,
                    domain_tags,
                    preview_image: preview,
                },
                content_fingerprint: None,
                existing_matches: Vec::new(),
            });
        }
        return (variants, true);
    }

    // Single sound mod (possibly inside a single wrapper dir or non-overlapping subdirs).
    let common_dir = if by_dir.len() == 1 {
        by_dir.keys().next().cloned().unwrap_or_default()
    } else {
        common_parent_dir(bank_files.iter().map(|f| f.relative_path.as_str())).unwrap_or_default()
    };

    let mut banks: Vec<String> = bank_files
        .iter()
        .map(|f| file_name_str(&f.relative_path).to_string())
        .collect();
    banks.sort_by_key(|b| b.to_ascii_lowercase());
    banks.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    let domain_tags = classify_bank_domains(&banks);
    let byte_size: u64 = bank_files.iter().map(|f| f.byte_size).sum();
    let preview = find_preview_image(all_files, &common_dir, &empty_excluded).or(root_preview);

    let variant = ImportVariant {
        id: "sound-0".to_string(),
        label: display_name.to_string(),
        kind: ModKind::Sound,
        relative_root: PathBuf::from(&common_dir),
        byte_size,
        file_count: bank_files.len(),
        selected_by_default: true,
        metadata: VariantMetadata::Sound {
            bank_files: banks,
            domain_tags,
            preview_image: preview,
        },
        content_fingerprint: None,
        existing_matches: Vec::new(),
    };
    (vec![variant], false)
}

fn build_skin_variants(
    display_name: &str,
    skin_blks: &[(&ExtractedFile, &SkinBlkInfo)],
    all_files: &[ExtractedFile],
    referenced_tex_lower: &BTreeSet<String>,
    warnings: &mut Vec<SniffWarning>,
) -> Vec<ImportVariant> {
    // Group skin `.blk` files by their immediate directory.
    let mut by_dir: BTreeMap<String, Vec<(&ExtractedFile, &SkinBlkInfo)>> = BTreeMap::new();
    for &(file, info) in skin_blks {
        let dir = parent_rel_dir(&file.relative_path);
        by_dir.entry(dir).or_default().push((file, info));
    }

    let skin_dirs: Vec<String> = by_dir.keys().cloned().collect();
    let multi_skin = by_dir.len() > 1;
    let mut variants = Vec::with_capacity(by_dir.len());

    for (idx, (dir, blks)) in by_dir.into_iter().enumerate() {
        let variant_id = format!("skin-{idx}");
        // Files belonging to this skin folder (excluding files nested inside a deeper skin dir).
        let dir_files: Vec<&ExtractedFile> = all_files
            .iter()
            .filter(|f| {
                if !is_file_in_dir(&f.relative_path, &dir) {
                    return false;
                }
                !skin_dirs.iter().any(|other| {
                    other != &dir
                        && (dir.is_empty()
                            || other.strip_prefix(&dir).is_some_and(|r| r.starts_with('/')))
                        && is_file_in_dir(&f.relative_path, other)
                })
            })
            .collect();

        let mut available_filenames_lower: BTreeSet<String> = BTreeSet::new();
        let mut available_by_stem: BTreeMap<String, String> = BTreeMap::new();
        let mut texture_files = Vec::new();
        for f in &dir_files {
            let fname = file_name_str(&f.relative_path);
            let lower = fname.to_ascii_lowercase();
            available_filenames_lower.insert(lower.clone());
            if let Some((stem, ext)) = lower.rsplit_once('.')
                && (ext == "dds" || ext == "tga")
            {
                texture_files.push(fname.to_string());
                available_by_stem
                    .entry(stem.to_string())
                    .or_insert_with(|| fname.to_string());
            }
        }
        texture_files.sort_by_key(|s| s.to_ascii_lowercase());

        let mut vehicle_ids = Vec::new();
        let mut blk_names = Vec::new();
        let mut missing_textures = Vec::new();
        let mut mismatched_extensions: Vec<(String, String)> = Vec::new();

        for (blk_file, info) in &blks {
            blk_names.push(file_name_str(&blk_file.relative_path).to_string());
            if let Some(vid) = &info.vehicle_id
                && !vehicle_ids
                    .iter()
                    .any(|v: &String| v.eq_ignore_ascii_case(vid))
            {
                vehicle_ids.push(vid.clone());
            }
            for tex in &info.referenced_textures {
                let base = tex
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(tex)
                    .trim()
                    .trim_end_matches('*')
                    .to_ascii_lowercase();
                if base.is_empty() || available_filenames_lower.contains(&base) {
                    continue;
                }
                let stem = base
                    .strip_suffix(".dds")
                    .or_else(|| base.strip_suffix(".tga"))
                    .unwrap_or(&base);
                if let Some(actual_fname) = available_by_stem.get(stem) {
                    if (base.ends_with(".tga")
                        && actual_fname.to_ascii_lowercase().ends_with(".dds"))
                        || (base.ends_with(".dds")
                            && actual_fname.to_ascii_lowercase().ends_with(".tga"))
                    {
                        let pair = (tex.clone(), actual_fname.clone());
                        if !mismatched_extensions.contains(&pair) {
                            mismatched_extensions.push(pair);
                        }
                    }
                } else if !missing_textures
                    .iter()
                    .any(|m: &String| m.eq_ignore_ascii_case(tex))
                {
                    missing_textures.push(tex.clone());
                }
            }
        }

        blk_names.sort_by_key(|s| s.to_ascii_lowercase());
        vehicle_ids.sort_by_key(|s| s.to_ascii_lowercase());
        missing_textures.sort_by_key(|s| s.to_ascii_lowercase());

        if !missing_textures.is_empty() {
            warnings.push(SniffWarning::MissingSkinTextures {
                variant_id: variant_id.clone(),
                missing: missing_textures.clone(),
            });
        }
        if !mismatched_extensions.is_empty() {
            warnings.push(SniffWarning::SkinTextureExtensionMismatch {
                variant_id: variant_id.clone(),
                mismatched: mismatched_extensions,
            });
        }

        let label = if multi_skin {
            dir.rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(display_name)
                .to_string()
        } else {
            display_name.to_string()
        };

        let byte_size: u64 = dir_files.iter().map(|f| f.byte_size).sum();
        let preview = find_preview_image(all_files, &dir, referenced_tex_lower);

        variants.push(ImportVariant {
            id: variant_id,
            label,
            kind: ModKind::Skin,
            relative_root: PathBuf::from(&dir),
            byte_size,
            file_count: dir_files.len(),
            selected_by_default: true,
            metadata: VariantMetadata::Skin {
                vehicle_ids,
                blk_files: blk_names,
                texture_files,
                missing_textures,
                preview_image: preview,
            },
            content_fingerprint: None,
            existing_matches: Vec::new(),
        });
    }

    variants
}

fn build_sight_variant(
    display_name: &str,
    all_blk_files: &[&ExtractedFile],
    sampled_sights: &[(&ExtractedFile, &SightBlkInfo)],
    warnings: &mut Vec<SniffWarning>,
) -> ImportVariant {
    // Check if there is a `UserSights/<target>/...` structure (case-insensitive, e.g. `#2035`, `#7706`).
    let mut usersights_root: Option<String> = None;
    let mut vehicle_targets: BTreeSet<String> = BTreeSet::new();
    let mut blk_rel_list: Vec<String> = Vec::new();
    let mut total_bytes = 0u64;

    for &f in all_blk_files {
        total_bytes = total_bytes.saturating_add(f.byte_size);
        if let Some((us_root, after_us)) = split_at_usersights_dir(&f.relative_path) {
            if usersights_root.is_none() {
                usersights_root = Some(us_root);
            }
            if let Some((target, rest)) = after_us.split_once('/')
                && !target.is_empty()
                && !rest.is_empty()
            {
                vehicle_targets.insert(target.to_string());
            }
            blk_rel_list.push(after_us.to_string());
        } else {
            blk_rel_list.push(f.relative_path.clone());
        }
    }

    // Fallback: detect bare `<vehicle_id>/*.blk` (e.g. `germ_leopard_2a7v/sight.blk` or
    // `all_tanks/custom.blk`) even when the archive omits an outer `UserSights/` wrapper.
    if usersights_root.is_none() {
        let mut bare_vehicle_targets: BTreeSet<String> = BTreeSet::new();
        let mut parent_roots: BTreeSet<String> = BTreeSet::new();
        let mut all_match_vehicle_dirs = !all_blk_files.is_empty();
        for &f in all_blk_files {
            let dir = parent_rel_dir(&f.relative_path);
            let Some(last_seg) = dir.rsplit('/').next().filter(|s| !s.is_empty()) else {
                all_match_vehicle_dirs = false;
                break;
            };
            if !is_likely_sight_vehicle_dir(last_seg) {
                all_match_vehicle_dirs = false;
                break;
            }
            bare_vehicle_targets.insert(last_seg.to_string());
            parent_roots.insert(parent_rel_dir(&dir));
        }
        if all_match_vehicle_dirs && !bare_vehicle_targets.is_empty() && parent_roots.len() == 1 {
            let root = parent_roots.into_iter().next().unwrap_or_default();
            usersights_root = Some(root.clone());
            vehicle_targets = bare_vehicle_targets;
            blk_rel_list.clear();
            for &f in all_blk_files {
                let rel =
                    strip_rel_prefix(&f.relative_path, &root).unwrap_or(f.relative_path.as_str());
                blk_rel_list.push(rel.to_string());
            }
        }
    }

    let has_usersights_structure = usersights_root.is_some() && !vehicle_targets.is_empty();
    let targets_vec: Vec<String> = vehicle_targets.into_iter().collect();

    let (suggested_scope, missing_match_exp_class) = if has_usersights_structure {
        let scope = if targets_vec.len() == 1 && targets_vec[0].eq_ignore_ascii_case("all_tanks") {
            SightScope::AllTanks
        } else {
            SightScope::Vehicles(targets_vec.clone())
        };
        (scope, false)
    } else {
        // Bare sight `.blk`(s) without `UserSights/<target>/` wrapper.
        let any_populated = sampled_sights
            .iter()
            .any(|(_, info)| !info.match_exp_classes.is_empty());
        let missing = !any_populated;
        if missing {
            warnings.push(SniffWarning::SightMissingMatchExpClass {
                blk_files: sampled_sights
                    .iter()
                    .map(|(f, _)| f.relative_path.clone())
                    .collect(),
            });
        }
        (SightScope::AllTanks, missing)
    };

    let relative_root = usersights_root.map(PathBuf::from).unwrap_or_else(|| {
        if all_blk_files.len() == 1 {
            PathBuf::from(parent_rel_dir(&all_blk_files[0].relative_path))
        } else {
            PathBuf::new()
        }
    });

    ImportVariant {
        id: "sight-0".to_string(),
        label: display_name.to_string(),
        kind: ModKind::Sight,
        relative_root,
        byte_size: total_bytes,
        file_count: all_blk_files.len(),
        selected_by_default: true,
        metadata: VariantMetadata::Sight {
            blk_files: blk_rel_list,
            suggested_scope,
            has_usersights_structure,
            vehicle_targets: targets_vec,
            missing_match_exp_class,
        },
        content_fingerprint: None,
        existing_matches: Vec::new(),
    }
}

/// Returns `true` when a directory name matches a standard War Thunder `UserSights/` target
/// (`all_tanks` or `<nation_prefix>_<vehicle_slug>`).
fn is_likely_sight_vehicle_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "all_tanks" {
        return true;
    }
    const NATION_PREFIXES: &[&str] = &[
        "us_", "ussr_", "germ_", "uk_", "jp_", "cn_", "it_", "fr_", "sw_", "il_",
    ];
    NATION_PREFIXES.iter().any(|p| lower.starts_with(p))
        && lower
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn build_loc_variants(
    display_name: &str,
    extracted_root: &Path,
    detected: &wingman_loc::DetectedLocPack,
    total_bytes: u64,
    total_files: usize,
) -> (Vec<ImportVariant>, bool) {
    let rel_root = detected
        .root_dir
        .strip_prefix(extracted_root)
        .unwrap_or_else(|_| Path::new(""))
        .to_path_buf();

    // Paradigm C with multiple variant CSVs targeting the same domain (e.g. `#8640`):
    // emit one mutually exclusive selectable variant per candidate CSV!
    if detected.paradigm == LocParadigm::MultiVariantCsv
        && !detected.multi_variant_groups.is_empty()
    {
        let mut variants = Vec::new();
        let mut idx = 0usize;
        for (domain, candidates) in &detected.multi_variant_groups {
            for cand in candidates {
                let cand_rel = cand
                    .path
                    .strip_prefix(extracted_root)
                    .map(path_to_forward_slashes)
                    .unwrap_or_else(|_| cand.file_name.clone());
                let byte_size = fs::metadata(&cand.path).map(|m| m.len()).unwrap_or(0);
                let label = Path::new(&cand.file_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&cand.file_name)
                    .to_string();

                variants.push(ImportVariant {
                    id: format!("loc-v{idx}"),
                    label,
                    kind: ModKind::Localization,
                    relative_root: rel_root.clone(),
                    byte_size,
                    file_count: 1,
                    selected_by_default: idx == 0,
                    metadata: VariantMetadata::Localization {
                        paradigm: LocParadigm::MultiVariantCsv,
                        target_csv_files: vec![domain.clone()],
                        entry_count: cand.entry_count,
                        modular_blk_files: Vec::new(),
                        pack_json_name: None,
                        pack_json_kind: None,
                        pack_json_author: None,
                        selected_csv_rel_path: Some(cand_rel),
                    },
                    content_fingerprint: None,
                    existing_matches: Vec::new(),
                });
                idx += 1;
            }
        }
        return (variants, true);
    }

    // Multiple Paradigm A `localization.blk` variants (e.g. Simplified vs Traditional Chinese).
    if detected.paradigm == LocParadigm::ModularBlkOverlay
        && !detected.extra_modular_blks.is_empty()
    {
        let mut all_blks: Vec<(PathBuf, &[(String, PathBuf)])> = Vec::new();
        if let Some(primary) = &detected.localization_blk {
            all_blks.push((primary.clone(), detected.modular_csv_files.as_slice()));
        }
        for (blk_path, files) in &detected.extra_modular_blks {
            all_blks.push((blk_path.clone(), files.as_slice()));
        }
        let mut variants = Vec::with_capacity(all_blks.len());
        for (idx, (blk_path, files)) in all_blks.into_iter().enumerate() {
            let blk_dir = blk_path.parent().unwrap_or(extracted_root);
            let variant_rel_root = blk_dir
                .strip_prefix(extracted_root)
                .unwrap_or_else(|_| Path::new(""))
                .to_path_buf();
            let variant_rel_str = path_to_forward_slashes(&variant_rel_root);
            let label = derive_meaningful_dir_label(&variant_rel_str, display_name);
            let modular: Vec<String> = files.iter().map(|(rel, _)| rel.clone()).collect();
            let mut targets = BTreeSet::new();
            let mut total_entries = 0usize;
            let mut byte_size = 0u64;
            for (_, disk_path) in files {
                byte_size =
                    byte_size.saturating_add(fs::metadata(disk_path).map(|m| m.len()).unwrap_or(0));
                if let Ok(table) = wingman_loc::CsvTable::parse_file(disk_path) {
                    let fname = disk_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default();
                    targets.insert(wingman_loc::infer_target_csv_domain(fname, &table));
                    let lang_indices: Vec<usize> = table
                        .language_columns()
                        .into_iter()
                        .map(|(i, _)| i)
                        .collect();
                    total_entries += table
                        .rows
                        .iter()
                        .filter(|r| !r.is_blank_or_divider(&lang_indices))
                        .count();
                }
            }
            variants.push(ImportVariant {
                id: format!("loc-a{idx}"),
                label,
                kind: ModKind::Localization,
                relative_root: variant_rel_root,
                byte_size,
                file_count: modular.len(),
                selected_by_default: idx == 0,
                metadata: VariantMetadata::Localization {
                    paradigm: LocParadigm::ModularBlkOverlay,
                    target_csv_files: targets.into_iter().collect(),
                    entry_count: total_entries,
                    modular_blk_files: modular,
                    pack_json_name: None,
                    pack_json_kind: None,
                    pack_json_author: None,
                    selected_csv_rel_path: None,
                },
                content_fingerprint: None,
                existing_matches: Vec::new(),
            });
        }
        return (variants, true);
    }

    // Paradigms A, B, D (and single-file C): single unified localization variant.
    let (target_csv_files, entry_count, modular_blk_files, file_count) = match detected.paradigm {
        LocParadigm::ModularBlkOverlay => {
            let modular: Vec<String> = detected
                .modular_csv_files
                .iter()
                .map(|(rel, _)| rel.clone())
                .collect();
            let mut targets = BTreeSet::new();
            let mut total_entries = 0usize;
            for (_, disk_path) in &detected.modular_csv_files {
                if let Ok(table) = wingman_loc::CsvTable::parse_file(disk_path) {
                    let fname = disk_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default();
                    targets.insert(wingman_loc::infer_target_csv_domain(fname, &table));
                    let lang_indices: Vec<usize> = table
                        .language_columns()
                        .into_iter()
                        .map(|(i, _)| i)
                        .collect();
                    total_entries += table
                        .rows
                        .iter()
                        .filter(|r| !r.is_blank_or_divider(&lang_indices))
                        .count();
                }
            }
            (
                targets.into_iter().collect(),
                total_entries,
                modular.clone(),
                modular.len(),
            )
        }
        _ => {
            let targets: BTreeSet<String> = detected
                .csv_candidates
                .iter()
                .map(|c| c.inferred_target.clone())
                .collect();
            let entries: usize = detected.csv_candidates.iter().map(|c| c.entry_count).sum();
            (
                targets.into_iter().collect(),
                entries,
                Vec::new(),
                detected.csv_candidates.len().max(total_files),
            )
        }
    };

    let pack_json_name = detected.pack_json.as_ref().and_then(|p| p.name.clone());
    let pack_json_kind = detected.pack_json.as_ref().and_then(|p| p.kind.clone());
    let pack_json_author = detected.pack_json.as_ref().and_then(|p| p.author.clone());

    let label = pack_json_name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| display_name.to_string());

    let variant = ImportVariant {
        id: "loc-0".to_string(),
        label,
        kind: ModKind::Localization,
        relative_root: rel_root,
        byte_size: total_bytes,
        file_count,
        selected_by_default: true,
        metadata: VariantMetadata::Localization {
            paradigm: detected.paradigm,
            target_csv_files,
            entry_count,
            modular_blk_files,
            pack_json_name,
            pack_json_kind,
            pack_json_author,
            selected_csv_rel_path: None,
        },
        content_fingerprint: None,
        existing_matches: Vec::new(),
    };

    (vec![variant], false)
}

/// Derives a meaningful directory label by skipping generic War Thunder path segments such as
/// `sound`, `mod`, `lang`, `UserSkins`, `UserSights`, and `UserMissions`.
fn derive_meaningful_dir_label(dir: &str, fallback: &str) -> String {
    const GENERIC_SEGMENTS: &[&str] = &[
        "sound",
        "sounds",
        "mod",
        "mods",
        "lang",
        "userskins",
        "usersights",
        "usermissions",
    ];
    for seg in dir.rsplit('/') {
        let trimmed = seg.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !GENERIC_SEGMENTS
            .iter()
            .any(|g| trimmed.eq_ignore_ascii_case(g))
        {
            return trimmed.to_string();
        }
    }
    dir.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn has_usersights_segment(lower_rel: &str) -> bool {
    lower_rel
        .split('/')
        .any(|seg| seg.eq_ignore_ascii_case("usersights"))
}

fn has_path_segment_ci(rel: &str, segment: &str) -> bool {
    rel.split('/').any(|seg| seg.eq_ignore_ascii_case(segment))
}

fn starts_with_content_dir(rel: &str) -> bool {
    rel.split_once('/')
        .is_some_and(|(first, rest)| first.eq_ignore_ascii_case("content") && !rest.is_empty())
}

fn strip_rel_prefix<'a>(rel: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        Some(rel)
    } else if rel.len() > prefix.len()
        && rel.as_bytes()[prefix.len()] == b'/'
        && rel[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&rel[prefix.len() + 1..])
    } else {
        None
    }
}

/// Splits `a/b/UserMissions/foo.blk` into `("a/b", "foo.blk")`, or `UserMissions/foo.blk` into
/// `("", "foo.blk")`.
fn split_at_segment_ci<'a>(rel: &'a str, target: &str) -> Option<(String, &'a str)> {
    let mut offset = 0usize;
    for seg in rel.split('/') {
        let seg_end = offset + seg.len();
        if seg.eq_ignore_ascii_case(target) {
            let after = rel.get(seg_end + 1..)?;
            if !after.is_empty() {
                let before = if offset == 0 {
                    String::new()
                } else {
                    rel[..offset - 1].to_string()
                };
                return Some((before, after));
            }
        }
        offset = seg_end + 1;
    }
    None
}

fn detect_single_wrapper_dir(all_files: &[ExtractedFile]) -> Option<String> {
    let mut common: Option<&str> = None;
    for f in all_files {
        let (first, rest) = f.relative_path.split_once('/')?;
        if first.is_empty() || rest.is_empty() {
            return None;
        }
        match common {
            None => common = Some(first),
            Some(existing) if existing.eq_ignore_ascii_case(first) => {}
            Some(_) => return None,
        }
    }
    common.map(str::to_string)
}

fn is_root_readme_clutter(fname: &str) -> bool {
    let lower = fname.to_ascii_lowercase();
    lower.ends_with(".txt")
        || lower.ends_with(".md")
        || lower.ends_with(".url")
        || lower.ends_with(".lnk")
}

/// Splits `a/b/UserSights/germ_leo/foo.blk` into `("a/b/UserSights", "germ_leo/foo.blk")`.
pub(crate) fn split_at_usersights_dir(rel: &str) -> Option<(String, &str)> {
    let mut offset = 0usize;
    for seg in rel.split('/') {
        let seg_end = offset + seg.len();
        if seg.eq_ignore_ascii_case("usersights") {
            let after = rel.get(seg_end + 1..)?;
            if !after.is_empty() {
                return Some((rel[..seg_end].to_string(), after));
            }
        }
        offset = seg_end + 1;
    }
    None
}

fn parent_rel_dir(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn file_name_str(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn is_file_in_dir(rel: &str, dir: &str) -> bool {
    if dir.is_empty() {
        !rel.contains('/')
    } else {
        rel.strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Computes a fast deterministic content fingerprint for an [`ImportVariant`] based on its
/// sorted `(relative_path, byte_size)` manifest and leading file bytes.
pub(crate) fn compute_variant_fingerprint(
    variant: &ImportVariant,
    all_files: &[ExtractedFile],
) -> Option<String> {
    let prefix = path_to_forward_slashes(&variant.relative_root);
    let sight_blk_set: Option<BTreeSet<String>> = match &variant.metadata {
        VariantMetadata::Sight { blk_files, .. } => {
            Some(blk_files.iter().map(|b| b.to_ascii_lowercase()).collect())
        }
        _ => None,
    };
    let mut entries: Vec<(String, u64, &Path)> = Vec::new();
    for f in all_files {
        let sub = if prefix.is_empty() {
            f.relative_path.as_str()
        } else if let Some(rest) = strip_rel_prefix(&f.relative_path, &prefix) {
            rest
        } else {
            continue;
        };
        let lower = sub.to_ascii_lowercase();
        let include = match variant.kind {
            ModKind::Sound => lower.ends_with(".bank"),
            ModKind::Sight => {
                lower.ends_with(".blk")
                    && sight_blk_set
                        .as_ref()
                        .is_none_or(|set| set.contains(&lower))
            }
            ModKind::Skin => {
                lower.ends_with(".blk") || lower.ends_with(".dds") || lower.ends_with(".tga")
            }
            ModKind::Hangar => lower.ends_with(".blk") || starts_with_content_dir(sub),
            ModKind::Mission => {
                lower.ends_with(".blk") || lower.ends_with(".csv") || starts_with_content_dir(sub)
            }
            ModKind::Localization => lower.ends_with(".csv") || lower.ends_with("localization.blk"),
        };
        if include {
            let key = match variant.kind {
                ModKind::Sound => file_name_str(&lower).to_string(),
                _ => lower,
            };
            entries.push((key, f.byte_size, f.disk_path.as_path()));
        }
    }
    if entries.is_empty() {
        return None;
    }
    Some(hash_manifest_entries(entries))
}

/// Computes the same deterministic content fingerprint for an existing managed mod directory on
/// disk so [`detect_existing_matches`] can distinguish identical re-imports from updated packages.
#[must_use]
pub fn compute_dir_fingerprint(dir: &Path, kind: ModKind) -> Option<String> {
    if !dir.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    collect_files_for_fingerprint(dir, dir, kind, &mut files);
    if files.is_empty() {
        return None;
    }
    let entries: Vec<(String, u64, &Path)> = files
        .iter()
        .map(|(k, sz, p)| (k.clone(), *sz, p.as_path()))
        .collect();
    Some(hash_manifest_entries(entries))
}

fn collect_files_for_fingerprint(
    root: &Path,
    current: &Path,
    kind: ModKind,
    out: &mut Vec<(String, u64, PathBuf)>,
) {
    let Ok(read_dir) = fs::read_dir(current) else {
        return;
    };
    for entry in read_dir.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            collect_files_for_fingerprint(root, &path, kind, out);
        } else if meta.is_file() {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel_str = path_to_forward_slashes(rel);
            let lower = rel_str.to_ascii_lowercase();
            let include = match kind {
                ModKind::Sound => lower.ends_with(".bank"),
                ModKind::Sight => lower.ends_with(".blk"),
                ModKind::Skin => {
                    lower.ends_with(".blk") || lower.ends_with(".dds") || lower.ends_with(".tga")
                }
                ModKind::Hangar => lower.ends_with(".blk") || starts_with_content_dir(&rel_str),
                ModKind::Mission => {
                    lower.ends_with(".blk")
                        || lower.ends_with(".csv")
                        || starts_with_content_dir(&rel_str)
                }
                ModKind::Localization => {
                    lower.ends_with(".csv") || lower.ends_with("localization.blk")
                }
            };
            if include {
                let key = match kind {
                    ModKind::Sound => file_name_str(&lower).to_string(),
                    _ => lower,
                };
                out.push((key, meta.len(), path));
            }
        }
    }
}

pub(crate) fn hash_manifest_entries(mut entries: Vec<(String, u64, &Path)>) -> String {
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    // Dual 64-bit FNV-1a over sorted (path, size, sampled leading bytes) for zero-dependency
    // deterministic 128-bit content fingerprinting.
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
            h2 ^= u64::from(b);
        }
    };

    let mut sample_buf = [0u8; 512];
    let sample_cap = entries.len().min(32);
    for (idx, (rel, size, disk_path)) in entries.into_iter().enumerate() {
        feed(rel.as_bytes());
        feed(&[0xff]);
        feed(&size.to_le_bytes());
        if idx < sample_cap
            && let Ok(mut f) = fs::File::open(disk_path)
            && let Ok(n) = std::io::Read::read(&mut f, &mut sample_buf)
        {
            feed(&sample_buf[..n]);
        }
        feed(&[0xfe]);
    }
    format!("{h1:016x}{h2:016x}")
}

/// Populates both per-variant [`ImportVariant::existing_matches`] and top-level
/// [`SniffResult::existing_matches`] against `library`.
pub fn populate_existing_matches(sniff: &mut SniffResult, library: &ModLibrary) {
    let top_name = sniff.display_name.clone();
    let mut aggregated: Vec<ExistingModMatch> = Vec::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();

    if let SniffOutcome::Ready { variants, .. } = &mut sniff.outcome {
        let single_variant = variants.len() == 1;
        for variant in variants.iter_mut() {
            let matches = detect_variant_matches(
                variant,
                if single_variant {
                    Some(&top_name)
                } else {
                    None
                },
                library,
            );
            for m in &matches {
                if seen_ids.insert(m.mod_id.clone()) {
                    aggregated.push(m.clone());
                }
            }
            variant.existing_matches = matches;
        }
    }

    sniff.existing_matches = aggregated;
}

/// Matches a single [`ImportVariant`] against existing records in [`ModLibrary`].
#[must_use]
pub fn detect_variant_matches(
    variant: &ImportVariant,
    top_display_name: Option<&str>,
    library: &ModLibrary,
) -> Vec<ExistingModMatch> {
    let mut incoming_names: BTreeSet<String> = BTreeSet::new();
    if let Some(top) = top_display_name {
        let norm_top = normalize_match_name(top);
        if !norm_top.is_empty() {
            incoming_names.insert(norm_top);
        }
    }
    let norm_label = normalize_match_name(&variant.label);
    if !norm_label.is_empty() {
        incoming_names.insert(norm_label);
    }

    let mut matches: Vec<(u8, ExistingModMatch)> = Vec::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();

    let mut push_match =
        |priority: u8, mod_id: String, display_name: String, reason: DuplicateMatchReason| {
            if seen_ids.insert(mod_id.clone()) {
                matches.push((
                    priority,
                    ExistingModMatch {
                        mod_id,
                        display_name,
                        reason,
                    },
                ));
            }
        };

    let incoming_fp = variant.content_fingerprint.as_deref();

    match &variant.metadata {
        VariantMetadata::Skin { vehicle_ids, .. } => {
            let mut incoming_deploy_folders: BTreeSet<String> = BTreeSet::new();
            let v_folder = sanitize_deploy_folder_name(&variant.label, "").to_ascii_lowercase();
            if !v_folder.is_empty() {
                incoming_deploy_folders.insert(v_folder);
            }
            if let Some(top) = top_display_name {
                let t_folder = sanitize_deploy_folder_name(top, "").to_ascii_lowercase();
                if !t_folder.is_empty() {
                    incoming_deploy_folders.insert(t_folder);
                }
            }
            let incoming_vehicles: BTreeSet<String> =
                vehicle_ids.iter().map(|v| v.to_ascii_lowercase()).collect();

            for rec in &library.skins {
                if let Some(fp) = incoming_fp
                    && compute_dir_fingerprint(&rec.stored_path, ModKind::Skin).as_deref()
                        == Some(fp)
                {
                    push_match(
                        0,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::IdenticalContent,
                    );
                    continue;
                }
                let rec_norm = normalize_match_name(&rec.display_name);
                if !rec_norm.is_empty() && incoming_names.contains(&rec_norm) {
                    push_match(
                        1,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameDisplayName,
                    );
                    continue;
                }
                let rec_folder = rec.effective_deploy_folder().to_ascii_lowercase();
                if incoming_deploy_folders.contains(&rec_folder) {
                    push_match(
                        2,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameDeployFolder,
                    );
                    continue;
                }
                let shares_vehicle = rec
                    .vehicle_ids
                    .iter()
                    .any(|vid| incoming_vehicles.contains(&vid.to_ascii_lowercase()));
                if shares_vehicle
                    && incoming_names
                        .iter()
                        .any(|inc| names_are_similar(inc, &rec_norm))
                {
                    push_match(
                        3,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameVehicleAndSimilarName,
                    );
                }
            }
        }
        VariantMetadata::Sound { bank_files, .. } => {
            let incoming_banks: BTreeSet<String> =
                bank_files.iter().map(|b| b.to_ascii_lowercase()).collect();
            let total_incoming = incoming_banks.len();

            for rec in &library.sounds {
                if let Some(fp) = incoming_fp
                    && compute_dir_fingerprint(&rec.stored_path, ModKind::Sound).as_deref()
                        == Some(fp)
                {
                    push_match(
                        0,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::IdenticalContent,
                    );
                    continue;
                }
                let rec_norm = normalize_match_name(&rec.display_name);
                if !rec_norm.is_empty() && incoming_names.contains(&rec_norm) {
                    push_match(
                        1,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameDisplayName,
                    );
                    continue;
                }
                if total_incoming > 0 {
                    let shared = rec
                        .bank_files
                        .iter()
                        .filter(|b| incoming_banks.contains(&b.to_ascii_lowercase()))
                        .count();
                    if shared > 0 && shared * 2 >= total_incoming {
                        push_match(
                            2,
                            rec.id.clone(),
                            rec.display_name.clone(),
                            DuplicateMatchReason::HighBankOverlap {
                                shared_banks: shared,
                                total_incoming_banks: total_incoming,
                            },
                        );
                    }
                }
            }
        }
        VariantMetadata::Sight {
            blk_files,
            has_usersights_structure,
            ..
        } => {
            let incoming_blks: BTreeSet<String> = if *has_usersights_structure {
                BTreeSet::new()
            } else {
                blk_files
                    .iter()
                    .map(|b| file_name_str(b).to_ascii_lowercase())
                    .collect()
            };

            for rec in &library.sights {
                if let Some(fp) = incoming_fp
                    && compute_dir_fingerprint(&rec.stored_path, ModKind::Sight).as_deref()
                        == Some(fp)
                {
                    push_match(
                        0,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::IdenticalContent,
                    );
                    continue;
                }
                let rec_norm = normalize_match_name(&rec.display_name);
                if !rec_norm.is_empty() && incoming_names.contains(&rec_norm) {
                    push_match(
                        1,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameDisplayName,
                    );
                    continue;
                }
                if !incoming_blks.is_empty()
                    && !rec.has_usersights_structure
                    && rec
                        .blk_files
                        .iter()
                        .any(|b| incoming_blks.contains(&file_name_str(b).to_ascii_lowercase()))
                {
                    push_match(
                        2,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameSightBlk,
                    );
                }
            }
        }
        VariantMetadata::Hangar { entry_blk, .. } => {
            let incoming_entry = entry_blk.to_ascii_lowercase();

            for rec in &library.hangars {
                if let Some(fp) = incoming_fp
                    && compute_dir_fingerprint(&rec.stored_path, ModKind::Hangar).as_deref()
                        == Some(fp)
                {
                    push_match(
                        0,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::IdenticalContent,
                    );
                    continue;
                }
                let rec_norm = normalize_match_name(&rec.display_name);
                if !rec_norm.is_empty() && incoming_names.contains(&rec_norm) {
                    push_match(
                        1,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameDisplayName,
                    );
                    continue;
                }
                if rec.entry_blk.to_ascii_lowercase() == incoming_entry {
                    push_match(
                        2,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameHangarEntryBlk,
                    );
                }
            }
        }
        VariantMetadata::Mission { mission_blks, .. } => {
            let incoming_blks: BTreeSet<String> = mission_blks
                .iter()
                .map(|b| b.to_ascii_lowercase())
                .collect();

            for rec in &library.missions {
                if let Some(fp) = incoming_fp
                    && compute_dir_fingerprint(&rec.stored_path, ModKind::Mission).as_deref()
                        == Some(fp)
                {
                    push_match(
                        0,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::IdenticalContent,
                    );
                    continue;
                }
                let rec_norm = normalize_match_name(&rec.display_name);
                if !rec_norm.is_empty() && incoming_names.contains(&rec_norm) {
                    push_match(
                        1,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameDisplayName,
                    );
                    continue;
                }
                if rec
                    .mission_blks
                    .iter()
                    .any(|b| incoming_blks.contains(&b.to_ascii_lowercase()))
                {
                    push_match(
                        2,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameMissionBlk,
                    );
                }
            }
        }
        VariantMetadata::Localization { .. } => {
            for rec in &library.locs {
                let rec_norm = normalize_match_name(&rec.display_name);
                if !rec_norm.is_empty() && incoming_names.contains(&rec_norm) {
                    push_match(
                        1,
                        rec.id.clone(),
                        rec.display_name.clone(),
                        DuplicateMatchReason::SameDisplayName,
                    );
                }
            }
        }
    }

    matches.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.display_name.cmp(&b.1.display_name))
            .then_with(|| a.1.mod_id.cmp(&b.1.mod_id))
    });
    matches.into_iter().map(|(_, m)| m).collect()
}

/// Matches a sniffed [`SniffResult`] against existing records in [`ModLibrary`] to surface
/// potential duplicates or older versions eligible for in-place replacement.
#[must_use]
pub fn detect_existing_matches(sniff: &SniffResult, library: &ModLibrary) -> Vec<ExistingModMatch> {
    let mut copy = sniff.clone();
    populate_existing_matches(&mut copy, library);
    copy.existing_matches
}

fn normalize_match_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space && !out.is_empty() {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_owned()
}

fn strip_version_tokens(norm: &str) -> Vec<&str> {
    norm.split_whitespace()
        .filter(|tok| {
            if tok.chars().all(|c| c.is_ascii_digit()) {
                return false;
            }
            if let Some(rest) = tok.strip_prefix('v')
                && !rest.is_empty()
                && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
            {
                return false;
            }
            true
        })
        .collect()
}

fn names_are_similar(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let ta = strip_version_tokens(a);
    let tb = strip_version_tokens(b);
    if ta.is_empty() || tb.is_empty() {
        return false;
    }
    if ta == tb {
        return true;
    }
    let sa: BTreeSet<&str> = ta.into_iter().collect();
    let sb: BTreeSet<&str> = tb.into_iter().collect();
    let shared = sa.intersection(&sb).count();
    let min_len = sa.len().min(sb.len());
    shared >= 2 || (min_len == 1 && shared == 1 && sa.len().max(sb.len()) <= 2)
}

fn collect_referenced_skin_textures_lower(
    skin_blks: &[(&ExtractedFile, &SkinBlkInfo)],
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, info) in skin_blks {
        for tex in &info.referenced_textures {
            let base = tex
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(tex)
                .trim()
                .trim_end_matches('*')
                .to_ascii_lowercase();
            if !base.is_empty() {
                out.insert(base);
            }
        }
    }
    out
}

pub(crate) fn find_preview_image_file<'a>(
    all_files: &'a [ExtractedFile],
    dir: &str,
    excluded_filenames_lower: &BTreeSet<String>,
) -> Option<&'a ExtractedFile> {
    let mut candidates: Vec<&ExtractedFile> = all_files
        .iter()
        .filter(|f| {
            let in_scope = if dir.is_empty() {
                true
            } else {
                f.relative_path
                    .strip_prefix(dir)
                    .is_some_and(|r| r.starts_with('/'))
            };
            if !in_scope {
                return false;
            }
            let fname_lower = file_name_str(&f.relative_path).to_ascii_lowercase();
            if excluded_filenames_lower.contains(&fname_lower) {
                return false;
            }
            fname_lower.ends_with(".png")
                || fname_lower.ends_with(".jpg")
                || fname_lower.ends_with(".jpeg")
                || fname_lower.ends_with(".webp")
        })
        .collect();

    candidates.sort_by_key(|f| {
        let fname = file_name_str(&f.relative_path).to_ascii_lowercase();
        let rank = if fname.starts_with("preview.")
            || fname.starts_with("cover.")
            || fname.starts_with("screenshot.")
            || fname.starts_with("thumb.")
            || fname.starts_with("thumbnail.")
        {
            0u8
        } else if fname.starts_with("icon.") {
            1u8
        } else {
            2u8
        };
        let depth = f.relative_path.matches('/').count();
        (rank, depth, fname)
    });

    candidates.first().copied()
}

fn find_preview_image(
    all_files: &[ExtractedFile],
    dir: &str,
    excluded_filenames_lower: &BTreeSet<String>,
) -> Option<String> {
    find_preview_image_file(all_files, dir, excluded_filenames_lower)
        .map(|f| f.relative_path.clone())
}

fn read_bundled_preview_bytes(
    all_files: &[ExtractedFile],
    preferred_rel: Option<&str>,
    allow_root_fallback: bool,
    excluded_filenames_lower: &BTreeSet<String>,
) -> Option<Vec<u8>> {
    let file = preferred_rel
        .and_then(|rel| all_files.iter().find(|f| f.relative_path == rel))
        .or_else(|| {
            if allow_root_fallback {
                find_preview_image_file(all_files, "", excluded_filenames_lower)
            } else {
                None
            }
        })?;
    if file.byte_size == 0 || file.byte_size > MAX_SNIFF_PREVIEW_BYTES as u64 {
        return None;
    }
    let bytes = fs::read(&file.disk_path).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_SNIFF_PREVIEW_BYTES {
        return None;
    }
    Some(bytes)
}

pub(crate) fn derive_source_display_name(path: &Path) -> String {
    if path.is_dir() {
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Imported Mod")
            .trim()
            .to_string()
    } else {
        path.file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("Imported Mod")
            .trim()
            .to_string()
    }
}

fn path_to_forward_slashes(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}
