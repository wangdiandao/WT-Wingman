//! Real GPUI application store backed by headless [`wingman_core::WingmanCore`].
//!
//! Holds an `Arc<Mutex<WingmanCore>>` so heavy filesystem / archive operations run off the UI
//! thread via GPUI's background executor while every view renders strictly from immutable
//! domain-sliced [`AppSnapshot`] projections.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui::Context;
use wingman_core::{
    AppSnapshot, CommitImportOptions, CommitImportReport, CoreError, DataPaths, DeployStrategy,
    DetectedInstallation, HangarDetails, Language, MissionDetails, MissionRecord, ModKind, Playset,
    ReconcileReport, SavedPreview, SightDetails, SightGeometry, SightPatchReport, SightRecord,
    SightScope, SkinDetails, SkinFixReport, SkinRecord, SniffResult, SoundDomainTag,
    SoundModRecord, StoreNotice, ThemeMode, UiDensity, WingmanCore,
};
use wingman_sys::{ProcessChecker, SystemProcessChecker};

use crate::i18n::AppLocale;

/// Top-level sidebar navigation routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SidebarRoute {
    /// Home dashboard overview.
    #[default]
    Home,
    /// Mod management workspace.
    Manage,
    /// Application settings.
    Settings,
}

impl SidebarRoute {
    /// Stable identifier for GPUI elements.
    pub const fn as_id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Manage => "manage",
            Self::Settings => "settings",
        }
    }
}

/// Resource categories (tabs) shown in the Manage page's top pill switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ManageCategory {
    /// `UserSkins/` custom skins.
    #[default]
    Skins,
    /// `sound/mod/` FMOD audio / sound banks.
    Sounds,
    /// `UserSights/` custom gun sights.
    Sights,
    /// `lang/` custom localization text mods.
    Localization,
    /// Custom hangars (`hangarBlk` + `content/pkg_local/`).
    Hangars,
    /// Custom user missions & test drives (`UserMissions/`).
    Missions,
}

/// Alias matching tab-oriented terminology for [`ManageCategory`].
pub type ManageTab = ManageCategory;

impl ManageCategory {
    /// Stable identifier for GPUI elements.
    pub const fn as_id(self) -> &'static str {
        match self {
            Self::Skins => "skins",
            Self::Sounds => "sounds",
            Self::Sights => "sights",
            Self::Localization => "localization",
            Self::Hangars => "hangars",
            Self::Missions => "missions",
        }
    }

    /// Parses a category from its element ID.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "skins" => Some(Self::Skins),
            "sounds" => Some(Self::Sounds),
            "sights" => Some(Self::Sights),
            "localization" => Some(Self::Localization),
            "hangars" => Some(Self::Hangars),
            "missions" => Some(Self::Missions),
            _ => None,
        }
    }

    /// Converts from a backend [`ModKind`].
    pub const fn from_mod_kind(kind: ModKind) -> Self {
        match kind {
            ModKind::Skin => Self::Skins,
            ModKind::Sound => Self::Sounds,
            ModKind::Sight => Self::Sights,
            ModKind::Localization => Self::Localization,
            ModKind::Hangar => Self::Hangars,
            ModKind::Mission => Self::Missions,
        }
    }

    /// Converts to a backend [`ModKind`].
    pub const fn to_mod_kind(self) -> ModKind {
        match self {
            Self::Skins => ModKind::Skin,
            Self::Sounds => ModKind::Sound,
            Self::Sights => ModKind::Sight,
            Self::Localization => ModKind::Localization,
            Self::Hangars => ModKind::Hangar,
            Self::Missions => ModKind::Mission,
        }
    }
}

/// Filter chip states for Manage grids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StatusFilter {
    /// Show all items.
    #[default]
    All,
    /// Show only items enabled in the active playset.
    Enabled,
    /// Show only items not enabled in the active playset.
    Disabled,
}

impl StatusFilter {
    /// Returns whether an item with `enabled` passes this filter.
    pub const fn matches(self, enabled: bool) -> bool {
        match self {
            Self::All => true,
            Self::Enabled => enabled,
            Self::Disabled => !enabled,
        }
    }
}

/// Result type for [`AppStore`] operations with boxed [`CoreError`] to keep stack frames lean.
pub type StoreResult<T> = Result<T, Box<CoreError>>;

