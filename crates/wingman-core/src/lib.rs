//! Headless application coordinator and domain-sliced read snapshots for WT-Wingman.
//!
//! Strictly ZERO GPUI dependencies — designed to power both `wingman-app` (via background
//! executors) and headless CLI / integration tests.

pub mod coordinator;
pub mod error;
pub mod snapshot;

pub use coordinator::{
    CommitImportOptions, CommitImportReport, LocCellDetail, LocPackDiffPreview, WingmanCore,
};
pub use error::CoreError;
pub use snapshot::{
    AppSnapshot, HangarItem, HangarViewItem, HangarsSlice, LocFileSummary, LocSlice, LocViewItem,
    MissionItem, MissionViewItem, MissionsSlice, OverviewSlice, PlaysetSummary, SettingsSlice,
    SightViewItem, SightsSlice, SkinViewItem, SkinsSlice, SoundViewItem, SoundsSlice,
};

// Re-export key domain types so UI layers only need to depend on `wingman-core`.
pub use wingman_blk::{
    ConfigSwitches, HangarParamPatch, SightBallisticBullet, SightCircle, SightColor,
    SightDistanceMark, SightGeometry, SightHorRangeMark, SightLine, SightParamPatch, SightQuad,
    SightRangefinderConfig, SightText,
};
pub use wingman_config::{
    AppSettings, BackupExportOptions, BackupExportReport, BackupImportOptions, BackupImportReport,
    DEFAULT_THEME_SEED, DataPaths, DeployStrategy, DiagnosticsInfo, HangarRecord, Language,
    LocModRecord, LocParadigm, MissionRecord, Playset, SightRecord, SightScope, SkinRecord,
    SoundDomainTag, SoundModRecord, StoreNotice, ThemeMode, UiDensity, VANILLA_DISPLAY_NAME_EN,
    VANILLA_DISPLAY_NAME_ZH, WindowGeometry, normalize_mod_tags, normalize_source_url,
};
pub use wingman_game::{ConfigBlkStatus, DetectedInstallation, LaunchTarget, UserSightsLocation};
pub use wingman_loc::{
    LocBaseCatalog, LocBaseFingerprint, LocDiffApplyItem, LocDiffEntry, LocDiffFileStat,
    LocDiffKind, LocDiffPlan, LocExportReport, LocQueryParams, LocQueryScope, LocRowHandle,
    LocRowRef, LocRowView, LocSourceKind, LocSourceRecord, LocSourceSummary, LocValidationIssue,
    LocValidationKind, LocValidationSeverity, LocWorkspace, MANUAL_SOURCE_ID,
    detect_missing_placeholders, extract_color_tags, has_special_loc_chars, materialize_row_handle,
    query_workspace_handles, validate_loc_entry,
};
pub use wingman_mods::{
    AdoptCandidate, AdoptCandidateMetadata, AdoptCommitOptions, AdoptCommitReport, AdoptSkipReason,
    AdoptSkippedItem, AdoptWarning, AdoptedLocCandidate, ArchiveFormat, BankConflict,
    BankPairMismatch, BankPairMismatchKind, ContentOverlap, DdsTextureInfo, DuplicateMatchReason,
    EffectiveBankEntry, ExistingModMatch, ExtractedLocPackForDiff, FmodBankContainer,
    FmodBankHeaderInfo, HangarDetails, ImportPlan, ImportReport, ImportVariant, ImportedMod,
    IncompleteReason, LocalScanReport, MissionDetails, ModKind, ReconcileReport, RejectedReason,
    SavedPreview, SightConflict, SightDetails, SightPatchReport, SkinDetails,
    SkinExtensionMismatch, SkinFixReport, SkinOrphanCleanReport, SniffOutcome, SniffResult,
    SniffWarning, SoundLocaleTag, SurfaceMask, UnsupportedKind, VariantMetadata,
    classify_bank_domain, classify_bank_domains, classify_bank_locale, classify_bank_locales,
    compute_sight_conflicts, detect_existing_matches, expand_paired_bank_names, has_masterbank,
    inspect_game_fmod_version, is_fmod_version_compatible, is_sound_version_stale,
    major_minor_version, normalize_sight_scope, thumb_rel_path,
};
