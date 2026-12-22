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
    ConfigSwitches, SightCircle, SightColor, SightDistanceMark, SightGeometry, SightHorRangeMark,
    SightLine, SightQuad, SightText,
};
pub use wingman_config::{
    AppSettings, DEFAULT_THEME_SEED, DataPaths, DeployStrategy, HangarRecord, Language,
    LocModRecord, LocParadigm, MissionRecord, Playset, SightRecord, SightScope, SkinRecord,
    SoundDomainTag, SoundModRecord, StoreNotice, ThemeMode, UiDensity, VANILLA_DISPLAY_NAME_EN,
    VANILLA_DISPLAY_NAME_ZH, WindowGeometry, normalize_mod_tags, normalize_source_url,
};
pub use wingman_game::{ConfigBlkStatus, DetectedInstallation, UserSightsLocation};
pub use wingman_loc::{
    LocBaseCatalog, LocDiffApplyItem, LocDiffEntry, LocDiffFileStat, LocDiffKind, LocDiffPlan,
    LocQueryParams, LocQueryScope, LocRowHandle, LocRowRef, LocRowView, LocSourceKind,
    LocSourceRecord, LocSourceSummary, LocWorkspace, MANUAL_SOURCE_ID, detect_missing_placeholders,
    has_special_loc_chars, materialize_row_handle, query_workspace_handles,
};
pub use wingman_mods::{
    AdoptCandidate, AdoptCandidateMetadata, AdoptCommitOptions, AdoptCommitReport, AdoptSkipReason,
    AdoptSkippedItem, AdoptWarning, AdoptedLocCandidate, ArchiveFormat, BankConflict,
    ContentOverlap, DdsTextureInfo, DuplicateMatchReason, EffectiveBankEntry, ExistingModMatch,
    ExtractedLocPackForDiff, HangarDetails, ImportPlan, ImportReport, ImportVariant, ImportedMod,
    IncompleteReason, LocalScanReport, MissionDetails, ModKind, ReconcileReport, RejectedReason,
    SavedPreview, SightDetails, SightPatchReport, SkinDetails, SkinExtensionMismatch,
    SkinFixReport, SniffOutcome, SniffResult, SniffWarning, SurfaceMask, UnsupportedKind,
    VariantMetadata, classify_bank_domain, classify_bank_domains, detect_existing_matches,
    is_sound_version_stale, major_minor_version, normalize_sight_scope, thumb_rel_path,
};