/// Concrete [`WingmanCore`] handle used by [`AppStore`] with a pluggable [`ProcessChecker`].
pub type AppCore = WingmanCore<Arc<dyn ProcessChecker>>;

/// Shared reactive GPUI store wrapping [`WingmanCore`] and projecting live [`AppSnapshot`]s.
pub struct AppStore {
    core: Arc<Mutex<AppCore>>,
    snapshot: AppSnapshot,
    manage_playset_id: Option<String>,
    manage_snapshot: AppSnapshot,
    startup_notices: Vec<StoreNotice>,
    busy_message: Option<String>,
}

impl AppStore {
    /// Opens or initializes the store using default data directory resolution
    /// (`--data-dir` > `WT_WINGMAN_DATA_DIR` > `.portable` > `<exe_dir>/WT-Wingman-Data`).
    pub fn open_default(cli_data_dir: Option<&Path>) -> StoreResult<Self> {
        let data_paths = DataPaths::resolve_default(cli_data_dir);
        Self::open_paths(data_paths)
    }

    /// Opens or initializes the store in an explicit [`DataPaths`] root using the live OS process
    /// checker.
    pub fn open_paths(paths: DataPaths) -> StoreResult<Self> {
        Self::open_paths_with_process_checker(paths, Arc::new(SystemProcessChecker))
    }

    /// Opens or initializes the store in an explicit [`DataPaths`] root with a custom
    /// [`ProcessChecker`] (ideal for deterministic running-state UI integration tests).
    pub fn open_paths_with_process_checker(
        paths: DataPaths,
        process_checker: Arc<dyn ProcessChecker>,
    ) -> StoreResult<Self> {
        let mut core =
            WingmanCore::open_with_process_checker(paths, process_checker).map_err(Box::new)?;
        let startup_notices = core.take_store_notices();
        let snapshot = core.snapshot();
        // Initialize Manage's independent editing playset sensibly at startup: prefer the active
        // playset, or the first user playset when Home starts in Vanilla and playsets exist.
        let manage_playset_id = snapshot
            .overview
            .active_playset_id
            .clone()
            .or_else(|| snapshot.overview.playsets.first().map(|ps| ps.id.clone()));
        let manage_snapshot = if manage_playset_id == snapshot.overview.active_playset_id {
            snapshot.clone()
        } else {
            let mut m_snap = core.snapshot_for_playset(manage_playset_id.as_deref());
            m_snap.overview = Arc::clone(&snapshot.overview);
            m_snap.revision = snapshot.revision;
            m_snap
        };
        Ok(Self {
            core: Arc::new(Mutex::new(core)),
            snapshot,
            manage_playset_id,
            manage_snapshot,
            startup_notices,
            busy_message: None,
        })
    }

    /// Latest immutable domain-sliced application snapshot for the active (deployed) playset.
    pub fn snapshot(&self) -> &AppSnapshot {
        &self.snapshot
    }

    /// Latest immutable domain-sliced snapshot projected for [`Self::manage_playset_id`].
    ///
    /// Its `overview` slice always reflects the real deployed `active_playset_id`, while its
    /// category slices (`skins`, `sounds`, `sights`, `localization`, `hangars`, `missions`) reflect
    /// the playset currently viewed/edited on the Manage page.
    pub fn manage_snapshot(&self) -> &AppSnapshot {
        &self.manage_snapshot
    }

    /// Playset ID currently selected for editing on the Manage page (`None` = Vanilla).
    ///
    /// Completely decoupled from Home's deployed `active_playset_id`: switching playsets in Manage
    /// changes only the editing target without modifying the deployed playset or touching
    /// `<WT_ROOT>`.
    pub fn manage_playset_id(&self) -> Option<&str> {
        self.manage_playset_id.as_deref()
    }

    /// Display name of the playset currently selected on the Manage page, or `None` for Vanilla.
    pub fn manage_playset_name(&self) -> Option<&str> {
        let id = self.manage_playset_id.as_deref()?;
        self.snapshot
            .overview
            .playsets
            .iter()
            .find(|ps| ps.id == id)
            .map(|ps| ps.name.as_str())
    }

    /// Returns `true` when the Manage page is currently viewing the locked deployed playset while
    /// War Thunder is running (including Vanilla when launched in Vanilla mode).
    pub fn is_manage_playset_locked(&self) -> bool {
        self.snapshot.overview.game_running
            && self.manage_playset_id == self.snapshot.overview.active_playset_id
    }

