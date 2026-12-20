use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{BlkKind, SightBlkInfo, SkinBlkInfo, classify_blk_bytes};
use wingman_config::{LocParadigm, SightScope, SoundDomainTag};
use wingman_loc::{LocError, inspect_loc_directory};

use crate::archive::{
    ArchiveFormat, ExtractBudget, ExtractedFile, ExtractedSource, extract_source,
};
use crate::error::ModsError;
use crate::sound::classify_bank_domains;

/// Supported War Thunder managed mod category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModKind {
    Skin,
    Sound,
    Sight,
    Localization,
}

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

/// Complete structured inspection result for an archive, folder, or single file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SniffResult {
    pub source_path: PathBuf,
    pub display_name: String,
    pub format: ArchiveFormat,
    pub outcome: SniffOutcome,
    pub warnings: Vec<SniffWarning>,
    pub total_files: usize,
    pub total_bytes: u64,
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
    let extracted = extract_source(path, budget)?;
    Ok(sniff_extracted(&extracted))
}

/// Runs content-based disambiguation on an already extracted [`ExtractedSource`].
pub fn sniff_extracted(extracted: &ExtractedSource) -> SniffResult {
    let display_name = derive_source_display_name(&extracted.source_path);
    let mut warnings = Vec::new();

    if let Some(inner) = &extracted.unwrapped_nested_archive {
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

    // Classify `.blk` files cleanly (with smart cap for huge UserSights packs like #7706 with 4,103 .blks).
    let classified_blks = classify_blks_smart(&blk_files);

    // Priority 2: Hangar `.blk` (e.g. `#3133`, `#9069`) -> Unsupported(Hangar)
    if let Some((file, _)) = classified_blks
        .iter()
        .find(|(_, kind)| matches!(kind, BlkKind::Hangar(_)))
    {
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome: SniffOutcome::Unsupported {
                kind: UnsupportedKind::Hangar,
                detail: format!("Detected custom hangar definition: {}", file.relative_path),
            },
            warnings,
            total_files,
            total_bytes,
        };
    }

    // Priority 3: Mission / TestDrive `.blk` (even if `usr_*.csv` is present! e.g. `#7190`, `#677`)
    if let Some((file, _)) = classified_blks
        .iter()
        .find(|(_, kind)| matches!(kind, BlkKind::Mission(_)))
    {
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome: SniffOutcome::Unsupported {
                kind: UnsupportedKind::MissionOrTestDrive,
                detail: format!(
                    "Detected custom mission / test-drive definition: {}",
                    file.relative_path
                ),
            },
            warnings,
            total_files,
            total_bytes,
        };
    }

    // Priority 4: Sound / Voice Mod (`.bank` files present)
    if !bank_files.is_empty() {
        let (variants, mutually_exclusive) =
            build_sound_variants(&display_name, &bank_files, &extracted.files);
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome: SniffOutcome::Ready {
                kind: ModKind::Sound,
                variants,
                mutually_exclusive,
            },
            warnings,
            total_files,
            total_bytes,
        };
    }

    // Priority 5: Skin (`.blk` with `BlkKind::Skin`)
    let skin_blks: Vec<(&ExtractedFile, &SkinBlkInfo)> = classified_blks
        .iter()
        .filter_map(|(f, k)| match k {
            BlkKind::Skin(info) => Some((*f, info)),
            _ => None,
        })
        .collect();

    if !skin_blks.is_empty() {
        let variants =
            build_skin_variants(&display_name, &skin_blks, &extracted.files, &mut warnings);
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome: SniffOutcome::Ready {
                kind: ModKind::Skin,
                variants,
                mutually_exclusive: false,
            },
            warnings,
            total_files,
            total_bytes,
        };
    }

    // Priority 6: Sight (`.blk` with `BlkKind::Sight`)
    let sight_blks: Vec<(&ExtractedFile, &SightBlkInfo)> = classified_blks
        .iter()
        .filter_map(|(f, k)| match k {
            BlkKind::Sight(info) => Some((*f, info)),
            _ => None,
        })
        .collect();

    if !sight_blks.is_empty() {
        let variant = build_sight_variant(&display_name, &blk_files, &sight_blks, &mut warnings);
        return SniffResult {
            source_path: extracted.source_path.clone(),
            display_name,
            format: extracted.format,
            outcome: SniffOutcome::Ready {
                kind: ModKind::Sight,
                variants: vec![variant],
                mutually_exclusive: false,
            },
            warnings,
            total_files,
            total_bytes,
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
        };
    }

    // Priority 7: Localization (`localization.blk` or non-mission `.csv` via `wingman-loc`)
    if has_localization_blk || !csv_files.is_empty() {
        match inspect_loc_directory(&extracted.root_dir) {
            Ok(detected) => {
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
                let final_display_name = detected
                    .pack_json
                    .as_ref()
                    .and_then(|p| p.name.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(display_name);
                return SniffResult {
                    source_path: extracted.source_path.clone(),
                    display_name: final_display_name,
                    format: extracted.format,
                    outcome: SniffOutcome::Ready {
                        kind: ModKind::Localization,
                        variants,
                        mutually_exclusive,
                    },
                    warnings,
                    total_files,
                    total_bytes,
                };
            }
            Err(LocError::OnlyMissionCsvsFound { count }) => {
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
                };
            }
            Err(_) => {}
        }
    }

    SniffResult {
        source_path: extracted.source_path.clone(),
        display_name,
        format: extracted.format,
        outcome: SniffOutcome::Unrecognized,
        warnings,
        total_files,
        total_bytes,
    }
}

