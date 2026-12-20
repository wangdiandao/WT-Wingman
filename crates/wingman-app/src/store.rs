//! Real GPUI application store backed by headless [`wingman_core::WingmanCore`].
//!
//! Holds an `Arc<Mutex<WingmanCore>>` so heavy filesystem / archive operations run off the UI
//! thread via GPUI's background executor while every view renders strictly from immutable
//! domain-sliced [`AppSnapshot`] projections.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui::Context;
use wingman_core::{
    AppSnapshot, CommitImportOptions, CommitImportReport, CoreError, DataPaths, DeployStrategy,
    DetectedInstallation, Language, ModKind, Playset, ReconcileReport, SkinRecord, SniffResult,
    StoreNotice, WingmanCore,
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
        let manage_playset_id = snapshot.overview.active_playset_id.clone();
        let manage_snapshot = snapshot.clone();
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

    /// Playset ID currently selected on the Manage page (`None` = Vanilla).
    ///
    /// While War Thunder is idle this always equals `active_playset_id`; while War Thunder is
    /// running, the user may switch this to any other playset to edit it without touching the
    /// deployed game state.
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
    /// `<WT_ROOT>` (used when War Thunder is running).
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
    /// synchronizes [`Self::manage_playset_id`] + [`Self::manage_snapshot`].
    pub fn apply_snapshot(&mut self, snapshot: AppSnapshot, cx: &mut Context<Self>) {
        let next_running = snapshot.overview.game_running;
        let next_active = snapshot.overview.active_playset_id.clone();

        if !next_running {
            // While idle (including on running -> idle transition), always keep Manage synced to
            // the deployed active playset so the user immediately sees what is deployed.
            self.manage_playset_id = next_active;
        } else if let Some(ref viewed_id) = self.manage_playset_id
            && !snapshot
                .overview
                .playsets
                .iter()
                .any(|ps| ps.id == *viewed_id)
        {
            // Viewed inactive playset was deleted while running -> fall back to active playset.
            self.manage_playset_id = next_active;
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