    /// Switches only the Manage page's viewed/edited playset without deploying or touching
    /// `<WT_ROOT>` (instant 0ms switch).
    pub fn set_manage_playset_id(&mut self, playset_id: Option<String>, cx: &mut Context<Self>) {
        let validated = playset_id.filter(|id| {
            self.snapshot
                .overview
                .playsets
                .iter()
                .any(|ps| ps.id == *id)
        });
        if self.manage_playset_id == validated {
            return;
        }
        self.manage_playset_id = validated;
        self.rebuild_manage_snapshot();
        cx.notify();
    }

    /// Shared handle to the headless [`WingmanCore`] for background executor operations.
    pub fn core_handle(&self) -> Arc<Mutex<AppCore>> {
        Arc::clone(&self.core)
    }

    /// Active UI locale derived from persisted settings.
    pub fn locale(&self) -> AppLocale {
        AppLocale::from_language(self.snapshot.settings.settings.language)
    }

    /// Persisted color scheme / theme mode preference (`System` / `Light` / `Dark`).
    pub fn theme_mode(&self) -> ThemeMode {
        self.snapshot.settings.theme_mode()
    }

    /// Persisted Material 3 accent seed color (`0xFFRRGGBB`).
    pub fn theme_seed(&self) -> u32 {
        self.snapshot.settings.theme_seed()
    }

    /// Persisted UI density preference (`Compact` / `Standard` / `Comfortable`).
    pub fn ui_density(&self) -> UiDensity {
        self.snapshot.settings.settings.ui_density
    }

    /// Any startup recovery notices collected during store initialization.
    pub fn startup_notices(&self) -> &[StoreNotice] {
        &self.startup_notices
    }

    /// Clears startup recovery notices after dismissal.
    pub fn dismiss_startup_notices(&mut self, cx: &mut Context<Self>) {
        if !self.startup_notices.is_empty() {
            self.startup_notices.clear();
            cx.notify();
        }
    }

    /// Current background busy message (e.g. while sniffing or importing).
    pub fn busy_message(&self) -> Option<&str> {
        self.busy_message.as_deref()
    }

    /// Updates the transient busy status message shown in the shell progress bar.
    pub fn set_busy_message(&mut self, msg: Option<String>, cx: &mut Context<Self>) {
        self.busy_message = msg;
        cx.notify();
    }

    /// Replaces the cached snapshot after a background [`WingmanCore`] operation finishes and
    /// refreshes [`Self::manage_snapshot`].
    ///
    /// Keeps [`Self::manage_playset_id`] independent of Home's `active_playset_id` and
    /// `game_running` transitions; only falls back if the playset Manage was viewing was deleted.
    pub fn apply_snapshot(&mut self, snapshot: AppSnapshot, cx: &mut Context<Self>) {
        if let Some(ref viewed_id) = self.manage_playset_id
            && !snapshot
                .overview
                .playsets
                .iter()
                .any(|ps| ps.id == *viewed_id)
        {
            self.manage_playset_id = snapshot
                .overview
                .active_playset_id
                .clone()
                .or_else(|| snapshot.overview.playsets.first().map(|ps| ps.id.clone()));
        }

        self.snapshot = snapshot;
        self.rebuild_manage_snapshot();
        cx.notify();
    }

    fn rebuild_manage_snapshot(&mut self) {
        if self.manage_playset_id == self.snapshot.overview.active_playset_id {
            self.manage_snapshot = self.snapshot.clone();
        } else {
            let mut m_snap = {
                let guard = self.core.lock().expect("WingmanCore mutex poisoned");
                guard.snapshot_for_playset(self.manage_playset_id.as_deref())
            };
            // Keep overview strictly identical to `self.snapshot.overview`.
            m_snap.overview = Arc::clone(&self.snapshot.overview);
            m_snap.revision = self.snapshot.revision;
            self.manage_snapshot = m_snap;
        }
    }