/// Classifies `.blk` files while avoiding redundant parsing of thousands of identical-tree sight
/// files (such as `#7706`'s 4,103 `.blk`s inside `Usersights/`).
fn classify_blks_smart<'a>(blk_files: &[&'a ExtractedFile]) -> Vec<(&'a ExtractedFile, BlkKind)> {
    const MAX_SAMPLE_IN_LARGE_PACK: usize = 64;

    let mut results = Vec::new();
    let is_large = blk_files.len() > MAX_SAMPLE_IN_LARGE_PACK;

    // For large packs, prioritize top-level / non-usersights / hangar / mission / localization .blks first,
    // plus a representative sample of usersights .blks.
    let mut sampled_usersights = 0usize;
    let mut sampled_other = 0usize;

    for &file in blk_files {
        let lower = file.relative_path.to_ascii_lowercase();
        let is_in_usersights = has_usersights_segment(&lower);
        let is_priority_name = lower.contains("hangar")
            || lower.contains("mission")
            || lower.ends_with("localization.blk");

        if is_large && !is_priority_name {
            if is_in_usersights {
                if sampled_usersights >= 32 {
                    continue;
                }
                sampled_usersights += 1;
            } else {
                if sampled_other >= MAX_SAMPLE_IN_LARGE_PACK {
                    continue;
                }
                sampled_other += 1;
            }
        }

        if let Ok(bytes) = fs::read(&file.disk_path) {
            let kind = classify_blk_bytes(&bytes, Some(&file.relative_path));
            let is_hangar = matches!(kind, BlkKind::Hangar(_));
            results.push((file, kind));
            // Hangar is highest priority among BLKs; no need to parse hundreds more.
            if is_hangar && is_large {
                break;
            }
        }
    }

    results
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

    let root_preview = find_preview_image(all_files, "");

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
            let preview = find_preview_image(all_files, &dir).or_else(|| root_preview.clone());

            let label = dir
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(display_name)
                .to_string();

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
            });
        }
        return (variants, true);
    }

    // Single sound mod (possibly inside a single wrapper dir or non-overlapping subdirs).
    let common_dir = if by_dir.len() == 1 {
        by_dir.keys().next().cloned().unwrap_or_default()
    } else {
        String::new()
    };

    let mut banks: Vec<String> = bank_files
        .iter()
        .map(|f| file_name_str(&f.relative_path).to_string())
        .collect();
    banks.sort_by_key(|b| b.to_ascii_lowercase());
    banks.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    let domain_tags = classify_bank_domains(&banks);
    let byte_size: u64 = bank_files.iter().map(|f| f.byte_size).sum();
    let preview = find_preview_image(all_files, &common_dir).or(root_preview);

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
    };
    (vec![variant], false)
}

