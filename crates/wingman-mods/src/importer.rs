use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use wingman_config::{
    DataPaths, DeploymentLedger, HangarRecord, LocModRecord, LocParadigm, MissionRecord,
    ModLibrary, SightRecord, SightScope, SkinRecord, SoundModRecord, normalize_ledger_key,
};
use wingman_game::GamePaths;
use wingman_loc::{
    CsvTable, extract_modular_overlay, extract_pack_json_overlay, import_csv_as_overlay,
    inspect_loc_directory,
};
use wingman_sys::is_same_volume;

use crate::archive::{ExtractBudget, ExtractedSource, extract_source, extract_source_in_dir};
use crate::error::ModsError;
use crate::preview::{MAX_PREVIEW_INPUT_BYTES, save_preview_from_bytes};
use crate::sight::{normalize_sight_scope, patch_sight_dir_match_exp_class};
use crate::skin::{compute_skin_dds_summary, unique_skin_deploy_folder_name};
use crate::sniff::{
    ImportVariant, ModKind, SniffOutcome, SniffResult, SniffWarning, VariantMetadata,
    collect_hangar_payload_files, collect_mission_payload_files, find_preview_image_file,
    sniff_extracted,
};

static REPLACE_STAGE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Options controlling how a sniffed archive, directory, or file is imported into the managed
/// library.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportOptions {
    /// Variant IDs chosen by the user. When empty, imports all variants with
    /// `selected_by_default == true`.
    #[serde(default)]
    pub selected_variant_ids: Vec<String>,
    /// Optional display name override (applied when importing a single variant).
    #[serde(default)]
    pub display_name_override: Option<String>,
    /// Optional sight scope override (e.g. binding a bare sight `.blk` to specific vehicles).
    #[serde(default)]
    pub sight_scope_override: Option<SightScope>,
    /// When `true` and importing a bare sight `.blk` targeting [`SightScope::AllTanks`],
    /// automatically injects standard ground `matchExpClass` entries into `.blk` files lacking
    /// them so War Thunder surfaces the sight under `UserSights/all_tanks/`.
    #[serde(default)]
    pub auto_add_match_exp_class: bool,
    /// Optional official `<WT_ROOT>/lang/` directory used to extract minimal diffs for Paradigm B/C/D
    /// localization packs.
    #[serde(default)]
    pub loc_base_lang_dir: Option<PathBuf>,
    /// Optional language column filter when importing Paradigm B/C/D localization packs.
    #[serde(default)]
    pub loc_languages: Option<Vec<String>>,
    /// Whether to also include unreferenced CSVs found inside Paradigm A modular subdirs.
    #[serde(default)]
    pub include_unreferenced_loc_csvs: bool,
    /// Optional current War Thunder client version recorded onto newly imported sound mods for
    /// future FMOD major-version compatibility reminders.
    #[serde(default)]
    pub current_game_version: Option<String>,
    /// Optional existing library mod ID to replace in-place (valid when importing a single variant
    /// of matching [`ModKind`]). Preserves ID, display name (unless overridden), preview image
    /// (unless incoming archive provides a fresh preview), favorite, tags, source URL, and all
    /// playset enablements / sound priority / sight target overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_existing_id: Option<String>,
}

/// Reference to a newly imported mod record registered in [`ModLibrary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportedMod {
    Skin(SkinRecord),
    Sound(SoundModRecord),
    Sight(SightRecord),
    Localization(LocModRecord),
    Hangar(HangarRecord),
    Mission(MissionRecord),
}

impl ImportedMod {
    /// Returns the mod's category.
    #[must_use]
    pub const fn kind(&self) -> ModKind {
        match self {
            Self::Skin(_) => ModKind::Skin,
            Self::Sound(_) => ModKind::Sound,
            Self::Sight(_) => ModKind::Sight,
            Self::Localization(_) => ModKind::Localization,
            Self::Hangar(_) => ModKind::Hangar,
            Self::Mission(_) => ModKind::Mission,
        }
    }

    /// Returns the mod's unique library ID.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Skin(r) => &r.id,
            Self::Sound(r) => &r.id,
            Self::Sight(r) => &r.id,
            Self::Localization(r) => &r.id,
            Self::Hangar(r) => &r.id,
            Self::Mission(r) => &r.id,
        }
    }

    /// Returns the mod's display name.
    #[must_use]
    pub fn display_name(&self) -> &str {
        match self {
            Self::Skin(r) => &r.display_name,
            Self::Sound(r) => &r.display_name,
            Self::Sight(r) => &r.display_name,
            Self::Localization(r) => &r.display_name,
            Self::Hangar(r) => &r.display_name,
            Self::Mission(r) => &r.display_name,
        }
    }
}

/// Result returned after committing an import into the managed library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub imported: Vec<ImportedMod>,
    pub warnings: Vec<SniffWarning>,
}

/// Extracts, sniffs, and imports selected variant(s) from `source_path` into `<data_paths>/library/`
/// and registers them in `library`.
pub fn import_from_path(
    source_path: &Path,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    options: &ImportOptions,
) -> Result<ImportReport, ModsError> {
    import_from_path_with_budget(
        source_path,
        data_paths,
        library,
        options,
        ExtractBudget::default(),
    )
}

/// Same as [`import_from_path`] with an explicit [`ExtractBudget`].
pub fn import_from_path_with_budget(
    source_path: &Path,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    options: &ImportOptions,
    budget: ExtractBudget,
) -> Result<ImportReport, ModsError> {
    data_paths.ensure_dirs()?;
    let staging_dir = data_paths.library_dir().join(".staging");
    let extracted = extract_source_in_dir(source_path, Some(&staging_dir), budget)?;
    let sniffed = sniff_extracted(&extracted);
    let report = import_from_extracted(&extracted, &sniffed, data_paths, library, options)?;
    drop(extracted);
    let _ = fs::remove_dir(&staging_dir);
    Ok(report)
}