    /// Refreshes live OS / `config.blk` / `UserSights` environment signals synchronously.
    pub fn refresh_environment(&mut self, cx: &mut Context<Self>) {
        let snap = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            guard.refresh_environment()
        };
        self.apply_snapshot(snap, cx);
    }

    /// Creates a new named playset synchronously and notifies observers.
    pub fn create_playset(&mut self, name: &str, cx: &mut Context<Self>) -> StoreResult<Playset> {
        let (created, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let ps = guard.create_playset(name).map_err(Box::new)?;
            (ps, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(created)
    }

    /// Renames an existing playset synchronously and notifies observers.
    pub fn rename_playset(
        &mut self,
        id: &str,
        new_name: &str,
        cx: &mut Context<Self>,
    ) -> StoreResult<Playset> {
        let (updated, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let ps = guard.rename_playset(id, new_name).map_err(Box::new)?;
            (ps, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(updated)
    }

    /// Clones an existing playset under `new_name` synchronously and notifies observers.
    pub fn clone_playset(
        &mut self,
        source_id: &str,
        new_name: &str,
        cx: &mut Context<Self>,
    ) -> StoreResult<Playset> {
        let (cloned, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let ps = guard.clone_playset(source_id, new_name).map_err(Box::new)?;
            (ps, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(cloned)
    }

    /// Persists the UI language preference synchronously and notifies observers.
    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) -> StoreResult<()> {
        let snap = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            guard.set_language(language).map_err(Box::new)?;
            guard.snapshot()
        };
        self.apply_snapshot(snap, cx);
        Ok(())
    }

    /// Persists the color scheme / theme mode preference synchronously and notifies observers.
    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) -> StoreResult<()> {
        let snap = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            guard.set_theme_mode(mode).map_err(Box::new)?;
            guard.snapshot()
        };
        self.apply_snapshot(snap, cx);
        Ok(())
    }

    /// Persists the Material 3 accent seed color synchronously and notifies observers.
    pub fn set_theme_seed(&mut self, seed: u32, cx: &mut Context<Self>) -> StoreResult<()> {
        let snap = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            guard.set_theme_seed(seed).map_err(Box::new)?;
            guard.snapshot()
        };
        self.apply_snapshot(snap, cx);
        Ok(())
    }

    /// Persists the UI density preference synchronously and notifies observers.
    pub fn set_ui_density(
        &mut self,
        density: UiDensity,
        cx: &mut Context<Self>,
    ) -> StoreResult<()> {
        let snap = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            guard.set_ui_density(density).map_err(Box::new)?;
            guard.snapshot()
        };
        self.apply_snapshot(snap, cx);
        Ok(())
    }

    /// Persists the file deployment strategy synchronously and notifies observers.
    pub fn set_deploy_strategy(
        &mut self,
        strategy: DeployStrategy,
        cx: &mut Context<Self>,
    ) -> StoreResult<()> {
        let snap = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            guard.set_deploy_strategy(strategy).map_err(Box::new)?;
            guard.snapshot()
        };
        self.apply_snapshot(snap, cx);
        Ok(())
    }

    /// Validates and sets the War Thunder installation directory synchronously.
    pub fn set_game_dir(
        &mut self,
        dir: PathBuf,
        cx: &mut Context<Self>,
    ) -> StoreResult<DetectedInstallation> {
        let (inst, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let inst = guard.set_game_dir(dir).map_err(Box::new)?;
            (inst, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(inst)
    }

    /// Sets the active `UserSights` directory override synchronously.
    pub fn set_user_sights_dir(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        let snap = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            guard.set_user_sights_dir(dir);
            guard.snapshot()
        };
        self.apply_snapshot(snap, cx);
    }

    /// Switches active playset synchronously (`None` = Vanilla). Useful in tests and fast paths.
    pub fn switch_playset_sync(
        &mut self,
        playset_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> StoreResult<Option<ReconcileReport>> {
        let (report, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let report = guard.switch_playset(playset_id).map_err(Box::new)?;
            (report, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(report)
    }

    /// Deletes a playset synchronously. Useful in tests.
    pub fn delete_playset_sync(
        &mut self,
        playset_id: &str,
        cx: &mut Context<Self>,
    ) -> StoreResult<Option<ReconcileReport>> {
        let (report, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let report = guard.delete_playset(playset_id).map_err(Box::new)?;
            (report, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(report)
    }

    /// Toggles a mod in the active playset synchronously. Useful in tests.
    pub fn toggle_mod_sync(
        &mut self,
        kind: ModKind,
        mod_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> StoreResult<Option<ReconcileReport>> {
        let (report, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let report = guard
                .toggle_mod_in_active_playset(kind, mod_id, enabled)
                .map_err(Box::new)?;
            (report, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(report)
    }

    /// Reorders an enabled sound mod to `target_index` inside the playset currently viewed on the
    /// Manage page (`manage_playset_id`).
    pub fn reorder_sound_in_manage_playset(
        &mut self,
        mod_id: &str,
        target_index: usize,
        cx: &mut Context<Self>,
    ) -> StoreResult<Option<ReconcileReport>> {
        let Some(playset_id) = self.manage_playset_id.clone() else {
            return Err(Box::new(CoreError::NoActivePlayset));
        };
        let (report, snap) = {
            let mut guard = self.core.lock().expect("WingmanCore mutex poisoned");
            let report = guard
                .reorder_sound_in_playset(&playset_id, mod_id, target_index)
                .map_err(Box::new)?;
            (report, guard.snapshot())
        };
        self.apply_snapshot(snap, cx);
        Ok(report)
    }

    /// Opens the configured game directory in the OS file manager.
    pub fn open_game_dir(&self) -> StoreResult<()> {
        let guard = self.core.lock().expect("WingmanCore mutex poisoned");
        guard.open_game_dir().map_err(Box::new)
    }

    /// Opens the configured managed library & backup directory in the OS file manager.
    pub fn open_backup_dir(&self) -> StoreResult<()> {
        let guard = self.core.lock().expect("WingmanCore mutex poisoned");
        guard.open_backup_dir().map_err(Box::new)
    }

    /// Reveals a managed mod's stored location in the OS file manager.
    pub fn reveal_mod(&self, kind: ModKind, mod_id: &str) -> StoreResult<()> {
        let guard = self.core.lock().expect("WingmanCore mutex poisoned");
        guard.reveal_mod(kind, mod_id).map_err(Box::new)
    }
}

/// Runs a [`WingmanCore`] mutation on a background thread and returns `(StoreResult<T>, AppSnapshot)`.
pub fn lock_and_run<T>(
    core: &Arc<Mutex<AppCore>>,
    op: impl FnOnce(&mut AppCore) -> StoreResult<T>,
) -> (StoreResult<T>, AppSnapshot) {
    let mut guard = core.lock().expect("WingmanCore mutex poisoned");
    let result = op(&mut guard);
    let snap = guard.snapshot();
    (result, snap)
}

/// Runs [`WingmanCore::sniff_path`] against a shared core handle (safe for background threads).
pub fn sniff_on_core(core: &Arc<Mutex<AppCore>>, path: &Path) -> StoreResult<SniffResult> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard.sniff_path(path).map_err(Box::new)
}

/// Runs [`WingmanCore::commit_import`] against a shared core handle.
pub fn commit_import_on_core(
    core: &Arc<Mutex<AppCore>>,
    plan: &SniffResult,
    selected_variants: Vec<String>,
    options: CommitImportOptions,
) -> (StoreResult<CommitImportReport>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.commit_import(plan, selected_variants, options)
            .map_err(Box::new)
    })
}

/// Runs [`WingmanCore::adopt_existing_user_skins`] against a shared core handle.
pub fn adopt_skins_on_core(
    core: &Arc<Mutex<AppCore>>,
) -> (StoreResult<Vec<SkinRecord>>, AppSnapshot) {
    lock_and_run(core, |c| c.adopt_existing_user_skins().map_err(Box::new))
}

/// Runs [`WingmanCore::adopt_existing_user_sights`] against a shared core handle.
pub fn adopt_sights_on_core(
    core: &Arc<Mutex<AppCore>>,
) -> (StoreResult<Vec<SightRecord>>, AppSnapshot) {
    lock_and_run(core, |c| c.adopt_existing_user_sights().map_err(Box::new))
}

/// Runs [`WingmanCore::adopt_existing_sound_mods`] against a shared core handle.
pub fn adopt_sounds_on_core(
    core: &Arc<Mutex<AppCore>>,
) -> (StoreResult<Vec<SoundModRecord>>, AppSnapshot) {
    lock_and_run(core, |c| c.adopt_existing_sound_mods().map_err(Box::new))
}

/// Runs [`WingmanCore::adopt_existing_user_missions`] against a shared core handle.
pub fn adopt_missions_on_core(
    core: &Arc<Mutex<AppCore>>,
) -> (StoreResult<Vec<MissionRecord>>, AppSnapshot) {
    lock_and_run(core, |c| c.adopt_existing_user_missions().map_err(Box::new))
}

/// Renames a managed mod via [`WingmanCore::rename_mod`] on a background thread.
pub fn rename_mod_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    mod_id: &str,
    new_name: &str,
) -> (StoreResult<Option<ReconcileReport>>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.rename_mod(kind, mod_id, new_name).map_err(Box::new)
    })
}

/// Inspects a managed skin on disk via [`WingmanCore::inspect_skin`].
pub fn inspect_skin_on_core(core: &Arc<Mutex<AppCore>>, skin_id: &str) -> StoreResult<SkinDetails> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard.inspect_skin(skin_id).map_err(Box::new)
}

/// Losslessly repairs `.tga` ↔ `.dds` extension mismatches in a managed skin via
/// [`WingmanCore::fix_skin_texture_extensions`].
pub fn fix_skin_extensions_on_core(
    core: &Arc<Mutex<AppCore>>,
    skin_id: &str,
) -> (
    StoreResult<(SkinFixReport, Option<ReconcileReport>)>,
    AppSnapshot,
) {
    lock_and_run(core, |c| {
        c.fix_skin_texture_extensions(skin_id).map_err(Box::new)
    })
}

/// Enables or disables a single `.bank` file for a sound mod inside `playset_id` via
/// [`WingmanCore::set_sound_bank_disabled_in_playset`].
pub fn set_sound_bank_disabled_on_core(
    core: &Arc<Mutex<AppCore>>,
    playset_id: &str,
    sound_mod_id: &str,
    bank_name: &str,
    disabled: bool,
) -> (StoreResult<Option<ReconcileReport>>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.set_sound_bank_disabled_in_playset(playset_id, sound_mod_id, bank_name, disabled)
            .map_err(Box::new)
    })
}