fn build_skin_variants(
    display_name: &str,
    skin_blks: &[(&ExtractedFile, &SkinBlkInfo)],
    all_files: &[ExtractedFile],
    warnings: &mut Vec<SniffWarning>,
) -> Vec<ImportVariant> {
    // Group skin `.blk` files by their immediate directory.
    let mut by_dir: BTreeMap<String, Vec<(&ExtractedFile, &SkinBlkInfo)>> = BTreeMap::new();
    for &(file, info) in skin_blks {
        let dir = parent_rel_dir(&file.relative_path);
        by_dir.entry(dir).or_default().push((file, info));
    }

    let multi_skin = by_dir.len() > 1;
    let mut variants = Vec::with_capacity(by_dir.len());

    for (idx, (dir, blks)) in by_dir.into_iter().enumerate() {
        let variant_id = format!("skin-{idx}");
        // Files belonging to this skin folder (same directory or children).
        let dir_files: Vec<&ExtractedFile> = all_files
            .iter()
            .filter(|f| is_file_in_dir(&f.relative_path, &dir))
            .collect();

        let mut available_filenames_lower: BTreeSet<String> = BTreeSet::new();
        let mut available_stems_lower: BTreeSet<String> = BTreeSet::new();
        let mut texture_files = Vec::new();
        for f in &dir_files {
            let fname = file_name_str(&f.relative_path);
            let lower = fname.to_ascii_lowercase();
            available_filenames_lower.insert(lower.clone());
            if let Some((stem, ext)) = lower.rsplit_once('.')
                && (ext == "dds" || ext == "tga")
            {
                texture_files.push(fname.to_string());
                available_stems_lower.insert(stem.to_string());
            }
        }
        texture_files.sort_by_key(|s| s.to_ascii_lowercase());

        let mut vehicle_ids = Vec::new();
        let mut blk_names = Vec::new();
        let mut missing_textures = Vec::new();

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
                if !texture_exists_in_skin_dir(
                    tex,
                    &available_filenames_lower,
                    &available_stems_lower,
                ) && !missing_textures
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
        let preview = find_preview_image(all_files, &dir);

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
        });
    }

    variants
}

fn texture_exists_in_skin_dir(
    referenced: &str,
    filenames_lower: &BTreeSet<String>,
    texture_stems_lower: &BTreeSet<String>,
) -> bool {
    let base = referenced
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(referenced)
        .trim()
        .trim_end_matches('*')
        .to_ascii_lowercase();
    if base.is_empty() {
        return true;
    }
    if filenames_lower.contains(&base) {
        return true;
    }
    // WT `.blk` files often write `foo.tga` while shipping `foo.dds` (or vice versa), or omit extension.
    let stem = base
        .strip_suffix(".dds")
        .or_else(|| base.strip_suffix(".tga"))
        .unwrap_or(&base);
    texture_stems_lower.contains(stem)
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
    }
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
                });
                idx += 1;
            }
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
    };

    (vec![variant], false)
}

fn has_usersights_segment(lower_rel: &str) -> bool {
    lower_rel
        .split('/')
        .any(|seg| seg.eq_ignore_ascii_case("usersights"))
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

fn find_preview_image(all_files: &[ExtractedFile], dir: &str) -> Option<String> {
    let mut candidates: Vec<&str> = all_files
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
            let lower = f.relative_path.to_ascii_lowercase();
            lower.ends_with(".png")
                || lower.ends_with(".jpg")
                || lower.ends_with(".jpeg")
                || lower.ends_with(".webp")
        })
        .map(|f| f.relative_path.as_str())
        .collect();

    candidates.sort_by_key(|p| {
        let fname = file_name_str(p).to_ascii_lowercase();
        let rank = if fname.starts_with("preview.") || fname.starts_with("cover.") {
            0u8
        } else if fname.starts_with("icon.") {
            1u8
        } else {
            2u8
        };
        (rank, fname)
    });

    candidates.first().map(|s| (*s).to_string())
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