/// Imports selected variant(s) from an already extracted and sniffed [`ExtractedSource`] into
/// `<data_paths>/library/` and registers them in `library`, performing zero second extraction and
/// zero second sniffing.
///
/// When `extracted` owns a temporary staging directory on the same volume as
/// `<data_paths>/library/` and a single variant is being imported, files/subtrees are moved into
/// the library via `std::fs::rename` (0-byte copy) with transparent fallback to `std::fs::copy`.
pub fn import_from_extracted(
    extracted: &ExtractedSource,
    sniffed: &SniffResult,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    options: &ImportOptions,
) -> Result<ImportReport, ModsError> {
    data_paths.ensure_dirs()?;

    let (variants, warnings) = match &sniffed.outcome {
        SniffOutcome::Ready { variants, .. } => (variants.as_slice(), sniffed.warnings.clone()),
        SniffOutcome::Incomplete(reason) => {
            return Err(ModsError::InvalidImport(format!(
                "incomplete mod package: {reason:?}"
            )));
        }
        SniffOutcome::Unsupported { kind, detail } => {
            return Err(ModsError::InvalidImport(format!(
                "unsupported content ({kind:?}): {detail}"
            )));
        }
        SniffOutcome::Rejected(reason) => {
            return Err(ModsError::InvalidImport(format!(
                "rejected package: {reason:?}"
            )));
        }
        SniffOutcome::Unrecognized => {
            return Err(ModsError::InvalidImport(
                "no recognized War Thunder mod content found".to_string(),
            ));
        }
    };

    let selected: Vec<&ImportVariant> = if options.selected_variant_ids.is_empty() {
        variants.iter().filter(|v| v.selected_by_default).collect()
    } else {
        let wanted: BTreeSet<&str> = options
            .selected_variant_ids
            .iter()
            .map(String::as_str)
            .collect();
        variants
            .iter()
            .filter(|v| wanted.contains(v.id.as_str()))
            .collect()
    };

    if selected.is_empty() {
        return Err(ModsError::InvalidImport(
            "no valid import variants selected".to_string(),
        ));
    }

    let imported_at = unix_timestamp_secs();
    let single_selection = selected.len() == 1;
    let allow_move = extracted.is_temp_staged()
        && single_selection
        && is_same_volume(&extracted.root_dir, &data_paths.library_dir()).unwrap_or(false);
    let replace_target_id = options
        .replace_existing_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(target_id) = replace_target_id {
        if !single_selection {
            return Err(ModsError::InvalidImport(
                "replace_existing_id requires selecting exactly one import variant".to_owned(),
            ));
        }
        let target_kind = selected[0].kind;
        let exists = match target_kind {
            ModKind::Skin => library.get_skin(target_id).is_some(),
            ModKind::Sound => library.get_sound(target_id).is_some(),
            ModKind::Sight => library.get_sight(target_id).is_some(),
            ModKind::Localization => library.get_loc(target_id).is_some(),
            ModKind::Hangar => library.get_hangar(target_id).is_some(),
            ModKind::Mission => library.get_mission(target_id).is_some(),
        };
        if !exists {
            return Err(ModsError::NotFound(format!(
                "cannot replace missing {target_kind:?} mod '{target_id}'"
            )));
        }
    }

    let previews_dir = data_paths.previews_dir();
    let mut imported = Vec::with_capacity(selected.len());

    for variant in selected {
        let explicit_name_override = if single_selection {
            options
                .display_name_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        let default_display_name = explicit_name_override.unwrap_or(&variant.label).to_string();

        let record = match &variant.metadata {
            VariantMetadata::Skin {
                vehicle_ids,
                blk_files,
                missing_textures,
                preview_image: variant_preview,
                ..
            } => {
                let existing = replace_target_id.and_then(|id| library.get_skin(id).cloned());
                let (id, display_name, deploy_folder, dest_dir) = if let Some(prev) = &existing {
                    let name = explicit_name_override
                        .map(str::to_owned)
                        .unwrap_or_else(|| prev.display_name.clone());
                    let deploy = prev
                        .deploy_folder_name
                        .clone()
                        .unwrap_or_else(|| prev.effective_deploy_folder().to_owned());
                    (prev.id.clone(), name, deploy, prev.stored_path.clone())
                } else {
                    let id = generate_unique_mod_id(
                        "skin",
                        &default_display_name,
                        existing_skin_ids(library),
                    );
                    let deploy_folder = unique_skin_deploy_folder_name(
                        &default_display_name,
                        &existing_skin_deploy_folders(library),
                        &id,
                    );
                    let dest_dir = data_paths.skins_dir().join(&id);
                    (id, default_display_name, deploy_folder, dest_dir)
                };

                // Read any bundled preview BEFORE moving files out of staging.
                let bundled_preview_bytes = read_bundled_preview_bytes_from_extracted(
                    extracted,
                    variant_preview.as_deref(),
                    single_selection,
                );

                let byte_size = if existing.is_some() {
                    stage_and_replace_dir(&dest_dir, |stage| {
                        copy_variant_tree(extracted, &variant.relative_root, stage, allow_move)
                    })?
                } else {
                    copy_variant_tree(extracted, &variant.relative_root, &dest_dir, allow_move)?
                };

                let (preview_image, preview_dimensions) = save_or_fallback_preview(
                    bundled_preview_bytes.as_deref(),
                    &previews_dir,
                    ModKind::Skin,
                    &id,
                    existing
                        .as_ref()
                        .map(|p| (p.preview_image.clone(), p.preview_dimensions))
                        .unwrap_or((None, None)),
                );
                let dds_summary = compute_skin_dds_summary(&dest_dir);

                let rec = SkinRecord {
                    id,
                    display_name,
                    stored_path: dest_dir,
                    byte_size,
                    imported_at,
                    deploy_folder_name: Some(deploy_folder),
                    vehicle_ids: vehicle_ids.clone(),
                    blk_files: blk_files.clone(),
                    missing_textures: missing_textures.clone(),
                    preview_image,
                    preview_dimensions,
                    favorite: existing.as_ref().is_some_and(|p| p.favorite),
                    tags: existing
                        .as_ref()
                        .map(|p| p.tags.clone())
                        .unwrap_or_default(),
                    source_url: existing.as_ref().and_then(|p| p.source_url.clone()),
                    dds_summary,
                };
                library.upsert_skin(rec.clone());
                ImportedMod::Skin(rec)
            }
            VariantMetadata::Sound {
                bank_files,
                domain_tags,
                preview_image: variant_preview,
            } => {
                let existing = replace_target_id.and_then(|id| library.get_sound(id).cloned());
                let (id, display_name, dest_dir) = if let Some(prev) = &existing {
                    let name = explicit_name_override
                        .map(str::to_owned)
                        .unwrap_or_else(|| prev.display_name.clone());
                    (prev.id.clone(), name, prev.stored_path.clone())
                } else {
                    let id = generate_unique_mod_id(
                        "sound",
                        &default_display_name,
                        existing_sound_ids(library),
                    );
                    let dest_dir = data_paths.sounds_dir().join(&id);
                    (id, default_display_name, dest_dir)
                };

                let bundled_preview_bytes = read_bundled_preview_bytes_from_extracted(
                    extracted,
                    variant_preview.as_deref(),
                    true,
                );

                let byte_size = if existing.is_some() {
                    stage_and_replace_dir(&dest_dir, |stage| {
                        copy_sound_variant(extracted, &variant.relative_root, stage, allow_move)
                    })?
                } else {
                    copy_sound_variant(extracted, &variant.relative_root, &dest_dir, allow_move)?
                };

                let (preview_image, preview_dimensions) = save_or_fallback_preview(
                    bundled_preview_bytes.as_deref(),
                    &previews_dir,
                    ModKind::Sound,
                    &id,
                    existing
                        .as_ref()
                        .map(|p| (p.preview_image.clone(), p.preview_dimensions))
                        .unwrap_or((None, None)),
                );

                let fmod_format_version = bank_files.iter().find_map(|name| {
                    crate::sound::inspect_fmod_bank_header(&dest_dir.join(name))
                        .and_then(|info| info.format_version)
                });
                let locales = crate::sound::classify_bank_locales(bank_files);
                let has_masterbank = crate::sound::has_masterbank(bank_files);

                let rec = SoundModRecord {
                    id,
                    display_name,
                    stored_path: dest_dir,
                    byte_size,
                    imported_at,
                    bank_files: bank_files.clone(),
                    domain_tags: domain_tags.clone(),
                    verified_game_version: options.current_game_version.clone(),
                    preview_image,
                    preview_dimensions,
                    favorite: existing.as_ref().is_some_and(|p| p.favorite),
                    tags: existing
                        .as_ref()
                        .map(|p| p.tags.clone())
                        .unwrap_or_default(),
                    source_url: existing.as_ref().and_then(|p| p.source_url.clone()),
                    fmod_format_version,
                    locales,
                    has_masterbank,
                };
                library.upsert_sound(rec.clone());
                ImportedMod::Sound(rec)
            }
            VariantMetadata::Sight {
                blk_files,
                suggested_scope,
                has_usersights_structure,
                ..
            } => {
                let existing = replace_target_id.and_then(|id| library.get_sight(id).cloned());
                let (id, display_name, dest_dir) = if let Some(prev) = &existing {
                    let name = explicit_name_override
                        .map(str::to_owned)
                        .unwrap_or_else(|| prev.display_name.clone());
                    (prev.id.clone(), name, prev.stored_path.clone())
                } else {
                    let id = generate_unique_mod_id(
                        "sight",
                        &default_display_name,
                        existing_sight_ids(library),
                    );
                    let dest_dir = data_paths.sights_dir().join(&id);
                    (id, default_display_name, dest_dir)
                };

                let scope = if *has_usersights_structure {
                    suggested_scope.clone()
                } else if let Some(override_scope) = options.sight_scope_override.clone() {
                    normalize_sight_scope(override_scope)
                } else if let Some(prev) = &existing
                    && !prev.has_usersights_structure
                {
                    prev.scope.clone()
                } else {
                    normalize_sight_scope(suggested_scope.clone())
                };

                let bundled_preview_bytes =
                    read_bundled_preview_bytes_from_extracted(extracted, None, true);

                let mut byte_size = if existing.is_some() {
                    stage_and_replace_dir(&dest_dir, |stage| {
                        copy_sight_variant(
                            extracted,
                            &variant.relative_root,
                            *has_usersights_structure,
                            blk_files,
                            stage,
                            allow_move,
                        )
                    })?
                } else {
                    copy_sight_variant(
                        extracted,
                        &variant.relative_root,
                        *has_usersights_structure,
                        blk_files,
                        &dest_dir,
                        allow_move,
                    )?
                };
                if !*has_usersights_structure
                    && scope == SightScope::AllTanks
                    && options.auto_add_match_exp_class
                {
                    let patched = patch_sight_dir_match_exp_class(&dest_dir)?;
                    byte_size = patched.total_bytes;
                }
                let stored_blk_files = if *has_usersights_structure {
                    blk_files.clone()
                } else {
                    let mut names: Vec<String> = blk_files
                        .iter()
                        .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
                        .collect();
                    names.sort_by_key(|s| s.to_ascii_lowercase());
                    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                    names
                };

                let (preview_image, preview_dimensions) = save_or_fallback_preview(
                    bundled_preview_bytes.as_deref(),
                    &previews_dir,
                    ModKind::Sight,
                    &id,
                    existing
                        .as_ref()
                        .map(|p| (p.preview_image.clone(), p.preview_dimensions))
                        .unwrap_or((None, None)),
                );
                let preserved_targets = if *has_usersights_structure {
                    existing.as_ref().and_then(|p| p.selected_targets.clone())
                } else {
                    None
                };

                let rec = SightRecord {
                    id,
                    display_name,
                    stored_path: dest_dir,
                    byte_size,
                    imported_at,
                    blk_files: stored_blk_files,
                    scope,
                    has_usersights_structure: *has_usersights_structure,
                    selected_targets: preserved_targets,
                    preview_image,
                    preview_dimensions,
                    favorite: existing.as_ref().is_some_and(|p| p.favorite),
                    tags: existing
                        .as_ref()
                        .map(|p| p.tags.clone())
                        .unwrap_or_default(),
                    source_url: existing.as_ref().and_then(|p| p.source_url.clone()),
                };
                library.upsert_sight(rec.clone());
                ImportedMod::Sight(rec)
            }
            VariantMetadata::Localization {
                paradigm,
                selected_csv_rel_path,
                ..
            } => {
                let existing = replace_target_id.and_then(|id| library.get_loc(id).cloned());
                let (id, display_name, dest_dir) = if let Some(prev) = &existing {
                    let name = explicit_name_override
                        .map(str::to_owned)
                        .unwrap_or_else(|| prev.display_name.clone());
                    (prev.id.clone(), name, prev.stored_path.clone())
                } else {
                    let id = generate_unique_mod_id(
                        "loc",
                        &default_display_name,
                        existing_loc_ids(library),
                    );
                    let dest_dir = data_paths.loc_overlays_dir().join(&id);
                    (id, default_display_name, dest_dir)
                };
                fs::create_dir_all(&dest_dir).map_err(|e| ModsError::io(&dest_dir, e))?;
                let overlay_path = dest_dir.join("overlay.json");

                let overlay = build_loc_overlay(
                    &id,
                    &display_name,
                    *paradigm,
                    &variant.relative_root,
                    selected_csv_rel_path.as_deref(),
                    extracted,
                    options,
                )?;
                overlay.save_json(&overlay_path)?;
                let byte_size = fs::metadata(&overlay_path).map(|m| m.len()).unwrap_or(0);
                let rec = overlay.to_mod_record(dest_dir, byte_size, imported_at);
                library.upsert_loc(rec.clone());
                ImportedMod::Localization(rec)
            }
            VariantMetadata::Hangar {
                entry_blk,
                mission_blk,
                has_custom_content,
                file_count,
            } => {
                let existing = replace_target_id.and_then(|id| library.get_hangar(id).cloned());
                let (id, display_name, dest_dir) = if let Some(prev) = &existing {
                    let name = explicit_name_override
                        .map(str::to_owned)
                        .unwrap_or_else(|| prev.display_name.clone());
                    (prev.id.clone(), name, prev.stored_path.clone())
                } else {
                    let id = generate_unique_mod_id(
                        "hangar",
                        &default_display_name,
                        existing_hangar_ids(library),
                    );
                    let dest_dir = data_paths.hangars_dir().join(&id);
                    (id, default_display_name, dest_dir)
                };

                let bundled_preview_bytes =
                    read_bundled_preview_bytes_from_extracted(extracted, None, true);

                let hangar_root = path_to_forward(&variant.relative_root);
                let payload = collect_hangar_payload_files(
                    &extracted.files,
                    &hangar_root,
                    entry_blk,
                    mission_blk.as_deref(),
                );
                let byte_size = if existing.is_some() {
                    stage_and_replace_dir(&dest_dir, |stage| {
                        copy_mapped_payload(&payload, stage, allow_move)
                    })?
                } else {
                    copy_mapped_payload(&payload, &dest_dir, allow_move)?
                };

                let (preview_image, preview_dimensions) = save_or_fallback_preview(
                    bundled_preview_bytes.as_deref(),
                    &previews_dir,
                    ModKind::Hangar,
                    &id,
                    existing
                        .as_ref()
                        .map(|p| (p.preview_image.clone(), p.preview_dimensions))
                        .unwrap_or((None, None)),
                );

                let rec = HangarRecord {
                    id,
                    display_name,
                    stored_path: dest_dir,
                    byte_size,
                    imported_at,
                    entry_blk: entry_blk.clone(),
                    mission_blk: mission_blk.clone(),
                    has_custom_content: *has_custom_content,
                    file_count: *file_count,
                    preview_image,
                    preview_dimensions,
                    favorite: existing.as_ref().is_some_and(|p| p.favorite),
                    tags: existing
                        .as_ref()
                        .map(|p| p.tags.clone())
                        .unwrap_or_default(),
                    source_url: existing.as_ref().and_then(|p| p.source_url.clone()),
                };
                library.upsert_hangar(rec.clone());
                ImportedMod::Hangar(rec)
            }
            VariantMetadata::Mission {
                mission_blks,
                has_loc_csv,
                has_custom_content,
                file_count,
            } => {
                let existing = replace_target_id.and_then(|id| library.get_mission(id).cloned());
                let (id, display_name, dest_dir) = if let Some(prev) = &existing {
                    let name = explicit_name_override
                        .map(str::to_owned)
                        .unwrap_or_else(|| prev.display_name.clone());
                    (prev.id.clone(), name, prev.stored_path.clone())
                } else {
                    let id = generate_unique_mod_id(
                        "mission",
                        &default_display_name,
                        existing_mission_ids(library),
                    );
                    let dest_dir = data_paths.missions_dir().join(&id);
                    (id, default_display_name, dest_dir)
                };

                let bundled_preview_bytes =
                    read_bundled_preview_bytes_from_extracted(extracted, None, true);

                let payload =
                    collect_mission_payload_for_variant(&extracted.files, &variant.relative_root);
                let byte_size = if existing.is_some() {
                    stage_and_replace_dir(&dest_dir, |stage| {
                        copy_mapped_payload(&payload, stage, allow_move)
                    })?
                } else {
                    copy_mapped_payload(&payload, &dest_dir, allow_move)?
                };

                let (preview_image, preview_dimensions) = save_or_fallback_preview(
                    bundled_preview_bytes.as_deref(),
                    &previews_dir,
                    ModKind::Mission,
                    &id,
                    existing
                        .as_ref()
                        .map(|p| (p.preview_image.clone(), p.preview_dimensions))
                        .unwrap_or((None, None)),
                );

                let rec = MissionRecord {
                    id,
                    display_name,
                    stored_path: dest_dir,
                    byte_size,
                    imported_at,
                    mission_blks: mission_blks.clone(),
                    has_loc_csv: *has_loc_csv,
                    has_custom_content: *has_custom_content,
                    file_count: *file_count,
                    preview_image,
                    preview_dimensions,
                    favorite: existing.as_ref().is_some_and(|p| p.favorite),
                    tags: existing
                        .as_ref()
                        .map(|p| p.tags.clone())
                        .unwrap_or_default(),
                    source_url: existing.as_ref().and_then(|p| p.source_url.clone()),
                };
                library.upsert_mission(rec.clone());
                ImportedMod::Mission(rec)
            }
        };

        imported.push(record);
    }

    Ok(ImportReport { imported, warnings })
}

/// Extracted localization pack payload ready for 3-way diff preview against base & workspace.
#[derive(Debug, Clone)]
pub struct ExtractedLocPackForDiff {
    /// Human-readable pack display name.
    pub pack_name: String,
    /// Detected localization packaging paradigm (A / B / C / D).
    pub paradigm: LocParadigm,
    /// All selectable localization variants discovered inside the pack.
    pub variants: Vec<ImportVariant>,
    /// Variant ID currently extracted into `patches`.
    pub selected_variant_id: String,
    /// Whether variants are mutually exclusive.
    pub mutually_exclusive: bool,
    /// Security / structural warnings from sniffing (e.g. stripped executables, unreferenced CSVs).
    pub warnings: Vec<SniffWarning>,
    /// Raw extracted patches (`target_csv -> key -> language -> value`) preserving `\t` and `U+200B`.
    pub patches: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
}

/// Safely extracts and parses a localization archive, folder, or standalone `.csv` file for
/// 3-way diff review without mutating the library or `<WT_ROOT>`.
pub fn extract_loc_pack_for_diff(
    source_path: &Path,
    selected_variant_id: Option<&str>,
    include_unreferenced_loc_csvs: bool,
) -> Result<ExtractedLocPackForDiff, ModsError> {
    let extracted = extract_source(source_path, ExtractBudget::default())?;
    let sniffed = sniff_extracted(&extracted);
    extract_loc_pack_for_diff_from_extracted(
        &extracted,
        &sniffed,
        selected_variant_id,
        include_unreferenced_loc_csvs,
    )
}

/// Builds a 3-way localization diff preview directly from an already extracted and sniffed
/// [`ExtractedSource`], eliminating duplicate archive extraction and CSV inspection.
pub fn extract_loc_pack_for_diff_from_extracted(
    extracted: &ExtractedSource,
    sniffed: &SniffResult,
    selected_variant_id: Option<&str>,
    include_unreferenced_loc_csvs: bool,
) -> Result<ExtractedLocPackForDiff, ModsError> {
    let (variants, mutually_exclusive, warnings) = match &sniffed.outcome {
        SniffOutcome::Ready {
            kind: ModKind::Localization,
            variants,
            mutually_exclusive,
        } => (
            variants.as_slice(),
            *mutually_exclusive,
            sniffed.warnings.clone(),
        ),
        SniffOutcome::Ready { kind, .. } => {
            return Err(ModsError::InvalidImport(format!(
                "expected localization pack, detected {kind:?}"
            )));
        }
        SniffOutcome::Incomplete(reason) => {
            return Err(ModsError::InvalidImport(format!(
                "incomplete mod package: {reason:?}"
            )));
        }
        SniffOutcome::Unsupported { kind, detail } => {
            return Err(ModsError::InvalidImport(format!(
                "unsupported content ({kind:?}): {detail}"
            )));
        }
        SniffOutcome::Rejected(reason) => {
            return Err(ModsError::InvalidImport(format!(
                "rejected package: {reason:?}"
            )));
        }
        SniffOutcome::Unrecognized => {
            return Err(ModsError::InvalidImport(
                "no recognized War Thunder localization content found".to_string(),
            ));
        }
    };

    let chosen = selected_variant_id
        .and_then(|wanted| variants.iter().find(|v| v.id == wanted))
        .or_else(|| variants.iter().find(|v| v.selected_by_default))
        .or_else(|| variants.first())
        .ok_or_else(|| ModsError::InvalidImport("no localization variant found".to_string()))?;

    let (paradigm, selected_csv_rel_path) = match &chosen.metadata {
        VariantMetadata::Localization {
            paradigm,
            selected_csv_rel_path,
            ..
        } => (*paradigm, selected_csv_rel_path.as_deref()),
        _ => {
            return Err(ModsError::InvalidImport(
                "selected variant is not localization metadata".to_string(),
            ));
        }
    };

    let opts = ImportOptions {
        include_unreferenced_loc_csvs,
        ..ImportOptions::default()
    };
    let overlay = build_loc_overlay(
        "diff-preview",
        &chosen.label,
        paradigm,
        &chosen.relative_root,
        selected_csv_rel_path,
        extracted,
        &opts,
    )?;

    let pack_name = if variants.len() > 1 {
        format!("{} ({})", sniffed.display_name, chosen.label)
    } else if !overlay.name.trim().is_empty() {
        overlay.name.clone()
    } else {
        sniffed.display_name.clone()
    };

    Ok(ExtractedLocPackForDiff {
        pack_name,
        paradigm,
        variants: variants.to_vec(),
        selected_variant_id: chosen.id.clone(),
        mutually_exclusive,
        warnings,
        patches: overlay.patches,
    })
}

/// Scans `<WT_ROOT>/UserSkins/` for pre-existing player skin folders that are NOT yet tracked in
/// `ledger` and safely copies (adopts) them into WT-Wingman's managed library without deleting or
/// modifying any files inside `<WT_ROOT>/UserSkins/`.
pub fn scan_and_adopt_user_skins(
    game_paths: &GamePaths,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    ledger: &DeploymentLedger,
) -> Result<Vec<SkinRecord>, ModsError> {
    let user_skins = game_paths.user_skins_dir();
    if !user_skins.is_dir() {
        return Ok(Vec::new());
    }
    data_paths.ensure_dirs()?;

    let mut entries: Vec<PathBuf> = fs::read_dir(&user_skins)
        .map_err(|e| ModsError::io(&user_skins, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    let managed = ledger.managed_path_set();
    let mut adopted = Vec::new();
    for entry in entries {
        if !entry.is_dir() {
            continue;
        }
        let Some(folder_name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let rel = PathBuf::from("UserSkins").join(folder_name);
        if managed.contains(&normalize_ledger_key(&rel)) {
            continue;
        }

        // Skip if a skin with the exact same display name is already adopted.
        if library
            .skins
            .iter()
            .any(|s| s.display_name.eq_ignore_ascii_case(folder_name))
        {
            continue;
        }

        let Ok(report) = import_from_path(&entry, data_paths, library, &ImportOptions::default())
        else {
            continue;
        };
        for item in report.imported {
            if let ImportedMod::Skin(rec) = item {
                adopted.push(rec);
            }
        }
    }

    Ok(adopted)
}

/// Scans an effective `UserSights/` directory for pre-existing player sight folders or standalone
/// `.blk` files not yet tracked in `ledger` and safely copies them into the managed library
/// without deleting or modifying anything in `UserSights/`.
pub fn scan_and_adopt_user_sights(
    effective_sights_dir: &Path,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    ledger: &DeploymentLedger,
) -> Result<Vec<SightRecord>, ModsError> {
    if !effective_sights_dir.is_dir() {
        return Ok(Vec::new());
    }
    data_paths.ensure_dirs()?;

    let mut entries: Vec<PathBuf> = fs::read_dir(effective_sights_dir)
        .map_err(|e| ModsError::io(effective_sights_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    let managed = ledger.managed_path_set();
    let mut adopted = Vec::new();
    for entry in entries {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if entry.is_dir() {
            let dir_rel = PathBuf::from("UserSights").join(name);
            if managed.contains(&normalize_ledger_key(&dir_rel)) {
                continue;
            }
            let mut blk_children: Vec<PathBuf> = fs::read_dir(&entry)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("blk"))
                })
                .collect();
            blk_children.sort();

            for blk in blk_children {
                let Some(fname) = blk.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let ledger_rel = PathBuf::from("UserSights").join(name).join(fname);
                if managed.contains(&normalize_ledger_key(&ledger_rel)) {
                    continue;
                }
                let stem = blk.file_stem().and_then(|s| s.to_str()).unwrap_or(fname);
                let label = if name.eq_ignore_ascii_case("all_tanks") {
                    stem.to_owned()
                } else {
                    format!("{name} - {stem}")
                };
                if library
                    .sights
                    .iter()
                    .any(|s| s.display_name.eq_ignore_ascii_case(&label))
                {
                    continue;
                }
                let scope = if name.eq_ignore_ascii_case("all_tanks") {
                    SightScope::AllTanks
                } else {
                    SightScope::Vehicles(vec![name.to_owned()])
                };
                let opts = ImportOptions {
                    display_name_override: Some(label),
                    sight_scope_override: Some(scope),
                    ..ImportOptions::default()
                };
                if let Ok(report) = import_from_path(&blk, data_paths, library, &opts) {
                    for item in report.imported {
                        if let ImportedMod::Sight(rec) = item {
                            adopted.push(rec);
                        }
                    }
                }
            }
        }
    }

    Ok(adopted)
}

/// Scans `<WT_ROOT>/sound/mod/` for pre-existing `.bank` files not tracked in `ledger` and adopts
/// them as a single clean managed sound pack without deleting or modifying `<WT_ROOT>`.
pub fn scan_and_adopt_sound_mods(
    game_paths: &GamePaths,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    ledger: &DeploymentLedger,
    current_game_version: Option<String>,
) -> Result<Vec<SoundModRecord>, ModsError> {
    let sound_mod_dir = game_paths.sound_mod_dir();
    if !sound_mod_dir.is_dir() {
        return Ok(Vec::new());
    }
    data_paths.ensure_dirs()?;

    let mut unmanaged_banks: Vec<(String, PathBuf)> = Vec::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(&sound_mod_dir)
        .map_err(|e| ModsError::io(&sound_mod_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    let managed = ledger.managed_path_set();
    for entry in entries {
        if !entry.is_file() {
            continue;
        }
        let Some(fname) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !fname.to_ascii_lowercase().ends_with(".bank") {
            continue;
        }
        let ledger_rel = PathBuf::from("sound").join("mod").join(fname);
        if managed.contains(&normalize_ledger_key(&ledger_rel)) {
            continue;
        }
        unmanaged_banks.push((fname.to_owned(), entry));
    }

    if unmanaged_banks.is_empty() {
        return Ok(Vec::new());
    }

    let display_name = "sound/mod (Adopted)".to_owned();
    if library
        .sounds
        .iter()
        .any(|s| s.display_name.eq_ignore_ascii_case(&display_name))
    {
        return Ok(Vec::new());
    }

    let id = generate_unique_mod_id("sound", &display_name, existing_sound_ids(library));
    let dest_dir = data_paths.sounds_dir().join(&id);
    fs::create_dir_all(&dest_dir).map_err(|e| ModsError::io(&dest_dir, e))?;

    let mut bank_files = Vec::with_capacity(unmanaged_banks.len());
    let mut total_bytes = 0u64;
    for (fname, src) in unmanaged_banks {
        let dst = dest_dir.join(&fname);
        let copied = fs::copy(&src, &dst).map_err(|e| ModsError::io(&dst, e))?;
        total_bytes = total_bytes.saturating_add(copied);
        bank_files.push(fname);
    }
    bank_files.sort_by_key(|b| b.to_ascii_lowercase());
    let domain_tags = crate::sound::classify_bank_domains(&bank_files);
    let fmod_format_version = bank_files.iter().find_map(|name| {
        crate::sound::inspect_fmod_bank_header(&dest_dir.join(name))
            .and_then(|info| info.format_version)
    });
    let locales = crate::sound::classify_bank_locales(&bank_files);
    let has_masterbank = crate::sound::has_masterbank(&bank_files);
    let rec = SoundModRecord {
        id,
        display_name,
        stored_path: dest_dir,
        byte_size: total_bytes,
        imported_at: unix_timestamp_secs(),
        bank_files,
        domain_tags,
        verified_game_version: current_game_version,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: Vec::new(),
        source_url: None,
        fmod_format_version,
        locales,
        has_masterbank,
    };
    library.upsert_sound(rec.clone());
    Ok(vec![rec])
}

/// Scans `<WT_ROOT>/UserMissions/` for pre-existing player mission `.blk` files or folders not
/// tracked in `ledger` and safely copies them into the managed library without touching `<WT_ROOT>`.
pub fn scan_and_adopt_user_missions(
    game_paths: &GamePaths,
    data_paths: &DataPaths,
    library: &mut ModLibrary,
    ledger: &DeploymentLedger,
) -> Result<Vec<MissionRecord>, ModsError> {
    let missions_dir = game_paths.user_missions_dir();
    if !missions_dir.is_dir() {
        return Ok(Vec::new());
    }
    data_paths.ensure_dirs()?;

    let mut entries: Vec<PathBuf> = fs::read_dir(&missions_dir)
        .map_err(|e| ModsError::io(&missions_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    let managed = ledger.managed_path_set();
    let managed_mission_roots: HashSet<String> = managed
        .iter()
        .filter_map(|key| key.strip_prefix("usermissions/"))
        .filter_map(|rest| rest.split('/').next())
        .map(str::to_owned)
        .collect();

    let mut adopted = Vec::new();
    for entry in entries {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let rel = PathBuf::from("UserMissions").join(name);
        if managed.contains(&normalize_ledger_key(&rel))
            || managed_mission_roots.contains(&name.to_ascii_lowercase())
        {
            continue;
        }
        let is_mission_file = entry.is_file()
            && entry
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("blk"));
        if !entry.is_dir() && !is_mission_file {
            continue;
        }
        let display_stem = if entry.is_file() {
            entry.file_stem().and_then(|s| s.to_str()).unwrap_or(name)
        } else {
            name
        };
        if library
            .missions
            .iter()
            .any(|m| m.display_name.eq_ignore_ascii_case(display_stem))
        {
            continue;
        }
        if let Ok(report) = import_from_path(&entry, data_paths, library, &ImportOptions::default())
        {
            for item in report.imported {
                if let ImportedMod::Mission(rec) = item {
                    adopted.push(rec);
                }
            }
        }
    }

    Ok(adopted)
}

/// Inspects `<game_root>/config.blk` for an active custom `hangarBlk` setting, locates
/// `<game_root>/<hangar>.blk` (plus optional referenced `hangarMission` `.blk`, `customLevelMap`,
/// and `content/pkg_local/` files if present), and safely copies them into
/// `<library_root>/hangars/<id>/` without modifying `<game_root>`.
///
/// Returns `Ok(None)` when no custom `hangarBlk` is configured, the referenced `.blk` does not
/// exist, or an equivalent hangar (`entry_blk` match) is already registered in `existing_library`.
pub fn scan_and_adopt_hangar(
    game_root: &Path,
    library_root: &Path,
    existing_library: &ModLibrary,
) -> Result<Option<HangarRecord>, ModsError> {
    let config_blk_path = game_root.join("config.blk");
    if !config_blk_path.is_file() {
        return Ok(None);
    }

    let raw_cfg = fs::read(&config_blk_path).map_err(|e| ModsError::io(&config_blk_path, e))?;
    let Ok(decoded_cfg) = wingman_blk::decode_blk_bytes(&raw_cfg) else {
        return Ok(None);
    };
    let Ok(switches) = wingman_blk::read_config_switches(&decoded_cfg.text) else {
        return Ok(None);
    };
    let Some(raw_hangar_blk) = switches
        .hangar_blk
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };

    let normalized_entry = raw_hangar_blk.replace('\\', "/");
    let Ok(clean_entry_rel) = wingman_config::validate_relative_path(Path::new(&normalized_entry))
    else {
        return Ok(None);
    };
    let entry_blk_rel = path_to_forward(&clean_entry_rel);
    let entry_src = game_root.join(&clean_entry_rel);
    if !entry_src.is_file() {
        return Ok(None);
    }

    if existing_library
        .hangars
        .iter()
        .any(|h| h.entry_blk.eq_ignore_ascii_case(&entry_blk_rel))
    {
        return Ok(None);
    }

    let mut files_to_copy: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    files_to_copy.insert(
        entry_blk_rel.to_ascii_lowercase(),
        (entry_src.clone(), entry_blk_rel.clone()),
    );

    let mut mission_blk: Option<String> = None;
    if let Ok(entry_bytes) = fs::read(&entry_src)
        && let wingman_blk::BlkKind::Hangar(info) =
            wingman_blk::classify_blk_bytes(&entry_bytes, Some(&entry_blk_rel))
    {
        if let Some(raw_mission) = info
            .hangar_mission
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let norm = raw_mission.replace('\\', "/");
            if let Ok(clean_rel) = wingman_config::validate_relative_path(Path::new(&norm)) {
                let mission_src = game_root.join(&clean_rel);
                if mission_src.is_file() {
                    let rel_str = path_to_forward(&clean_rel);
                    mission_blk = Some(rel_str.clone());
                    files_to_copy.insert(rel_str.to_ascii_lowercase(), (mission_src, rel_str));
                }
            }
        }

        if let Some(raw_level) = info
            .level
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let norm = raw_level.replace('\\', "/");
            if norm.to_ascii_lowercase().starts_with("content/pkg_local/")
                && let Ok(clean_rel) = wingman_config::validate_relative_path(Path::new(&norm))
            {
                let level_src = game_root.join(&clean_rel);
                if level_src.is_file() {
                    let rel_str = path_to_forward(&clean_rel);
                    files_to_copy.insert(rel_str.to_ascii_lowercase(), (level_src, rel_str));
                }
            }
        }

        if let Some(raw_map) = info
            .custom_level_map
            .as_deref()
            .map(|s| s.trim().trim_end_matches('*'))
            .filter(|s| !s.is_empty())
        {
            let norm = raw_map.replace('\\', "/");
            if let Ok(clean_rel) = wingman_config::validate_relative_path(Path::new(&norm)) {
                let map_src = game_root.join(&clean_rel);
                if map_src.is_file() {
                    let rel_str = path_to_forward(&clean_rel);
                    files_to_copy.insert(rel_str.to_ascii_lowercase(), (map_src, rel_str));
                }
            }
        }
    }

    // Include any custom `content/pkg_local/` assets present inside `<WT_ROOT>` without mutating it.
    let pkg_local_dir = game_root.join("content").join("pkg_local");
    if pkg_local_dir.is_dir() {
        let mut pkg_files = Vec::new();
        collect_adopt_files_recursive(&pkg_local_dir, &mut pkg_files)?;
        for src in pkg_files {
            if let Ok(rel) = src.strip_prefix(game_root) {
                let rel_str = path_to_forward(rel);
                files_to_copy
                    .entry(rel_str.to_ascii_lowercase())
                    .or_insert((src, rel_str));
            }
        }
    }

    let display_name = clean_entry_rel
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&entry_blk_rel)
        .to_owned();

    let id = generate_unique_mod_id(
        "hangar",
        &display_name,
        existing_hangar_ids(existing_library),
    );
    let dest_dir = library_root.join("hangars").join(&id);
    fs::create_dir_all(&dest_dir).map_err(|e| ModsError::io(&dest_dir, e))?;

    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(dest_dir.clone());
    let mut byte_size = 0u64;
    let mut file_count = 0usize;
    let mut has_custom_content = false;

    for (src, rel_str) in files_to_copy.into_values() {
        if rel_str.to_ascii_lowercase().starts_with("content/") {
            has_custom_content = true;
        }
        let dst = dest_dir.join(rel_str.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = dst.parent() {
            ensure_parent_dir(parent, &mut created_dirs)?;
        }
        let copied = fs::copy(&src, &dst).map_err(|e| ModsError::io(&dst, e))?;
        byte_size = byte_size.saturating_add(copied);
        file_count += 1;
    }

    Ok(Some(HangarRecord {
        id,
        display_name,
        stored_path: dest_dir,
        byte_size,
        imported_at: unix_timestamp_secs(),
        entry_blk: entry_blk_rel,
        mission_blk,
        has_custom_content,
        file_count,
        preview_image: None,
        preview_dimensions: None,
        favorite: false,
        tags: Vec::new(),
        source_url: None,
    }))
}

fn collect_adopt_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ModsError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| ModsError::io(dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        let meta = fs::symlink_metadata(&path).map_err(|e| ModsError::io(&path, e))?;
        if meta.is_dir() {
            collect_adopt_files_recursive(&path, out)?;
        } else if meta.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn build_loc_overlay(
    id: &str,
    display_name: &str,
    paradigm: LocParadigm,
    variant_rel_root: &Path,
    selected_csv_rel_path: Option<&str>,
    extracted: &ExtractedSource,
    options: &ImportOptions,
) -> Result<wingman_loc::LocOverlay, ModsError> {
    let detected = if let Some(cached) = extracted.cached_loc_pack() {
        cached.clone()
    } else {
        let parsed = inspect_loc_directory(&extracted.root_dir)?;
        extracted.cache_loc_pack(parsed.clone());
        parsed
    };
    let langs_slice = options.loc_languages.as_deref();

    match paradigm {
        LocParadigm::ModularBlkOverlay => {
            if let Some((blk_path, files)) =
                detected.extra_modular_blks.iter().find(|(blk_path, _)| {
                    let blk_dir = blk_path.parent().unwrap_or(&extracted.root_dir);
                    blk_dir
                        .strip_prefix(&extracted.root_dir)
                        .unwrap_or_else(|_| Path::new(""))
                        == variant_rel_root
                })
            {
                let mut scoped = detected.clone();
                scoped.root_dir = blk_path
                    .parent()
                    .unwrap_or(&extracted.root_dir)
                    .to_path_buf();
                scoped.localization_blk = Some(blk_path.clone());
                scoped.modular_csv_files = files.clone();
                scoped.unreferenced_modular_csvs.clear();
                Ok(extract_modular_overlay(
                    id,
                    display_name,
                    &scoped,
                    options.include_unreferenced_loc_csvs,
                )?)
            } else {
                Ok(extract_modular_overlay(
                    id,
                    display_name,
                    &detected,
                    options.include_unreferenced_loc_csvs,
                )?)
            }
        }
        LocParadigm::PackJsonBundle => Ok(extract_pack_json_overlay(
            id,
            display_name,
            &detected,
            options.loc_base_lang_dir.as_deref(),
            langs_slice,
        )?),
        LocParadigm::MultiVariantCsv => {
            let candidate = if let Some(wanted_rel) = selected_csv_rel_path {
                detected
                    .csv_candidates
                    .iter()
                    .find(|c| {
                        c.path
                            .strip_prefix(&extracted.root_dir)
                            .ok()
                            .is_some_and(|p| p.to_string_lossy().replace('\\', "/") == wanted_rel)
                    })
                    .or_else(|| detected.csv_candidates.first())
            } else {
                detected.csv_candidates.first()
            }
            .ok_or_else(|| ModsError::InvalidImport("no CSV candidate found".to_string()))?;

            let table = CsvTable::parse_file(&candidate.path)?;
            let base_table = load_base_csv_table(
                options.loc_base_lang_dir.as_deref(),
                &candidate.inferred_target,
            )?;

            Ok(import_csv_as_overlay(
                id,
                display_name,
                LocParadigm::MultiVariantCsv,
                &candidate.inferred_target,
                &table,
                base_table.as_ref(),
                langs_slice,
            ))
        }
        LocParadigm::FullCsvReplacement | LocParadigm::CustomOverlay => {
            let mut merged = wingman_loc::LocOverlay::new(id, display_name, paradigm);
            for cand in &detected.csv_candidates {
                let table = CsvTable::parse_file(&cand.path)?;
                let base_table = load_base_csv_table(
                    options.loc_base_lang_dir.as_deref(),
                    &cand.inferred_target,
                )?;
                let single = import_csv_as_overlay(
                    id,
                    display_name,
                    paradigm,
                    &cand.inferred_target,
                    &table,
                    base_table.as_ref(),
                    langs_slice,
                );
                for (target, entries) in single.patches {
                    let slot = merged.patches.entry(target).or_default();
                    for (k, langs) in entries {
                        let kslot = slot.entry(k).or_default();
                        for (lang, val) in langs {
                            kslot.insert(lang, val);
                        }
                    }
                }
            }
            Ok(merged)
        }
    }
}

fn load_base_csv_table(
    base_dir: Option<&Path>,
    target_csv: &str,
) -> Result<Option<CsvTable>, ModsError> {
    let Some(dir) = base_dir else {
        return Ok(None);
    };
    let path = dir.join(target_csv);
    if !path.is_file() {
        return Ok(None);
    }
    Ok(Some(CsvTable::parse_file(&path)?))
}

fn ensure_parent_dir(parent: &Path, created_dirs: &mut HashSet<PathBuf>) -> Result<(), ModsError> {
    if !created_dirs.contains(parent) {
        fs::create_dir_all(parent).map_err(|e| ModsError::io(parent, e))?;
        created_dirs.insert(parent.to_path_buf());
    }
    Ok(())
}

fn transfer_file(
    src: &Path,
    dst: &Path,
    expected_bytes: u64,
    allow_move: bool,
) -> Result<u64, ModsError> {
    if allow_move && fs::rename(src, dst).is_ok() {
        return Ok(expected_bytes);
    }
    fs::copy(src, dst).map_err(|e| ModsError::io(dst, e))
}

fn copy_variant_tree(
    extracted: &ExtractedSource,
    rel_root: &Path,
    dest_dir: &Path,
    allow_move: bool,
) -> Result<u64, ModsError> {
    let prefix = path_to_forward(rel_root);

    // Zero-copy whole-subtree move when staging lives on the same volume as the managed library.
    if allow_move && !prefix.is_empty() && !dest_dir.exists() {
        let src_dir = extracted.root_dir.join(rel_root);
        if src_dir.is_dir() {
            if let Some(parent) = dest_dir.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent).map_err(|e| ModsError::io(parent, e))?;
            }
            if fs::rename(&src_dir, dest_dir).is_ok() {
                let total_bytes: u64 = extracted
                    .files
                    .iter()
                    .filter(|f| {
                        f.relative_path
                            .strip_prefix(&prefix)
                            .is_some_and(|r| r.starts_with('/'))
                    })
                    .map(|f| f.byte_size)
                    .sum();
                return Ok(total_bytes);
            }
        }
    }

    fs::create_dir_all(dest_dir).map_err(|e| ModsError::io(dest_dir, e))?;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(dest_dir.to_path_buf());
    let mut total_bytes = 0u64;

    for f in &extracted.files {
        let sub_rel = if prefix.is_empty() {
            f.relative_path.as_str()
        } else if let Some(rest) = f
            .relative_path
            .strip_prefix(&prefix)
            .and_then(|r| r.strip_prefix('/'))
        {
            rest
        } else {
            continue;
        };

        let target = dest_dir.join(sub_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            ensure_parent_dir(parent, &mut created_dirs)?;
        }
        let transferred = transfer_file(&f.disk_path, &target, f.byte_size, allow_move)?;
        total_bytes = total_bytes.saturating_add(transferred);
    }

    Ok(total_bytes)
}

fn copy_sound_variant(
    extracted: &ExtractedSource,
    rel_root: &Path,
    dest_dir: &Path,
    allow_move: bool,
) -> Result<u64, ModsError> {
    fs::create_dir_all(dest_dir).map_err(|e| ModsError::io(dest_dir, e))?;
    let prefix = path_to_forward(rel_root);
    let mut total_bytes = 0u64;

    for f in &extracted.files {
        if !f.relative_path.to_ascii_lowercase().ends_with(".bank") {
            continue;
        }
        let in_variant = if prefix.is_empty() {
            true
        } else {
            f.relative_path
                .strip_prefix(&prefix)
                .is_some_and(|r| r.starts_with('/'))
        };
        if !in_variant {
            continue;
        }

        let fname = f
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(&f.relative_path);
        let target = dest_dir.join(fname);
        let transferred = transfer_file(&f.disk_path, &target, f.byte_size, allow_move)?;
        total_bytes = total_bytes.saturating_add(transferred);
    }

    Ok(total_bytes)
}

/// Stages a replacement mod directory into a sibling temporary directory and swaps it atomically
/// into `dest_dir`, rolling back if the final rename fails.
fn stage_and_replace_dir(
    dest_dir: &Path,
    stage_fn: impl FnOnce(&Path) -> Result<u64, ModsError>,
) -> Result<u64, ModsError> {
    let parent = dest_dir.parent().ok_or_else(|| {
        ModsError::InvalidImport(format!("invalid destination dir: {}", dest_dir.display()))
    })?;
    fs::create_dir_all(parent).map_err(|e| ModsError::io(parent, e))?;

    let base_name = dest_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("mod");
    let pid = std::process::id();
    let seq = REPLACE_STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let stage_dir = parent.join(format!(".stage-{base_name}-{pid}-{seq}"));
    let backup_dir = parent.join(format!(".old-{base_name}-{pid}-{seq}"));

    let byte_size = match stage_fn(&stage_dir) {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(err);
        }
    };

    let had_existing = dest_dir.exists();
    if had_existing && let Err(err) = fs::rename(dest_dir, &backup_dir) {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(ModsError::io(dest_dir, err));
    }

    if let Err(err) = fs::rename(&stage_dir, dest_dir) {
        if had_existing {
            let _ = fs::rename(&backup_dir, dest_dir);
        }
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(ModsError::io(dest_dir, err));
    }

    if had_existing {
        let _ = fs::remove_dir_all(&backup_dir);
    }
    Ok(byte_size)
}

fn read_bundled_preview_bytes_from_extracted(
    extracted: &ExtractedSource,
    variant_preview_rel: Option<&str>,
    allow_root_fallback: bool,
) -> Option<Vec<u8>> {
    let empty_excluded = BTreeSet::new();
    let file = variant_preview_rel
        .and_then(|rel| extracted.files.iter().find(|f| f.relative_path == rel))
        .or_else(|| {
            if allow_root_fallback {
                find_preview_image_file(&extracted.files, "", &empty_excluded)
            } else {
                None
            }
        })?;

    if file.byte_size == 0 || file.byte_size > MAX_PREVIEW_INPUT_BYTES as u64 {
        return None;
    }
    fs::read(&file.disk_path).ok()
}

fn save_or_fallback_preview(
    raw_bytes: Option<&[u8]>,
    previews_dir: &Path,
    kind: ModKind,
    mod_id: &str,
    fallback_existing: (Option<String>, Option<[u32; 2]>),
) -> (Option<String>, Option<[u32; 2]>) {
    if let Some(bytes) = raw_bytes
        && let Ok(saved) = save_preview_from_bytes(previews_dir, kind, mod_id, bytes)
    {
        return (Some(saved.rel_path), Some(saved.dimensions));
    }
    fallback_existing
}

fn copy_sight_variant(
    extracted: &ExtractedSource,
    rel_root: &Path,
    has_usersights_structure: bool,
    allowed_blks: &[String],
    dest_dir: &Path,
    allow_move: bool,
) -> Result<u64, ModsError> {
    fs::create_dir_all(dest_dir).map_err(|e| ModsError::io(dest_dir, e))?;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(dest_dir.to_path_buf());
    let prefix = path_to_forward(rel_root);
    let allowed_set: HashSet<String> = allowed_blks
        .iter()
        .map(|p| p.to_ascii_lowercase())
        .collect();
    let mut total_bytes = 0u64;

    for f in &extracted.files {
        if !f.relative_path.to_ascii_lowercase().ends_with(".blk") {
            continue;
        }

        let target = if has_usersights_structure {
            let sub_rel = if prefix.is_empty() {
                f.relative_path.as_str()
            } else if let Some(rest) = f
                .relative_path
                .strip_prefix(&prefix)
                .and_then(|r| r.strip_prefix('/'))
            {
                rest
            } else {
                continue;
            };
            if !allowed_set.is_empty() && !allowed_set.contains(&sub_rel.to_ascii_lowercase()) {
                continue;
            }
            dest_dir.join(sub_rel.replace('/', std::path::MAIN_SEPARATOR_STR))
        } else {
            if !allowed_set.is_empty()
                && !allowed_set.contains(&f.relative_path.to_ascii_lowercase())
            {
                continue;
            }
            let fname = f
                .relative_path
                .rsplit('/')
                .next()
                .unwrap_or(&f.relative_path);
            dest_dir.join(fname)
        };

        if let Some(parent) = target.parent() {
            ensure_parent_dir(parent, &mut created_dirs)?;
        }
        let transferred = transfer_file(&f.disk_path, &target, f.byte_size, allow_move)?;
        total_bytes = total_bytes.saturating_add(transferred);
    }

    Ok(total_bytes)
}

fn collect_mission_payload_for_variant<'a>(
    all_files: &'a [crate::archive::ExtractedFile],
    relative_root: &Path,
) -> Vec<(&'a crate::archive::ExtractedFile, String)> {
    let prefix = path_to_forward(relative_root);
    if prefix.is_empty()
        || all_files.iter().any(|f| {
            f.relative_path
                .split('/')
                .any(|seg| seg.eq_ignore_ascii_case("usermissions"))
        })
    {
        return collect_mission_payload_files(all_files).1;
    }
    let mut out = Vec::new();
    for f in all_files {
        let Some(sub) = f
            .relative_path
            .strip_prefix(&prefix)
            .and_then(|r| r.strip_prefix('/'))
        else {
            continue;
        };
        let lower = sub.to_ascii_lowercase();
        if !sub.contains('/')
            && (lower.ends_with(".txt")
                || lower.ends_with(".md")
                || lower.ends_with(".url")
                || lower.ends_with(".lnk"))
        {
            continue;
        }
        out.push((f, sub.to_string()));
    }
    out.sort_by_key(|a| a.1.to_ascii_lowercase());
    out
}