/// Marks a sound mod as compatible with the current detected War Thunder client version via
/// [`WingmanCore::mark_sound_verified`].
pub fn mark_sound_verified_on_core(
    core: &Arc<Mutex<AppCore>>,
    sound_id: &str,
) -> (StoreResult<()>, AppSnapshot) {
    lock_and_run(core, |c| c.mark_sound_verified(sound_id).map_err(Box::new))
}

/// Inspects a managed hangar on disk via [`WingmanCore::inspect_hangar`].
pub fn inspect_hangar_on_core(
    core: &Arc<Mutex<AppCore>>,
    hangar_id: &str,
    playset_id: Option<&str>,
) -> StoreResult<HangarDetails> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard
        .inspect_hangar(hangar_id, playset_id)
        .map_err(Box::new)
}

/// Inspects a managed mission on disk via [`WingmanCore::inspect_mission`].
pub fn inspect_mission_on_core(
    core: &Arc<Mutex<AppCore>>,
    mission_id: &str,
    playset_id: Option<&str>,
) -> StoreResult<MissionDetails> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard
        .inspect_mission(mission_id, playset_id)
        .map_err(Box::new)
}

/// Inspects a managed sight on disk via [`WingmanCore::inspect_sight`] (safe for background threads).
pub fn inspect_sight_on_core(
    core: &Arc<Mutex<AppCore>>,
    sight_id: &str,
) -> StoreResult<SightDetails> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard.inspect_sight(sight_id).map_err(Box::new)
}

