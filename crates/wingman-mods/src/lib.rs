//! Headless multi-format archive ingestion, content-based War Thunder mod sniffing,
//! sound `.bank` conflict resolution, managed library importing, and transactional playset
//! deployment.
//!
//! Zero UI / GPUI dependencies. All filesystem operations strictly respect War Thunder's official
//! user-customization surfaces (`UserSkins/`, `sound/mod/`, `UserSights/`, `UserMissions/`,
//! `lang/`, root hangar `.blk`, `content/pkg_local/`, `config.blk`).

pub mod adopt;
pub mod archive;
pub mod deployer;
pub mod error;
pub mod importer;
pub mod inspect;
pub mod preview;
pub mod sight;
pub mod skin;
pub mod sniff;
pub mod sound;

pub use adopt::{
    AdoptCandidate, AdoptCandidateMetadata, AdoptCommitOptions, AdoptCommitReport, AdoptSkipReason,
    AdoptSkippedItem, AdoptWarning, AdoptedLocCandidate, LocalScanReport, commit_adopt_candidates,
    scan_local_game_surfaces,
};
pub use archive::{
    ArchiveFormat, DANGEROUS_EXTENSIONS, DEFAULT_MAX_FILES, DEFAULT_MAX_NESTED_DEPTH,
    DEFAULT_MAX_TOTAL_BYTES, ExtractBudget, ExtractedFile, ExtractedSource, detect_archive_magic,
    detect_source_format, extract_source, extract_source_in_dir, is_dangerous_executable,
    is_ignored_metadata_path, sanitize_archive_path,
};
pub use deployer::{ReconcileOptions, ReconcileReport, SurfaceMask, reconcile_playset};
pub use error::{ModsError, SecurityViolation};
pub use importer::{
    ExtractedLocPackForDiff, ImportOptions, ImportReport, ImportedMod, extract_loc_pack_for_diff,
    extract_loc_pack_for_diff_from_extracted, import_from_extracted, import_from_path,
    import_from_path_with_budget, scan_and_adopt_hangar, scan_and_adopt_sound_mods,
    scan_and_adopt_user_missions, scan_and_adopt_user_sights, scan_and_adopt_user_skins,
};
pub use inspect::{
    ContentOverlap, HangarDetails, MissionDetails, inspect_hangar_record, inspect_mission_record,
    is_sound_version_stale, major_minor_version,
};
pub use preview::{
    MAX_PREVIEW_INPUT_BYTES, MAX_PREVIEW_INPUT_DIM, MAX_PREVIEW_LONG_EDGE, MAX_SNIFF_PREVIEW_BYTES,
    MAX_THUMB_LONG_EDGE, SavedPreview, generate_skin_dds_preview, preview_kind_dir, remove_preview,
    save_preview_from_bytes, save_preview_from_path, thumb_rel_path,
};
pub use sight::{
    SightConflict, SightDetails, SightPatchReport, compute_sight_conflicts, inspect_sight_record,
    load_sight_geometry, normalize_sight_scope, patch_sight_dir_match_exp_class,
};
pub use skin::{
    DdsTextureInfo, SkinDetails, SkinExtensionMismatch, SkinFixReport, SkinOrphanCleanReport,
    clean_skin_orphan_textures, clone_skin_blk_for_vehicle, compute_skin_dds_summary,
    fix_skin_extension_mismatches, inspect_skin_record, read_dds_header,
    sanitize_deploy_folder_name, unique_skin_deploy_folder_name,
};
pub use sniff::{
    DuplicateMatchReason, ExistingModMatch, ImportPlan, ImportVariant, IncompleteReason, ModKind,
    RejectedReason, SniffOutcome, SniffResult, SniffWarning, UnsupportedKind, VariantMetadata,
    compute_dir_fingerprint, detect_existing_matches, detect_variant_matches,
    populate_existing_matches, sniff_extracted, sniff_extracted_with_loc_cache, sniff_path,
    sniff_path_staged, sniff_path_with_budget,
};
pub use sound::{
    BankConflict, BankPairMismatch, BankPairMismatchKind, EffectiveBankEntry, FmodBankContainer,
    FmodBankHeaderInfo, SoundConflictGraph, SoundLocaleTag, classify_bank_domain,
    classify_bank_domains, classify_bank_locale, classify_bank_locales, compute_sound_conflicts,
    expand_paired_bank_names, has_masterbank, inspect_fmod_bank_header,
    inspect_fmod_bank_header_bytes, inspect_game_fmod_version, is_fmod_version_compatible,
    is_masterbank_file, is_valid_fmod_bank_header, paired_bank_name,
};