fn copy_mapped_payload(
    payload: &[(&crate::archive::ExtractedFile, String)],
    dest_dir: &Path,
    allow_move: bool,
) -> Result<u64, ModsError> {
    fs::create_dir_all(dest_dir).map_err(|e| ModsError::io(dest_dir, e))?;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(dest_dir.to_path_buf());
    let mut total_bytes = 0u64;

    for (src_file, mapped_rel) in payload {
        let target = dest_dir.join(mapped_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            ensure_parent_dir(parent, &mut created_dirs)?;
        }
        let transferred =
            transfer_file(&src_file.disk_path, &target, src_file.byte_size, allow_move)?;
        total_bytes = total_bytes.saturating_add(transferred);
    }

    Ok(total_bytes)
}

pub(crate) fn existing_skin_ids(lib: &ModLibrary) -> BTreeSet<String> {
    lib.skins.iter().map(|r| r.id.clone()).collect()
}

pub(crate) fn existing_skin_deploy_folders(lib: &ModLibrary) -> BTreeSet<String> {
    lib.skins
        .iter()
        .map(|r| r.effective_deploy_folder().to_ascii_lowercase())
        .collect()
}

pub(crate) fn existing_sound_ids(lib: &ModLibrary) -> BTreeSet<String> {
    lib.sounds.iter().map(|r| r.id.clone()).collect()
}