/// Updates a bare sight's [`SightScope`] via [`WingmanCore::update_sight_scope`].
pub fn update_sight_scope_on_core(
    core: &Arc<Mutex<AppCore>>,
    sight_id: &str,
    scope: SightScope,
    auto_add_match_exp_class: bool,
) -> (StoreResult<Option<ReconcileReport>>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.update_sight_scope(sight_id, scope, auto_add_match_exp_class)
            .map_err(Box::new)
    })
}

/// Updates the applied target vehicles/directories for a managed sight via
/// [`WingmanCore::update_sight_targets`].
pub fn update_sight_targets_on_core(
    core: &Arc<Mutex<AppCore>>,
    sight_id: &str,
    targets: Option<Vec<String>>,
    auto_add_match_exp_class: bool,
) -> (StoreResult<Option<ReconcileReport>>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.update_sight_targets(sight_id, targets, auto_add_match_exp_class)
            .map_err(Box::new)
    })
}

/// Resolves a War Thunder vehicle/target ID into its localized display name using the live
/// `units.csv` map (`all_tanks` -> localized "All vehicles", falling back to raw ID only when
/// no translation is available).
pub fn localized_vehicle_name(
    vehicle_names: &BTreeMap<String, String>,
    vehicle_id: &str,
) -> String {
    if vehicle_id.eq_ignore_ascii_case("all_tanks") {
        return rust_i18n::t!("import.sight_scope_all").into_owned();
    }
    let lower = vehicle_id.to_ascii_lowercase();
    vehicle_names
        .get(&lower)
        .or_else(|| vehicle_names.get(&lower.replace('-', "_")))
        .or_else(|| vehicle_names.get(&lower.replace('_', "-")))
        .cloned()
        .unwrap_or_else(|| vehicle_id.to_owned())
}

/// Patches missing `matchExpClass` entries on a bare sight via
/// [`WingmanCore::patch_sight_match_exp_class`].
pub fn patch_sight_match_exp_class_on_core(
    core: &Arc<Mutex<AppCore>>,
    sight_id: &str,
) -> (
    StoreResult<(SightPatchReport, Option<ReconcileReport>)>,
    AppSnapshot,
) {
    lock_and_run(core, |c| {
        c.patch_sight_match_exp_class(sight_id).map_err(Box::new)
    })
}

/// Saves a mod's preview image from raw encoded image bytes via
/// [`WingmanCore::set_mod_preview_bytes`].
pub fn set_mod_preview_bytes_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    id: &str,
    bytes: &[u8],
) -> (StoreResult<SavedPreview>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.set_mod_preview_bytes(kind, id, bytes).map_err(Box::new)
    })
}

/// Saves a mod's preview image from a local file path via
/// [`WingmanCore::set_mod_preview_from_path`].
pub fn set_mod_preview_from_path_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    id: &str,
    path: &Path,
) -> (StoreResult<SavedPreview>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.set_mod_preview_from_path(kind, id, path)
            .map_err(Box::new)
    })
}

/// Generates a 2D preview image from a managed skin's primary DDS texture via
/// [`WingmanCore::generate_skin_dds_preview`].
pub fn generate_skin_dds_preview_on_core(
    core: &Arc<Mutex<AppCore>>,
    skin_id: &str,
) -> (StoreResult<SavedPreview>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.generate_skin_dds_preview(skin_id).map_err(Box::new)
    })
}

/// Clears a managed mod's preview image and removes its files under `<data_root>/previews/` via
/// [`WingmanCore::clear_mod_preview`].
pub fn clear_mod_preview_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    id: &str,
) -> (StoreResult<()>, AppSnapshot) {
    lock_and_run(core, |c| c.clear_mod_preview(kind, id).map_err(Box::new))
}

/// Updates a managed mod's favorite star flag via [`WingmanCore::set_mod_favorite`].
pub fn set_mod_favorite_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    id: &str,
    favorite: bool,
) -> (StoreResult<()>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.set_mod_favorite(kind, id, favorite).map_err(Box::new)
    })
}

/// Replaces a managed mod's custom tags via [`WingmanCore::set_mod_tags`].
pub fn set_mod_tags_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    id: &str,
    tags: Vec<String>,
) -> (StoreResult<()>, AppSnapshot) {
    lock_and_run(core, |c| c.set_mod_tags(kind, id, tags).map_err(Box::new))
}

/// Sets or clears a managed mod's optional source URL via [`WingmanCore::set_mod_source_url`].
pub fn set_mod_source_url_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    id: &str,
    url: Option<String>,
) -> (StoreResult<()>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.set_mod_source_url(kind, id, url).map_err(Box::new)
    })
}

/// Batch disables or re-enables all `.bank` files matching `domain` inside a sound mod via
/// [`WingmanCore::set_sound_domain_disabled`].
pub fn set_sound_domain_disabled_on_core(
    core: &Arc<Mutex<AppCore>>,
    playset_id: Option<&str>,
    sound_id: &str,
    domain: SoundDomainTag,
    disabled: bool,
) -> (StoreResult<()>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.set_sound_domain_disabled(playset_id, sound_id, domain, disabled)
            .map_err(Box::new)
    })
}