pub(crate) fn existing_sight_ids(lib: &ModLibrary) -> BTreeSet<String> {
    lib.sights.iter().map(|r| r.id.clone()).collect()
}

fn existing_loc_ids(lib: &ModLibrary) -> BTreeSet<String> {
    lib.locs.iter().map(|r| r.id.clone()).collect()
}

pub(crate) fn existing_hangar_ids(lib: &ModLibrary) -> BTreeSet<String> {
    lib.hangars.iter().map(|r| r.id.clone()).collect()
}

pub(crate) fn existing_mission_ids(lib: &ModLibrary) -> BTreeSet<String> {
    lib.missions.iter().map(|r| r.id.clone()).collect()
}

pub(crate) fn generate_unique_mod_id(
    prefix: &str,
    name: &str,
    existing: BTreeSet<String>,
) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() {
        format!("{prefix}-{}", unix_timestamp_secs())
    } else {
        let truncated: String = slug.chars().take(40).collect();
        format!("{prefix}-{}", truncated.trim_end_matches('-'))
    };

    if !existing.contains(&base) {
        return base;
    }
    for n in 2u32.. {
        let candidate = format!("{base}-{n}");
        if !existing.contains(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn path_to_forward(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn scan_and_adopt_hangar_adopts_entry_mission_and_pkg_local_without_mutating_game_root() {
        let tmp = TempDir::new().unwrap();
        let game_root = tmp.path().join("wt");
        let library_root = tmp.path().join("data/library");
        fs::create_dir_all(game_root.join("content/pkg_local/levels")).unwrap();
        fs::create_dir_all(&library_root).unwrap();

        let cfg = "hangarBlk:t=\"island_hangar.blk\"\n";
        fs::write(game_root.join("config.blk"), cfg).unwrap();

        let entry_blk = r#"
level:t = "content/pkg_local/levels/island.bin"
hangarMission:t = "island_hangar_mission.blk"
cameraPlanes:p2 = 0.1, 1000.0
"#;
        fs::write(game_root.join("island_hangar.blk"), entry_blk).unwrap();
        fs::write(
            game_root.join("island_hangar_mission.blk"),
            "mission_settings {}",
        )
        .unwrap();
        fs::write(
            game_root.join("content/pkg_local/levels/island.bin"),
            b"LEVEL_BIN_BYTES",
        )
        .unwrap();

        let mut lib = ModLibrary::default();
        let adopted = scan_and_adopt_hangar(&game_root, &library_root, &lib)
            .unwrap()
            .expect("should adopt configured custom hangar");

        assert_eq!(adopted.entry_blk, "island_hangar.blk");
        assert_eq!(
            adopted.mission_blk.as_deref(),
            Some("island_hangar_mission.blk")
        );
        assert!(adopted.has_custom_content);
        assert_eq!(adopted.file_count, 3);
        assert!(
            adopted
                .stored_path
                .starts_with(library_root.join("hangars"))
        );
        assert!(adopted.stored_path.join("island_hangar.blk").is_file());
        assert!(
            adopted
                .stored_path
                .join("island_hangar_mission.blk")
                .is_file()
        );
        assert!(
            adopted
                .stored_path
                .join("content/pkg_local/levels/island.bin")
                .is_file()
        );

        // Game root files must remain completely untouched.
        assert_eq!(
            fs::read_to_string(game_root.join("config.blk")).unwrap(),
            cfg
        );
        assert!(game_root.join("island_hangar.blk").is_file());
        assert!(game_root.join("island_hangar_mission.blk").is_file());
        assert!(
            game_root
                .join("content/pkg_local/levels/island.bin")
                .is_file()
        );

        // Idempotency: once registered in library, adopting again returns None.
        lib.upsert_hangar(adopted);
        let second = scan_and_adopt_hangar(&game_root, &library_root, &lib).unwrap();
        assert!(second.is_none());
    }

    #[test]
    fn scan_and_adopt_hangar_returns_none_when_unset_or_missing_or_unsafe() {
        let tmp = TempDir::new().unwrap();
        let game_root = tmp.path().join("wt");
        let library_root = tmp.path().join("data/library");
        fs::create_dir_all(&game_root).unwrap();
        fs::create_dir_all(&library_root).unwrap();
        let lib = ModLibrary::default();

        // Missing config.blk -> None
        assert!(
            scan_and_adopt_hangar(&game_root, &library_root, &lib)
                .unwrap()
                .is_none()
        );

        // No hangarBlk key -> None
        fs::write(game_root.join("config.blk"), "sound { enable_mod:b=no }\n").unwrap();
        assert!(
            scan_and_adopt_hangar(&game_root, &library_root, &lib)
                .unwrap()
                .is_none()
        );

        // Path traversal attempt -> safely ignored (None)
        fs::write(
            game_root.join("config.blk"),
            "hangarBlk:t=\"../escape.blk\"\n",
        )
        .unwrap();
        assert!(
            scan_and_adopt_hangar(&game_root, &library_root, &lib)
                .unwrap()
                .is_none()
        );
    }
}