/// Batch enables or disables multiple mods inside `playset_id` via
/// [`WingmanCore::batch_set_mods_enabled`].
pub fn batch_set_mods_enabled_on_core(
    core: &Arc<Mutex<AppCore>>,
    playset_id: Option<&str>,
    kind: ModKind,
    ids: &[String],
    enabled: bool,
) -> (StoreResult<usize>, AppSnapshot) {
    lock_and_run(core, |c| {
        c.batch_set_mods_enabled(playset_id, kind, ids, enabled)
            .map_err(Box::new)
    })
}

/// Permanently deletes multiple mods from the managed library via
/// [`WingmanCore::batch_delete_mods`].
pub fn batch_delete_mods_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    ids: &[String],
) -> (StoreResult<usize>, AppSnapshot) {
    lock_and_run(core, |c| c.batch_delete_mods(kind, ids).map_err(Box::new))
}

/// Adds a custom tag to multiple managed mods via [`WingmanCore::batch_add_tag`].
pub fn batch_add_tag_on_core(
    core: &Arc<Mutex<AppCore>>,
    kind: ModKind,
    ids: &[String],
    tag: &str,
) -> (StoreResult<usize>, AppSnapshot) {
    lock_and_run(core, |c| c.batch_add_tag(kind, ids, tag).map_err(Box::new))
}

/// Loads and parses [`SightGeometry`] from a managed sight's `.blk` file via
/// [`WingmanCore::load_sight_geometry`] (safe for background threads).
pub fn load_sight_geometry_on_core(
    core: &Arc<Mutex<AppCore>>,
    sight_id: &str,
    blk_rel_path: Option<&str>,
) -> StoreResult<(String, SightGeometry)> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard
        .load_sight_geometry(sight_id, blk_rel_path)
        .map_err(Box::new)
}

/// Formats a real byte size into a compact human-readable string (`B` / `KB` / `MB` / `GB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let value = bytes as f64;
    if value >= GB {
        format!("{:.2} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats a startup [`StoreNotice`] into localized human-readable copy.
pub fn format_store_notice(notice: &StoreNotice) -> String {
    match notice {
        StoreNotice::RecoveredFromBackup { file, .. } => {
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.display().to_string());
            rust_i18n::t!("notice.recovered_backup", file = name).into_owned()
        }
        StoreNotice::ResetToDefault { file, .. } => {
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.display().to_string());
            rust_i18n::t!("notice.reset_default", file = name).into_owned()
        }
    }
}

/// Formats a [`CoreError`] into clean localized user-facing copy.
pub fn format_core_error(err: &CoreError) -> String {
    match err {
        CoreError::NoGameDirConfigured => rust_i18n::t!("error.no_game_dir").into_owned(),
        CoreError::NoActivePlayset => rust_i18n::t!("playset.vanilla_guard_toast").into_owned(),
        CoreError::Mods(e) => {
            let text = e.to_string();
            if text.contains("running") && text.contains("aces") {
                rust_i18n::t!("error.game_running", procs = "aces.exe").into_owned()
            } else {
                text
            }
        }
        CoreError::Game(e) => {
            let text = e.to_string();
            if text.contains("read-only") {
                rust_i18n::t!("error.config_readonly").into_owned()
            } else if text.contains("running") {
                rust_i18n::t!("error.game_running", procs = "aces.exe").into_owned()
            } else if text.contains("invalid") || text.contains("missing War Thunder markers") {
                rust_i18n::t!("error.invalid_game_root", reason = text).into_owned()
            } else {
                text
            }
        }
        CoreError::Config(e) => {
            let text = e.to_string();
            if text.contains("cannot be empty") {
                rust_i18n::t!("error.empty_playset").into_owned()
            } else if text.contains("already exists") {
                rust_i18n::t!("error.duplicate_playset", name = text).into_owned()
            } else {
                text
            }
        }
        other => other.to_string(),
    }
}

/// Parses `--data-dir <path>` or `--data-dir=<path>` from CLI arguments.
pub fn parse_cli_data_dir(args: impl IntoIterator<Item = String>) -> Option<PathBuf> {
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            return iter.next().map(PathBuf::from);
        }
        if let Some(rest) = arg.strip_prefix("--data-dir=")
            && !rest.is_empty()
        {
            return Some(PathBuf::from(rest));
        }
    }
    None
}
