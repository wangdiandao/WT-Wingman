//! Direct CSV Localization Editor & Import Pack Diff Review feature slice.
//!
//! Layout (Plan 2 + Async Cross-File Fuzzy Search + `wingman-editor` integration):
//! - Compact toolbar: collapsible sidebar toggle, debounced cross-file fuzzy search, language
//!   selector, `Modified only` chip, `Sources` batch filter/revert menu, `Reset All` confirmation
//!   button, and `Import` split button.
//! - Left collapsible file sidebar (`All Files` / `Modified` / `Favorites` smart views +
//!   modified-first official `lang/*.csv` files; auto-collapses on narrow viewports `< 960px`).
//! - Right virtualized 3-column table (`Key` / `Official Base` / `Current Value`) backed by
//!   lightweight zero-allocation row handles (lazy viewport materialization), instant auto-save
//!   inline editing, per-row `★` favorite bookmarking, per-row `↺` reset, and an optional
//!   read-only `Raw CSV` view toggle powered by [`wingman_editor::CodeEditor`].
//! - Full-width inline **Import Diff Review** mode whenever a localization archive, folder, or
//!   `.csv` is imported or dropped onto the window (with zero-clone indexed scrolling and
//!   off-thread cleanup on cancel/apply).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, PathPromptOptions, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ButtonVariant, Checkbox, CheckboxState, Chip, ControlSize, Dialog, DialogState,
    Divider, EmptyView, IconButton, Menu, MenuItem, MenuItemStyle, MenuSurfaceStyle, Scrollbar,
    SemanticTone, Sheet, SheetEdge, SheetMode, SheetPlacement, SplitButton, Text, TextField,
    TextFieldEvent, TextFieldState, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    LocBaseCatalog, LocDiffApplyItem, LocDiffKind, LocPackDiffPreview, LocQueryParams,
    LocQueryScope, LocRowHandle, LocRowView, LocSourceKind, LocSourceSummary, LocValidationIssue,
    LocValidationKind, LocValidationSeverity, LocWorkspace, extract_color_tags,
    materialize_row_handle, query_workspace_handles,
};
use wingman_editor::{CodeEditor, EditorLanguage, EditorState, create_editor_state};

use crate::components::import_sheet::loc_paradigm_label;
use crate::components::{TOOLBAR_CONTROL_HEIGHT_PX, render_toolbar_search_field, tonal_pill};
use crate::icons::{symbol_icon, symbol_icon_filled};
use crate::store::{AppStore, discard_staged_on_core, format_core_error, lock_and_run_for_manage};
use crate::theme::{argb_hsla, role_color};

const SIDEBAR_WIDTH_PX: f32 = 204.0;
const AUTO_COLLAPSE_VIEWPORT_PX: f32 = 960.0;
const TABLE_ROW_HEIGHT_PX: f32 = 44.0;
const DIFF_CONFLICT_ROW_HEIGHT_PX: f32 = 108.0;
const DIFF_SIMPLE_ROW_HEIGHT_PX: f32 = 62.0;
/// Catalogs at or below this valid-row count query synchronously in < 1ms for instant feedback;
/// larger catalogs (e.g. full War Thunder `lang/` with 300k+ rows) run asynchronously off-thread.
const SYNC_QUERY_ROW_THRESHOLD: usize = 4_000;
/// Typing debounce duration for async cross-file fuzzy search on large catalogs.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(55);
/// Row threshold above which `Raw CSV` serialization runs asynchronously off-thread.
const SYNC_CSV_PREVIEW_ROW_THRESHOLD: usize = 2_000;

/// Action callback taking no payload.
pub type LocActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Toast notification callback.
pub type LocToastFn = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// Callbacks wired from [`crate::shell::AppShell`] into [`LocalizationView`].
#[derive(Clone)]
pub struct LocalizationCallbacks {
    /// Open native file picker for localization archives / `.csv` files.
    pub on_import_files: LocActionFn,
    /// Open native folder picker for localization folders.
    pub on_import_folder: LocActionFn,
    /// Scan `<WT_ROOT>/lang/localization.blk` for third-party overlays and open `AdoptSheet`.
    pub on_adopt_loc: LocActionFn,
    /// Display a bottom-right floating toast message.
    pub on_toast: LocToastFn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueryCacheKey {
    revision: u64,
    playset_id: Option<String>,
    scope: LocQueryScope,
    language: String,
    query: String,
    source_filter: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CsvSourceCacheKey {
    revision: u64,
    playset_id: Option<String>,
    target_csv: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffTab {
    Conflicts,
    Clean,
    Added,
}

struct LocDiffSession {
    preview: LocPackDiffPreview,
    active_tab: DiffTab,
    enabled_files: BTreeSet<String>,
    /// O(1) selection flag aligned 1:1 with `preview.plan.entries` (zero per-frame `BTreeSet` cloning).
    /// - Clean overrides start selected.
    /// - Conflicts start unselected (keep current) unless the user picks incoming or clicks
    ///   "Use All Incoming".
    /// - Added keys start unselected unless `include_added_keys` is toggled on or individually checked.
    selected: Vec<bool>,
    /// Cached count of entries that are both in `enabled_files` and `selected`.
    selected_apply_count: usize,
    /// Monotonic version bumped whenever `enabled_files` changes to invalidate `filtered_indices`.
    files_version: u64,
    /// Cached indices into `preview.plan.entries` matching `(active_tab, enabled_files, query)`.
    filtered_indices: Vec<usize>,
    filtered_key: Option<(DiffTab, u64, String)>,
    include_added_keys: bool,
    variant_menu_open: bool,
    lang_menu_open: bool,
    applying: bool,
    diff_scroll: UniformListScrollHandle,
    files_scroll: ScrollHandle,
}

impl LocDiffSession {
    fn from_preview(preview: LocPackDiffPreview) -> Self {
        let enabled_files: BTreeSet<String> = preview.plan.file_stats.keys().cloned().collect();
        let selected: Vec<bool> = preview
            .plan
            .entries
            .iter()
            .map(|e| e.kind == LocDiffKind::CleanOverride)
            .collect();
        let selected_apply_count = selected.iter().filter(|&&b| b).count();
        let active_tab = if preview.plan.conflict_count > 0 {
            DiffTab::Conflicts
        } else if preview.plan.clean_count > 0 {
            DiffTab::Clean
        } else {
            DiffTab::Added
        };
        Self {
            preview,
            active_tab,
            enabled_files,
            selected,
            selected_apply_count,
            files_version: 0,
            filtered_indices: Vec::new(),
            filtered_key: None,
            include_added_keys: false,
            variant_menu_open: false,
            lang_menu_open: false,
            applying: false,
            diff_scroll: UniformListScrollHandle::new(),
            files_scroll: ScrollHandle::new(),
        }
    }

    fn recompute_selected_count(&mut self) {
        self.selected_apply_count = self
            .preview
            .plan
            .entries
            .iter()
            .enumerate()
            .filter(|(idx, e)| self.selected[*idx] && self.enabled_files.contains(&e.target_csv))
            .count();
    }

    fn set_entry_selected(&mut self, entry_idx: usize, next: bool) {
        let Some(slot) = self.selected.get_mut(entry_idx) else {
            return;
        };
        if *slot == next {
            return;
        }
        *slot = next;
        if let Some(entry) = self.preview.plan.entries.get(entry_idx)
            && self.enabled_files.contains(&entry.target_csv)
        {
            if next {
                self.selected_apply_count += 1;
            } else {
                self.selected_apply_count = self.selected_apply_count.saturating_sub(1);
            }
        }
    }

    fn ensure_filtered_indices(&mut self, raw_query: &str) {
        let query_lower = raw_query.trim().to_lowercase();
        let next_key = (self.active_tab, self.files_version, query_lower);
        if self.filtered_key.as_ref() == Some(&next_key) {
            return;
        }
        let target_kind = match self.active_tab {
            DiffTab::Conflicts => LocDiffKind::Conflict,
            DiffTab::Clean => LocDiffKind::CleanOverride,
            DiffTab::Added => LocDiffKind::AddedKey,
        };
        let q = &next_key.2;
        self.filtered_indices.clear();
        for (idx, e) in self.preview.plan.entries.iter().enumerate() {
            if e.kind != target_kind || !self.enabled_files.contains(&e.target_csv) {
                continue;
            }
            if !q.is_empty()
                && !contains_case_insensitive(&e.key, q)
                && !contains_case_insensitive(&e.incoming_value, q)
                && !e
                    .current_value
                    .as_deref()
                    .is_some_and(|v| contains_case_insensitive(v, q))
                && !e
                    .base_value
                    .as_deref()
                    .is_some_and(|v| contains_case_insensitive(v, q))
            {
                continue;
            }
            self.filtered_indices.push(idx);
        }
        self.filtered_key = Some(next_key);
    }

    fn effective_apply_items(&self) -> Vec<LocDiffApplyItem> {
        self.preview
            .plan
            .entries
            .iter()
            .enumerate()
            .filter(|(idx, e)| self.selected[*idx] && self.enabled_files.contains(&e.target_csv))
            .map(|(_, e)| LocDiffApplyItem {
                target_csv: e.target_csv.clone(),
                key: e.key.clone(),
                language: e.language.clone(),
                value: e.incoming_value.clone(),
                base_value: e.base_value.clone(),
            })
            .collect()
    }

    fn selected_apply_count(&self) -> usize {
        self.selected_apply_count
    }

    fn set_all_conflicts(&mut self, use_incoming: bool) {
        for (idx, e) in self.preview.plan.entries.iter().enumerate() {
            if e.kind == LocDiffKind::Conflict {
                self.selected[idx] = use_incoming;
            }
        }
        self.recompute_selected_count();
    }

    fn set_include_added(&mut self, include: bool) {
        self.include_added_keys = include;
        for (idx, e) in self.preview.plan.entries.iter().enumerate() {
            if e.kind == LocDiffKind::AddedKey {
                self.selected[idx] = include;
            }
        }
        self.recompute_selected_count();
    }

    fn toggle_file(&mut self, file_name: &str) {
        if !self.enabled_files.remove(file_name) {
            self.enabled_files.insert(file_name.to_string());
        }
        self.files_version = self.files_version.wrapping_add(1);
        self.filtered_key = None;
        self.recompute_selected_count();
    }

    fn toggle_all_files(&mut self) {
        let total = self.preview.plan.file_stats.len();
        if self.enabled_files.len() == total {
            self.enabled_files.clear();
        } else {
            self.enabled_files = self.preview.plan.file_stats.keys().cloned().collect();
        }
        self.files_version = self.files_version.wrapping_add(1);
        self.filtered_key = None;
        self.recompute_selected_count();
    }
}

#[inline]
fn contains_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.contains(needle_lower) {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle_lower.as_bytes();
        if nb.len() > hb.len() {
            return false;
        }
        return hb.windows(nb.len()).any(|w| {
            w.iter()
                .zip(nb.iter())
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        });
    }
    haystack.to_lowercase().contains(needle_lower)
}

/// Autonomous GPUI feature view for Direct CSV Localization Editing & Pack Diff Review.
pub struct LocalizationView {
    store: Entity<AppStore>,
    callbacks: LocalizationCallbacks,

    // Sidebar & filter state
    sidebar_open: bool,
    sidebar_user_toggled: bool,
    sidebar_scroll: ScrollHandle,
    scope: LocQueryScope,
    selected_language: String,
    source_filter: Option<String>,
    search_input: Entity<TextFieldState>,
    language_menu_open: bool,
    sources_menu_open: bool,
    more_menu_open: bool,

    // Virtualized handle-based table cache (zero per-row String allocations) + async search
    catalog_snapshot: Arc<LocBaseCatalog>,
    workspace_snapshot: Arc<LocWorkspace>,
    query_cache_key: Option<QueryCacheKey>,
    pending_query_key: Option<QueryCacheKey>,
    query_generation: u64,
    query_task: Option<Task<()>>,
    search_debounce_next: bool,
    cached_handles: Vec<LocRowHandle>,
    cached_total: usize,
    table_scroll: UniformListScrollHandle,

    // Inline instant-auto-save cell editing + real-time validation
    editing_cell: Option<(String, String, String, String)>, // (csv, key, lang, initial_value)
    inline_input: Entity<TextFieldState>,
    inline_focus_pending: bool,
    inline_validation_issues: Vec<LocValidationIssue>,

    // Detail edit drawer with live validation & color swatches
    detail_sheet: Entity<DialogState>,
    detail_row: Option<LocRowView>,
    detail_input: Entity<TextFieldState>,
    detail_issues: Vec<LocValidationIssue>,
    detail_colors: Vec<String>,
    detail_scroll: ScrollHandle,

    // Raw CSV syntax-highlighted preview via wingman-editor
    csv_source_mode: bool,
    csv_source_editor: Option<Entity<EditorState>>,
    csv_source_cache_key: Option<CsvSourceCacheKey>,
    csv_source_task: Option<Task<()>>,

    // Global Reset confirmation dialog
    reset_all_dialog: Entity<DialogState>,

    // Copy language column dialog
    copy_lang_dialog: Entity<DialogState>,
    copy_from_lang: String,
    copy_to_lang: String,
    copy_only_empty: bool,
    copy_from_menu_open: bool,
    copy_to_menu_open: bool,
    exporting_pack: bool,

    // Full-width Import Diff Review session
    diff_session: Option<LocDiffSession>,
    diff_search_input: Entity<TextFieldState>,

    _subscriptions: Vec<Subscription>,
}

impl LocalizationView {
    /// Creates a new [`LocalizationView`] bound to `store`.
    pub fn new(
        store: Entity<AppStore>,
        callbacks: LocalizationCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| TextFieldState::new(window, cx));
        let inline_input = cx.new(|cx| TextFieldState::new(window, cx));
        let detail_input = cx.new(|cx| TextFieldState::new(window, cx));
        let diff_search_input = cx.new(|cx| TextFieldState::new(window, cx));
        let reset_all_dialog = cx.new(DialogState::new);
        let detail_sheet = cx.new(DialogState::new);
        let copy_lang_dialog = cx.new(DialogState::new);

        let default_lang = {
            let s = store.read(cx);
            let preferred = match s.locale() {
                crate::i18n::AppLocale::ZhCn => "Chinese",
                crate::i18n::AppLocale::EnUs => "English",
            };
            let langs = &s.manage_snapshot().localization.languages;
            langs
                .iter()
                .find(|l| l.eq_ignore_ascii_case(preferred))
                .or_else(|| langs.first())
                .cloned()
                .unwrap_or_else(|| preferred.to_string())
        };

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, ev: &TextFieldEvent, _window, cx| {
                if matches!(ev, TextFieldEvent::Change) {
                    this.search_debounce_next = true;
                    this.pending_query_key = None;
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &diff_search_input,
            window,
            |_this, _, ev: &TextFieldEvent, _window, cx| {
                if matches!(ev, TextFieldEvent::Change) {
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &inline_input,
            window,
            |this, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Change => {
                    this.refresh_inline_validation(cx);
                    cx.notify();
                }
                TextFieldEvent::PressEnter { .. } | TextFieldEvent::Blur => {
                    this.commit_inline_edit(window, cx);
                }
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &detail_input,
            window,
            |this, _, ev: &TextFieldEvent, _window, cx| {
                if matches!(ev, TextFieldEvent::Change) {
                    this.refresh_detail_validation(cx);
                    cx.notify();
                }
            },
        ));

        Self {
            store,
            callbacks,
            sidebar_open: true,
            sidebar_user_toggled: false,
            sidebar_scroll: ScrollHandle::new(),
            scope: LocQueryScope::AllFiles,
            selected_language: default_lang.clone(),
            source_filter: None,
            search_input,
            language_menu_open: false,
            sources_menu_open: false,
            more_menu_open: false,
            catalog_snapshot: Arc::new(LocBaseCatalog::default()),
            workspace_snapshot: Arc::new(LocWorkspace::new("vanilla")),
            query_cache_key: None,
            pending_query_key: None,
            query_generation: 0,
            query_task: None,
            search_debounce_next: false,
            cached_handles: Vec::new(),
            cached_total: 0,
            table_scroll: UniformListScrollHandle::new(),
            editing_cell: None,
            inline_input,
            inline_focus_pending: false,
            inline_validation_issues: Vec::new(),
            detail_sheet,
            detail_row: None,
            detail_input,
            detail_issues: Vec::new(),
            detail_colors: Vec::new(),
            detail_scroll: ScrollHandle::new(),
            csv_source_mode: false,
            csv_source_editor: None,
            csv_source_cache_key: None,
            csv_source_task: None,
            reset_all_dialog,
            copy_lang_dialog,
            copy_from_lang: String::new(),
            copy_to_lang: default_lang,
            copy_only_empty: true,
            copy_from_menu_open: false,
            copy_to_menu_open: false,
            exporting_pack: false,
            diff_session: None,
            diff_search_input,
            _subscriptions: subscriptions,
        }
    }

    /// Opens the full-width Import Pack Diff Review workspace for `preview`.
    pub fn open_diff_preview(
        &mut self,
        preview: LocPackDiffPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_cell = None;
        self.diff_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        let next_source_path = preview.source_path.clone();
        if let Some(old) = self
            .diff_session
            .replace(LocDiffSession::from_preview(preview))
        {
            let discard_core = if old.preview.source_path != next_source_path {
                Some(self.store.read(cx).core_handle())
            } else {
                None
            };
            Self::drop_diff_session_off_thread(old, discard_core, cx);
        }
        cx.notify();
    }

    /// Closes the Diff Review workspace immediately, discards any cached staged extraction, and
    /// drops its heavy `Send` payload off-thread so discarding a large localization pack never
    /// stalls the UI thread.
    fn close_diff_session(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.diff_session.take() {
            let core = self.store.read(cx).core_handle();
            Self::drop_diff_session_off_thread(old, Some(core), cx);
        }
        cx.notify();
    }

    fn drop_diff_session_off_thread(
        old: LocDiffSession,
        discard_core: Option<Arc<std::sync::Mutex<crate::store::AppCore>>>,
        cx: &App,
    ) {
        let LocDiffSession {
            preview,
            enabled_files,
            selected,
            filtered_indices,
            ..
        } = old;
        cx.background_executor()
            .spawn(async move {
                if let Some(core) = discard_core {
                    discard_staged_on_core(&core, &preview.source_path);
                }
                drop(filtered_indices);
                drop(selected);
                drop(enabled_files);
                drop(preview);
            })
            .detach();
    }

    /// Returns `true` when the Diff Review workspace is currently open.
    pub fn is_diff_review_open(&self) -> bool {
        self.diff_session.is_some()
    }

    /// Invalidates cached query rows so the next render refreshes from [`AppStore`].
    pub fn invalidate_cache(&mut self) {
        self.query_cache_key = None;
        self.pending_query_key = None;
        self.csv_source_cache_key = None;
        self.search_debounce_next = false;
    }

    fn ensure_query_cache(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (revision, playset_id, available_langs) = {
            let s = self.store.read(cx);
            let snap = s.manage_snapshot();
            (
                snap.revision,
                s.manage_playset_id().map(str::to_owned),
                snap.localization.languages.clone(),
            )
        };

        if !available_langs.is_empty()
            && !available_langs
                .iter()
                .any(|l| l.eq_ignore_ascii_case(&self.selected_language))
        {
            self.selected_language = available_langs[0].clone();
        }

        let query = self.search_input.read(cx).value().to_string();
        let next_key = QueryCacheKey {
            revision,
            playset_id: playset_id.clone(),
            scope: self.scope.clone(),
            language: self.selected_language.clone(),
            query: query.clone(),
            source_filter: self.source_filter.clone(),
        };

        if self.query_cache_key.as_ref() == Some(&next_key)
            || self.pending_query_key.as_ref() == Some(&next_key)
        {
            return;
        }

        let debounce = self.search_debounce_next;
        self.search_debounce_next = false;

        let (catalog, workspace) = {
            let core = self.store.read(cx).core_handle();
            let mut guard = core.lock().expect("WingmanCore mutex poisoned");
            guard.loc_query_context(playset_id.as_deref())
        };

        let params = LocQueryParams {
            scope: self.scope.clone(),
            language: self.selected_language.clone(),
            query,
            modified_only: false,
            source_filter: self.source_filter.clone(),
            limit: None,
        };

        let is_fast_scope = matches!(
            self.scope,
            LocQueryScope::ModifiedOnly | LocQueryScope::Favorites
        ) || self.source_filter.is_some();
        let sync_fast_path =
            is_fast_scope || catalog.total_valid_rows() <= SYNC_QUERY_ROW_THRESHOLD;

        if sync_fast_path {
            let (handles, total) = query_workspace_handles(&catalog, &workspace, &params);
            self.query_task = None;
            self.pending_query_key = None;
            self.catalog_snapshot = catalog;
            self.workspace_snapshot = workspace;
            self.cached_handles = handles;
            self.cached_total = total;
            self.query_cache_key = Some(next_key);
            return;
        }

        // Large catalog (> 4,000 rows, e.g. full War Thunder lang/ with 300k+ entries):
        // execute zero-alloc fuzzy search off-thread with Arc snapshots (zero mutex lock!).
        self.query_generation = self.query_generation.wrapping_add(1);
        let generation = self.query_generation;
        self.pending_query_key = Some(next_key.clone());

        self.query_task = Some(cx.spawn_in(window, async move |weak, cx| {
            if debounce {
                cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            }
            let cat_bg = Arc::clone(&catalog);
            let ws_bg = Arc::clone(&workspace);
            let (handles, total) = cx
                .background_executor()
                .spawn(async move { query_workspace_handles(&cat_bg, &ws_bg, &params) })
                .await;

            let _ = weak.update(cx, |view, cx| {
                if view.query_generation != generation {
                    return;
                }
                let old_handles = std::mem::replace(&mut view.cached_handles, handles);
                view.cached_total = total;
                view.catalog_snapshot = catalog;
                view.workspace_snapshot = workspace;
                view.query_cache_key = Some(next_key);
                view.pending_query_key = None;
                view.query_task = None;
                if old_handles.len() > 20_000 {
                    cx.background_executor()
                        .spawn(async move { drop(old_handles) })
                        .detach();
                }
                cx.notify();
            });
        }));
    }

    fn ensure_csv_source_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let LocQueryScope::File(ref target_csv) = self.scope else {
            self.csv_source_mode = false;
            return;
        };
        let (revision, playset_id) = {
            let s = self.store.read(cx);
            (
                s.manage_snapshot().revision,
                s.manage_playset_id().map(str::to_owned),
            )
        };
        let key = CsvSourceCacheKey {
            revision,
            playset_id: playset_id.clone(),
            target_csv: target_csv.clone(),
        };
        if self.csv_source_cache_key.as_ref() == Some(&key) && self.csv_source_editor.is_some() {
            return;
        }
        let target_csv = target_csv.clone();
        let row_estimate = self
            .catalog_snapshot
            .files
            .get(&target_csv)
            .map(|f| f.sorted_valid_rows.len())
            .unwrap_or(0);

        if row_estimate <= SYNC_CSV_PREVIEW_ROW_THRESHOLD {
            let core = self.store.read(cx).core_handle();
            let content = {
                let guard = core.lock().expect("WingmanCore mutex poisoned");
                guard
                    .render_effective_csv_preview(playset_id.as_deref(), &target_csv)
                    .unwrap_or_default()
            };
            self.apply_csv_editor_content(content, key, window, cx);
            return;
        }

        // Large CSV file: serialize off-thread so toggling Raw CSV never blocks the UI thread.
        self.csv_source_cache_key = Some(key.clone());
        if self.csv_source_editor.is_none() {
            self.csv_source_editor = Some(create_editor_state(
                EditorLanguage::Csv,
                "",
                true,
                window,
                cx,
            ));
        }
        let core = self.store.read(cx).core_handle();
        self.csv_source_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let content = cx
                .background_executor()
                .spawn(async move {
                    let guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard
                        .render_effective_csv_preview(playset_id.as_deref(), &target_csv)
                        .unwrap_or_default()
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                if view.csv_source_cache_key.as_ref() == Some(&key) {
                    view.apply_csv_editor_content(content, key, window, cx);
                    cx.notify();
                }
            });
        }));
    }

    fn apply_csv_editor_content(
        &mut self,
        content: String,
        key: CsvSourceCacheKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &self.csv_source_editor {
            editor.update(cx, |ed, cx| ed.set_value(content, window, cx));
        } else {
            self.csv_source_editor = Some(create_editor_state(
                EditorLanguage::Csv,
                content,
                true,
                window,
                cx,
            ));
        }
        self.csv_source_cache_key = Some(key);
    }

    fn validate_entry_text(
        &self,
        target_csv: &str,
        key: &str,
        language: &str,
        edited: &str,
        cx: &App,
    ) -> Vec<LocValidationIssue> {
        let core = self.store.read(cx).core_handle();
        let guard = core.lock().expect("WingmanCore mutex poisoned");
        guard.validate_loc_entry_text(target_csv, key, language, edited)
    }

    fn refresh_inline_validation(&mut self, cx: &App) {
        if let Some((csv, key, lang, _)) = self.editing_cell.clone() {
            let val = self.inline_input.read(cx).value().to_string();
            self.inline_validation_issues = self.validate_entry_text(&csv, &key, &lang, &val, cx);
        } else {
            self.inline_validation_issues.clear();
        }
    }

    fn refresh_detail_validation(&mut self, cx: &App) {
        if let Some(row) = self.detail_row.clone() {
            let val = self.detail_input.read(cx).value().to_string();
            self.detail_issues =
                self.validate_entry_text(&row.target_csv, &row.key, &row.language, &val, cx);
            self.detail_colors = extract_color_tags(&val);
        } else {
            self.detail_issues.clear();
            self.detail_colors.clear();
        }
    }

    fn open_detail_drawer(&mut self, row: LocRowView, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_cell = None;
        self.inline_validation_issues.clear();
        let val = row.current_value.clone();
        self.detail_input
            .update(cx, |input, cx| input.set_value(val.clone(), window, cx));
        self.detail_issues =
            self.validate_entry_text(&row.target_csv, &row.key, &row.language, &val, cx);
        self.detail_colors = extract_color_tags(&val);
        self.detail_row = Some(row);
        self.detail_sheet.update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn save_detail_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.detail_row.clone() else {
            return;
        };
        let next_value = self.detail_input.read(cx).value().to_string();
        if next_value != row.current_value {
            self.save_loc_entry(
                row.target_csv.clone(),
                row.key.clone(),
                row.language.clone(),
                next_value,
                window,
                cx,
            );
        }
        self.detail_sheet.update(cx, |d, cx| d.close(window, cx));
        cx.notify();
    }

    fn run_export_paradigm_a_pack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting_pack {
            return;
        }
        let (core, playset_id, pack_name) = {
            let s = self.store.read(cx);
            let name = s
                .manage_playset_name()
                .map(str::to_owned)
                .unwrap_or_else(|| "wingman_loc_pack".to_string());
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                name,
            )
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                rust_i18n::t!("loc_editor.export_pack_pick_prompt")
                    .into_owned()
                    .into(),
            ),
        });
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(out_dir) = paths.into_iter().next() else {
                return;
            };
            let _ = weak.update(cx, |view, cx| {
                view.exporting_pack = true;
                cx.notify();
            });
            let res = cx
                .background_executor()
                .spawn(async move {
                    let guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard
                        .export_loc_workspace_as_pack(playset_id.as_deref(), &pack_name, &out_dir)
                        .map_err(Box::new)
                })
                .await;

            let _ = cx.update(|window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.exporting_pack = false;
                    cx.notify();
                });
                let msg = match res {
                    Ok(report) => rust_i18n::t!(
                        "loc_editor.export_pack_done",
                        count = report.total_entries_written,
                        pack = report.pack_dir_name
                    )
                    .into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn open_copy_lang_dialog(
        &mut self,
        available_langs: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if available_langs.len() < 2 {
            return;
        }
        self.copy_to_lang = self.selected_language.clone();
        self.copy_from_lang = available_langs
            .iter()
            .find(|l| !l.eq_ignore_ascii_case(&self.copy_to_lang))
            .cloned()
            .unwrap_or_else(|| available_langs[0].clone());
        self.copy_only_empty = true;
        self.copy_from_menu_open = false;
        self.copy_to_menu_open = false;
        self.copy_lang_dialog.update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn confirm_copy_language_column(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.copy_from_lang.is_empty()
            || self.copy_to_lang.is_empty()
            || self.copy_from_lang.eq_ignore_ascii_case(&self.copy_to_lang)
        {
            return false;
        }
        let (core, playset_id, is_locked) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
            )
        };
        let Some(playset_id) = playset_id else {
            return true;
        };
        if is_locked {
            return true;
        }

        let from_lang = self.copy_from_lang.clone();
        let to_lang = self.copy_to_lang.clone();
        let only_empty = self.copy_only_empty;
        let from_toast = from_lang.clone();
        let to_toast = to_lang.clone();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.copy_loc_language_column(
                            Some(&playset_id),
                            &from_lang,
                            &to_lang,
                            only_empty,
                        )
                        .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.invalidate_cache();
                    cx.notify();
                });
                let msg = match res {
                    Ok(count) => rust_i18n::t!(
                        "loc_editor.copy_lang.done",
                        count = count,
                        from = from_toast,
                        to = to_toast
                    )
                    .into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
        true
    }

    fn begin_inline_edit(&mut self, row: &LocRowView, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_cell = Some((
            row.target_csv.clone(),
            row.key.clone(),
            row.language.clone(),
            row.current_value.clone(),
        ));
        let val = row.current_value.clone();
        self.inline_input.update(cx, |input, cx| {
            input.set_value(val, window, cx);
        });
        self.refresh_inline_validation(cx);
        self.inline_focus_pending = true;
        cx.notify();
    }

    fn commit_inline_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target_csv, key, language, initial_value)) = self.editing_cell.take() else {
            return;
        };
        self.inline_validation_issues.clear();
        let next_value = self.inline_input.read(cx).value().to_string();
        if next_value == initial_value {
            cx.notify();
            return;
        }
        self.save_loc_entry(target_csv, key, language, next_value, window, cx);
    }

    fn save_loc_entry(
        &mut self,
        target_csv: String,
        key: String,
        language: String,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, playset_id, is_locked) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
            )
        };
        let Some(playset_id) = playset_id else {
            return;
        };
        if is_locked {
            return;
        }

        let manual_label = rust_i18n::t!("loc_editor.source_manual").into_owned();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let key_for_toast = key.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.set_loc_entry(
                            &playset_id,
                            &target_csv,
                            &key,
                            &language,
                            value,
                            &manual_label,
                        )
                        .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.invalidate_cache();
                    cx.notify();
                });
                let msg = match res {
                    Ok(_) => {
                        rust_i18n::t!("loc_editor.saved_toast", key = key_for_toast).into_owned()
                    }
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn revert_single_entry(
        &mut self,
        target_csv: String,
        key: String,
        language: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, playset_id, is_locked) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
            )
        };
        let Some(playset_id) = playset_id else {
            return;
        };
        if is_locked {
            return;
        }
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let key_for_toast = key.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.revert_loc_entry(&playset_id, &target_csv, &key, &language)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.invalidate_cache();
                    cx.notify();
                });
                let msg = match res {
                    Ok(_) => rust_i18n::t!("loc_editor.reset_row_toast", key = key_for_toast)
                        .into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn revert_source_batch(
        &mut self,
        source_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, playset_id, is_locked) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
            )
        };
        let Some(playset_id) = playset_id else {
            return;
        };
        if is_locked {
            return;
        }
        if self.source_filter.as_deref() == Some(source_id.as_str()) {
            self.source_filter = None;
        }
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.revert_loc_source(&playset_id, &source_id)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.invalidate_cache();
                    cx.notify();
                });
                let msg = match res {
                    Ok((count, _)) => {
                        rust_i18n::t!("loc_editor.source_reverted_toast", count = count)
                            .into_owned()
                    }
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn confirm_reset_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (core, playset_id, is_locked) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
            )
        };
        let Some(playset_id) = playset_id else {
            return;
        };
        if is_locked {
            return;
        }
        self.source_filter = None;
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.revert_all_loc_entries(&playset_id).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.invalidate_cache();
                    cx.notify();
                });
                let msg = match res {
                    Ok((count, _)) => {
                        rust_i18n::t!("loc_editor.reset_all_toast", count = count).into_owned()
                    }
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn run_enable_test_localization(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.enable_test_localization().map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.invalidate_cache();
                    cx.notify();
                });
                let msg = match res {
                    Ok(()) => rust_i18n::t!("loc_editor.test_loc_enabled_toast").into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn run_refresh_lang(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (_, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.refresh_loc_base();
                        Ok(())
                    })
                })
                .await;

            let _ = cx.update(|_window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.invalidate_cache();
                    cx.notify();
                });
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Favorite Toggle (Instant local workspace save, zero <WT_ROOT> touch)
    // -------------------------------------------------------------------------

    fn toggle_favorite(
        &mut self,
        row_index: usize,
        target_csv: String,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let Some(playset_id) = playset_id else {
            return;
        };

        // Optimistic instant UI toggle so the star flips on the very next frame with zero lag!
        if let Some(handle) = self.cached_handles.get_mut(row_index) {
            handle.is_favorite = !handle.is_favorite;
            if self.scope == LocQueryScope::Favorites && !handle.is_favorite {
                self.cached_handles.remove(row_index);
                self.cached_total = self.cached_total.saturating_sub(1);
            }
            cx.notify();
        }

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.toggle_loc_favorite(&playset_id, &target_csv, &key)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |_view, cx| {
                    cx.notify();
                });
                if let Err(err) = res {
                    on_toast(format_core_error(&err).into(), window, cx);
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Import Pack Diff Review Actions
    // -------------------------------------------------------------------------

    fn reload_diff_preview(
        &mut self,
        source_path: PathBuf,
        variant_id: Option<String>,
        language_filter: Option<String>,
        include_unreferenced: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard
                        .preview_loc_pack_diff_mut(
                            playset_id.as_deref(),
                            &source_path,
                            variant_id.as_deref(),
                            language_filter.as_deref(),
                            include_unreferenced,
                        )
                        .map_err(Box::new)
                })
                .await;

            let _ = cx.update(|window, cx| match res {
                Ok(preview) => {
                    let _ = weak.update(cx, |view, cx| {
                        view.open_diff_preview(preview, window, cx);
                    });
                }
                Err(err) => {
                    on_toast(format_core_error(&err).into(), window, cx);
                }
            });
        })
        .detach();
    }

    fn apply_diff_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.diff_session.as_mut() else {
            return;
        };
        if session.applying {
            return;
        }
        let items = session.effective_apply_items();
        if items.is_empty() {
            return;
        }
        let (core, playset_id, is_locked) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
            )
        };
        let Some(playset_id) = playset_id else {
            return;
        };
        if is_locked {
            return;
        }

        let pack_name = session.preview.plan.pack_name.clone();
        let paradigm = session.preview.plan.paradigm;
        session.applying = true;
        cx.notify();

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let pack_for_toast = pack_name.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.apply_loc_pack_diff(&playset_id, &pack_name, paradigm, &items)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok((_, count, _)) => {
                        let _ = weak.update(cx, |view, cx| {
                            view.close_diff_session(cx);
                            view.invalidate_cache();
                        });
                        let msg = rust_i18n::t!(
                            "loc_editor.diff.applied_toast",
                            count = count,
                            pack = pack_for_toast
                        )
                        .into_owned();
                        on_toast(msg.into(), window, cx);
                    }
                    Err(err) => {
                        let _ = weak.update(cx, |view, cx| {
                            if let Some(sess) = view.diff_session.as_mut() {
                                sess.applying = false;
                            }
                            cx.notify();
                        });
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Rendering: Toolbar, Sidebar, Table / Raw CSV, Detail Sheet, Diff Review
    // -------------------------------------------------------------------------

    fn render_toolbar(
        &self,
        is_read_only: bool,
        available_langs: &[String],
        sources: &[LocSourceSummary],
        modified_entry_count: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        let weak_lang_open = weak.clone();
        let weak_src_open = weak.clone();
        let weak_reset = weak.clone();

        let on_files_primary = Rc::clone(&self.callbacks.on_import_files);
        let on_files_menu = Rc::clone(&self.callbacks.on_import_files);
        let on_folder_menu = Rc::clone(&self.callbacks.on_import_folder);
        let on_adopt_loc = Rc::clone(&self.callbacks.on_adopt_loc);
        let has_game_dir = self.store.read(cx).snapshot().overview.game_dir.is_some();

        let mut import_items = vec![
            MenuItem::new(
                "loc-import-files",
                rust_i18n::t!("manage.import_files").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::UPLOAD_FILE).size(px(18.)))
            .on_activate(move |window, cx| on_files_menu(window, cx)),
            MenuItem::new(
                "loc-import-folder",
                rust_i18n::t!("manage.import_folder").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::DRIVE_FOLDER_UPLOAD).size(px(18.)))
            .on_activate(move |window, cx| on_folder_menu(window, cx)),
        ];
        if has_game_dir {
            import_items.push(MenuItem::divider("loc-import-divider"));
            import_items.push(
                MenuItem::new(
                    "loc-adopt-local",
                    rust_i18n::t!("manage.adopt_localization").into_owned(),
                )
                .leading(|| symbol_icon(Symbol::FOLDER_OPEN).size(px(18.)))
                .on_activate(move |window, cx| on_adopt_loc(window, cx)),
            );
        }

        // Language column menu
        let selected_item_style = MenuItemStyle {
            container: Some(ColorRole::SecondaryContainer),
            content: Some(ColorRole::OnSecondaryContainer),
            ..MenuItemStyle::default()
        };
        let lang_items: Vec<MenuItem> = available_langs
            .iter()
            .map(|lang| {
                let l_clone = lang.clone();
                let weak_pick = weak.clone();
                let is_sel = lang.eq_ignore_ascii_case(&self.selected_language);
                let mut item =
                    MenuItem::new(SharedString::from(format!("loc-lang-{lang}")), lang.clone())
                        .on_activate(move |_, cx| {
                            let _ = weak_pick.update(cx, |view, cx| {
                                view.selected_language = l_clone.clone();
                                view.editing_cell = None;
                                view.invalidate_cache();
                                cx.notify();
                            });
                        });
                if is_sel {
                    item = item.appearance(selected_item_style);
                }
                item
            })
            .collect();

        let lang_menu = Menu::new(
            "loc-language-menu",
            Button::tonal("loc-language-trigger", self.selected_language.clone())
                .size(ControlSize::Small)
                .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                .trailing_icon(symbol_icon(Symbol::ARROW_DROP_DOWN))
                .disabled(available_langs.is_empty()),
            lang_items,
        )
        .anchor(Anchor::TopRight)
        .open(self.language_menu_open)
        .on_open_change(move |open, _, cx| {
            let _ = weak_lang_open.update(cx, |view, cx| {
                view.language_menu_open = open;
                cx.notify();
            });
        });

        // Sources menu (filter by origin batch OR one-click batch revert!)
        let mut source_items = Vec::new();
        {
            let weak_all = weak.clone();
            let mut all_item = MenuItem::new(
                "loc-source-all",
                rust_i18n::t!("loc_editor.sources_all").into_owned(),
            )
            .on_activate(move |_, cx| {
                let _ = weak_all.update(cx, |view, cx| {
                    view.source_filter = None;
                    view.invalidate_cache();
                    cx.notify();
                });
            });
            if self.source_filter.is_none() {
                all_item = all_item.appearance(selected_item_style);
            }
            source_items.push(all_item);
        }
        if !sources.is_empty() {
            source_items.push(MenuItem::divider("loc-sources-divider"));
        }
        let revert_tip = rust_i18n::t!("loc_editor.source_revert_btn").into_owned();
        let trash_color = role_color(ColorRole::OnSurfaceVariant, window, cx);
        let trash_hover_bg = role_color(ColorRole::ErrorContainer, window, cx);
        let trash_hover_fg = role_color(ColorRole::OnErrorContainer, window, cx);
        for src in sources {
            let src_id_sel = src.id.clone();
            let src_id_rev = src.id.clone();
            let weak_pick = weak.clone();
            let weak_rev = weak.clone();
            let is_sel = self.source_filter.as_deref() == Some(src.id.as_str());
            let display = if src.kind == LocSourceKind::Manual {
                format!(
                    "{} ({})",
                    rust_i18n::t!("loc_editor.source_manual"),
                    src.entry_count
                )
            } else {
                format!("{} ({})", src.label, src.entry_count)
            };
            let btn_id = SharedString::from(format!("loc-source-revert-{}", src.id));
            let a11y_rev = format!("{revert_tip}: {}", src.label);
            let mut item = MenuItem::new(
                SharedString::from(format!("loc-source-item-{}", src.id)),
                display,
            )
            .on_activate(move |_, cx| {
                let _ = weak_pick.update(cx, |view, cx| {
                    view.source_filter = Some(src_id_sel.clone());
                    view.invalidate_cache();
                    cx.notify();
                });
            })
            .trailing(move || {
                let id_for_click = src_id_rev.clone();
                let weak_for_click = weak_rev.clone();
                div()
                    .id(btn_id.clone())
                    .role(Role::Button)
                    .aria_label(a11y_rev.clone())
                    .size(px(26.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!is_read_only, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(trash_hover_bg).text_color(trash_hover_fg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let _ = weak_for_click.update(cx, |view, cx| {
                                    view.sources_menu_open = false;
                                    view.revert_source_batch(id_for_click.clone(), window, cx);
                                });
                            })
                    })
                    .child(symbol_icon(Symbol::UNDO).size(px(16.)).color_override(
                        if is_read_only {
                            trash_color.opacity(0.35)
                        } else {
                            trash_color
                        },
                    ))
            });
            if is_sel {
                item = item.appearance(selected_item_style);
            }
            source_items.push(item);
        }

        let sources_label = if sources.is_empty() {
            rust_i18n::t!("loc_editor.sources_btn").into_owned()
        } else {
            format!(
                "{} ({})",
                rust_i18n::t!("loc_editor.sources_btn"),
                sources.len()
            )
        };
        let sources_menu = Menu::new(
            "loc-sources-menu",
            Button::tonal("loc-sources-trigger", sources_label)
                .size(ControlSize::Small)
                .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                .trailing_icon(symbol_icon(Symbol::ARROW_DROP_DOWN))
                .disabled(sources.is_empty()),
            source_items,
        )
        .anchor(Anchor::TopRight)
        .appearance(MenuSurfaceStyle::expressive())
        .content(|| div().w(px(240.)).h(px(0.)))
        .open(self.sources_menu_open)
        .on_open_change(move |open, _, cx| {
            let _ = weak_src_open.update(cx, |view, cx| {
                view.sources_menu_open = open;
                cx.notify();
            });
        });

        let weak_clear = weak.clone();
        let on_search_cleared: LocActionFn = Rc::new(move |_, cx| {
            let _ = weak_clear.update(cx, |view, cx| {
                view.invalidate_cache();
                cx.notify();
            });
        });
        let search_placeholder = rust_i18n::t!("loc_editor.search_placeholder").into_owned();
        let search_field = render_toolbar_search_field(
            "loc-search-input",
            "loc-search-clear",
            search_placeholder.clone(),
            search_placeholder,
            &self.search_input,
            TOOLBAR_CONTROL_HEIGHT_PX,
            Some(on_search_cleared),
            window,
            cx,
        );

        let weak_toggle = weak.clone();
        let weak_more_open = weak.clone();
        let weak_export = weak.clone();
        let weak_copy = weak.clone();
        let langs_for_copy = available_langs.to_vec();
        let more_items = vec![
            MenuItem::new(
                "loc-action-export-pack",
                rust_i18n::t!("loc_editor.export_pack_btn").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::FILE_DOWNLOAD).size(px(18.)))
            .disabled(modified_entry_count == 0 || self.exporting_pack)
            .on_activate(move |window, cx| {
                let _ = weak_export.update(cx, |v, cx| {
                    v.more_menu_open = false;
                    v.run_export_paradigm_a_pack(window, cx);
                });
            }),
            MenuItem::new(
                "loc-action-copy-lang",
                rust_i18n::t!("loc_editor.copy_lang.menu_btn").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::CONTENT_COPY).size(px(18.)))
            .disabled(is_read_only || available_langs.len() < 2)
            .on_activate(move |window, cx| {
                let langs = langs_for_copy.clone();
                let _ = weak_copy.update(cx, |v, cx| {
                    v.more_menu_open = false;
                    v.open_copy_lang_dialog(&langs, window, cx);
                });
            }),
        ];
        let more_menu = Menu::new(
            "loc-more-menu",
            IconButton::standard(
                "loc-more-trigger",
                rust_i18n::t!("loc_editor.more_actions_tip").into_owned(),
                symbol_icon(Symbol::MORE_VERT),
            )
            .size(ControlSize::Small),
            more_items,
        )
        .anchor(Anchor::TopRight)
        .open(self.more_menu_open)
        .on_open_change(move |open, _, cx| {
            let _ = weak_more_open.update(cx, |view, cx| {
                view.more_menu_open = open;
                cx.notify();
            });
        });

        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Tooltip::plain(
                        "loc-sidebar-toggle-tip",
                        IconButton::standard(
                            "loc-sidebar-toggle",
                            rust_i18n::t!("loc_editor.toggle_sidebar").into_owned(),
                            symbol_icon(Symbol::MENU),
                        )
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |_, cx| {
                            let _ = weak_toggle.update(cx, |view, cx| {
                                view.sidebar_user_toggled = true;
                                view.sidebar_open = !view.sidebar_open;
                                cx.notify();
                            });
                        }),
                        rust_i18n::t!("loc_editor.toggle_sidebar").into_owned(),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(140.))
                            .max_w(px(300.))
                            .child(search_field),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .child(lang_menu)
                    .child(sources_menu)
                    .child(
                        Button::outlined(
                            "loc-reset-all-btn",
                            rust_i18n::t!("loc_editor.reset_all_btn").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                        .leading_icon(symbol_icon(Symbol::RESTART_ALT))
                        .disabled(is_read_only || modified_entry_count == 0)
                        .on_activate(move |window, cx| {
                            let _ = weak_reset.update(cx, |view, cx| {
                                view.reset_all_dialog.update(cx, |d, cx| d.open(window, cx));
                                cx.notify();
                            });
                        }),
                    )
                    .child(more_menu)
                    .child(
                        SplitButton::new(
                            "loc-import-split",
                            rust_i18n::t!("manage.import_action").into_owned(),
                            rust_i18n::t!("manage.import_more_label").into_owned(),
                            import_items,
                        )
                        .variant(ButtonVariant::FilledTonal)
                        .size(ControlSize::Small)
                        .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                        .menu_anchor(Anchor::TopRight)
                        .leading_icon(symbol_icon(Symbol::UPLOAD))
                        .on_activate(move |window, cx| on_files_primary(window, cx)),
                    ),
            )
    }

    fn render_sidebar(
        &self,
        csv_files: &[wingman_core::LocFileSummary],
        modified_entry_count: usize,
        favorite_entry_count: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        let bg = role_color(ColorRole::SurfaceContainerLow, window, cx);
        let active_bg = role_color(ColorRole::SecondaryContainer, window, cx);
        let active_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
        let hover_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);
        let on_surface = role_color(ColorRole::OnSurface, window, cx);
        let on_variant = role_color(ColorRole::OnSurfaceVariant, window, cx);

        let make_row = |id: SharedString,
                        label: String,
                        icon: Symbol,
                        count: Option<usize>,
                        selected: bool,
                        target_scope: LocQueryScope| {
            let weak_click = weak.clone();
            gpui_base::Button::new(id)
                .role(Role::Button)
                .accessibility_label(label.clone())
                .aria_selected(selected)
                .w_full()
                .h(px(34.))
                .px(px(10.))
                .rounded(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .cursor_pointer()
                .when(selected, |d| d.bg(active_bg))
                .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, _, cx| {
                    let _ = weak_click.update(cx, |view, cx| {
                        view.scope = target_scope.clone();
                        if !matches!(view.scope, LocQueryScope::File(_)) {
                            view.csv_source_mode = false;
                        }
                        view.editing_cell = None;
                        view.invalidate_cache();
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(symbol_icon(icon).size(px(16.)).color_override(if selected {
                            active_fg
                        } else {
                            on_variant
                        }))
                        .child(
                            Text::label_medium(label)
                                .color_override(if selected { active_fg } else { on_surface })
                                .truncate_to_container(),
                        ),
                )
                .when_some(count.filter(|&c| c > 0), |d, c| {
                    d.child(tonal_pill(
                        &c.to_string(),
                        if selected {
                            ColorRole::Primary
                        } else {
                            ColorRole::PrimaryContainer
                        },
                        if selected {
                            ColorRole::OnPrimary
                        } else {
                            ColorRole::OnPrimaryContainer
                        },
                        true,
                        window,
                        cx,
                    ))
                })
        };

        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(8.))
            .child(
                div().px(px(8.)).py(px(4.)).child(
                    Text::label_small(rust_i18n::t!("loc_editor.section_views").into_owned())
                        .color(ColorRole::OnSurfaceVariant),
                ),
            )
            .child(make_row(
                "loc-scope-all".into(),
                rust_i18n::t!("loc_editor.scope_all").into_owned(),
                Symbol::FOLDER_OPEN,
                None,
                self.scope == LocQueryScope::AllFiles,
                LocQueryScope::AllFiles,
            ))
            .child(make_row(
                "loc-scope-modified".into(),
                rust_i18n::t!("loc_editor.scope_modified").into_owned(),
                Symbol::EDIT,
                Some(modified_entry_count),
                self.scope == LocQueryScope::ModifiedOnly,
                LocQueryScope::ModifiedOnly,
            ))
            .child(make_row(
                "loc-scope-favorites".into(),
                rust_i18n::t!("loc_editor.scope_favorites").into_owned(),
                Symbol::STAR,
                Some(favorite_entry_count),
                self.scope == LocQueryScope::Favorites,
                LocQueryScope::Favorites,
            ))
            .child(div().py(px(6.)).child(Divider::horizontal()))
            .child(
                div().px(px(8.)).py(px(4.)).child(
                    Text::label_small(format!(
                        "{} ({})",
                        rust_i18n::t!("loc_editor.section_files"),
                        csv_files.len()
                    ))
                    .color(ColorRole::OnSurfaceVariant),
                ),
            );

        for file in csv_files {
            let selected = matches!(&self.scope, LocQueryScope::File(f) if f == &file.file_name);
            list = list.child(make_row(
                SharedString::from(format!("loc-file-{}", file.file_name)),
                file.file_name.clone(),
                Symbol::DESCRIPTION,
                Some(file.modified_count),
                selected,
                LocQueryScope::File(file.file_name.clone()),
            ));
        }

        div()
            .relative()
            .w(px(SIDEBAR_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .rounded(px(16.))
            .bg(bg)
            .overflow_hidden()
            .child(
                div()
                    .id("loc-sidebar-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar_scroll)
                    .child(list),
            )
            .child(Scrollbar::vertical(
                "loc-sidebar-scrollbar",
                &self.sidebar_scroll,
            ))
    }

    fn render_table_pane(
        &mut self,
        is_read_only: bool,
        is_vanilla: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let surface_bg = role_color(ColorRole::SurfaceContainerLow, window, cx);
        let header_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);
        let divider_col = role_color(ColorRole::OutlineVariant, window, cx).opacity(0.45);
        let show_file_pill = !matches!(self.scope, LocQueryScope::File(_));
        let can_show_csv_toggle = matches!(self.scope, LocQueryScope::File(_));

        if self.csv_source_mode && can_show_csv_toggle {
            self.ensure_csv_source_editor(window, cx);
        }

        let weak_mode_table = cx.entity().downgrade();
        let weak_mode_csv = cx.entity().downgrade();

        let header_bar = div()
            .w_full()
            .h(px(36.))
            .px(px(12.))
            .bg(header_bg)
            .flex()
            .items_center()
            .gap(px(10.))
            .when(!self.csv_source_mode, |row| {
                row.child(
                    div().w(px(210.)).flex_shrink_0().child(
                        Text::label_medium(rust_i18n::t!("loc_editor.col_key").into_owned())
                            .color(ColorRole::OnSurfaceVariant),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Text::label_medium(rust_i18n::t!("loc_editor.col_base").into_owned())
                            .color(ColorRole::OnSurfaceVariant),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Text::label_medium(rust_i18n::t!("loc_editor.col_current").into_owned())
                            .color(ColorRole::OnSurfaceVariant),
                    ),
                )
            })
            .when(self.csv_source_mode, |row| {
                let title = match &self.scope {
                    LocQueryScope::File(f) => f.clone(),
                    _ => String::new(),
                };
                row.child(
                    div().flex_1().min_w_0().child(
                        Text::label_medium(title)
                            .monospace(true)
                            .color(ColorRole::OnSurface),
                    ),
                )
            })
            .when(can_show_csv_toggle, |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .flex_shrink_0()
                        .child(
                            Chip::filter(
                                "loc-mode-table",
                                rust_i18n::t!("loc_editor.view_table").into_owned(),
                            )
                            .tonal(true)
                            .selected(!self.csv_source_mode)
                            .on_change(move |_, _, cx| {
                                let _ = weak_mode_table.update(cx, |v, cx| {
                                    v.csv_source_mode = false;
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Chip::filter(
                                "loc-mode-csv",
                                rust_i18n::t!("loc_editor.view_csv").into_owned(),
                            )
                            .tonal(true)
                            .selected(self.csv_source_mode)
                            .on_change(move |_, _, cx| {
                                let _ = weak_mode_csv.update(cx, |v, cx| {
                                    v.csv_source_mode = true;
                                    v.editing_cell = None;
                                    cx.notify();
                                });
                            }),
                        ),
                )
            })
            .when(!can_show_csv_toggle, |row| {
                row.child(
                    div().w(px(88.)).flex_shrink_0().flex().justify_end().child(
                        Text::label_small(self.cached_total.to_string())
                            .monospace(true)
                            .color(ColorRole::OnSurfaceVariant),
                    ),
                )
            });

        let body: AnyElement = if self.csv_source_mode
            && let Some(editor) = self.csv_source_editor.clone()
        {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(8.))
                .child(
                    CodeEditor::new("loc-raw-csv-editor", &editor)
                        .readonly(true)
                        .show_gutter(true),
                )
                .into_any_element()
        } else if self.cached_handles.is_empty() {
            let (empty_title, empty_icon) = if self.scope == LocQueryScope::Favorites {
                (
                    rust_i18n::t!("loc_editor.empty_favorites").into_owned(),
                    Symbol::STAR,
                )
            } else {
                (
                    rust_i18n::t!("loc_editor.empty_rows").into_owned(),
                    Symbol::TRANSLATE,
                )
            };
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(EmptyView::new("loc-empty-rows", empty_title).icon(symbol_icon(empty_icon)))
                .into_any_element()
        } else {
            let row_count = self.cached_handles.len();
            let list = uniform_list(
                "loc-csv-uniform-list",
                row_count,
                cx.processor(move |view, range: std::ops::Range<usize>, window, cx| {
                    let mod_bg =
                        role_color(ColorRole::SecondaryContainer, window, cx).opacity(0.22);
                    let accent_bar = role_color(ColorRole::Primary, window, cx);
                    let hover_bg =
                        role_color(ColorRole::SurfaceContainerHigh, window, cx).opacity(0.55);
                    let warn_col = role_color(ColorRole::Error, window, cx);
                    let fav_active_col = role_color(ColorRole::Primary, window, cx);
                    let fav_idle_col = role_color(ColorRole::OnSurfaceVariant, window, cx);
                    let fav_add_tip = rust_i18n::t!("loc_editor.favorite_add_tip").into_owned();
                    let fav_remove_tip =
                        rust_i18n::t!("loc_editor.favorite_remove_tip").into_owned();
                    let detail_tip = rust_i18n::t!("loc_editor.detail_drawer_tip").into_owned();
                    let reset_tip = rust_i18n::t!("loc_editor.reset_row_tip").into_owned();
                    let weak = cx.entity().downgrade();

                    range
                        .map(|ix| {
                            let handle = &view.cached_handles[ix];
                            let row = materialize_row_handle(
                                &view.catalog_snapshot,
                                &view.workspace_snapshot,
                                handle,
                                &view.selected_language,
                            );
                            let is_editing =
                                view.editing_cell.as_ref().is_some_and(|(c, k, l, _)| {
                                    c == &row.target_csv && k == &row.key && l == &row.language
                                });
                            let row_for_edit = row.clone();
                            let row_for_detail = row.clone();
                            let csv_fav = row.target_csv.clone();
                            let key_fav = row.key.clone();
                            let csv_rev = row.target_csv.clone();
                            let key_rev = row.key.clone();
                            let lang_rev = row.language.clone();
                            let weak_edit = weak.clone();
                            let weak_detail = weak.clone();
                            let weak_fav = weak.clone();
                            let weak_rev = weak.clone();
                            let is_fav = handle.is_favorite;
                            let fav_tip = if is_fav {
                                fav_remove_tip.clone()
                            } else {
                                fav_add_tip.clone()
                            };
                            let fav_icon = if is_fav {
                                symbol_icon_filled(Symbol::STAR).color_override(fav_active_col)
                            } else {
                                symbol_icon(Symbol::STAR).color_override(fav_idle_col)
                            };

                            let current_cell: AnyElement = if is_editing {
                                let has_issues = !view.inline_validation_issues.is_empty();
                                let has_error = view
                                    .inline_validation_issues
                                    .iter()
                                    .any(|i| i.severity == LocValidationSeverity::Error);
                                let issue_tip = view
                                    .inline_validation_issues
                                    .iter()
                                    .map(format_validation_issue)
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            TextField::outlined(
                                                SharedString::from(format!(
                                                    "loc-inline-input-{ix}"
                                                )),
                                                row.key.clone(),
                                                &view.inline_input,
                                            )
                                            .show_label(false)
                                            .when(has_issues, |tf| tf.error(""))
                                            .min_height(px(32.)),
                                        ),
                                    )
                                    .when(has_issues, |d| {
                                        d.child(Tooltip::plain(
                                            SharedString::from(format!(
                                                "loc-inline-issue-tip-{ix}"
                                            )),
                                            div().flex_shrink_0().flex().items_center().child(
                                                symbol_icon(if has_error {
                                                    Symbol::ERROR
                                                } else {
                                                    Symbol::WARNING
                                                })
                                                .size(px(16.))
                                                .color_override(warn_col),
                                            ),
                                            issue_tip,
                                        ))
                                    })
                                    .into_any_element()
                            } else {
                                gpui_base::Button::new(SharedString::from(format!(
                                    "loc-cell-current-{ix}"
                                )))
                                .role(Role::Button)
                                .accessibility_label(format!("{}: {}", row.key, row.current_value))
                                .disabled(is_read_only)
                                .flex_1()
                                .min_w_0()
                                .h(px(32.))
                                .px(px(8.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(!is_read_only, |d| {
                                    d.cursor_text().hover(move |s| s.bg(hover_bg)).on_click(
                                        move |_, window, cx| {
                                            let _ = weak_edit.update(cx, |v, cx| {
                                                v.begin_inline_edit(&row_for_edit, window, cx);
                                            });
                                        },
                                    )
                                })
                                .child(
                                    Text::body_medium(row.current_value.clone())
                                        .color(if row.is_modified {
                                            ColorRole::OnSurface
                                        } else {
                                            ColorRole::OnSurfaceVariant
                                        })
                                        .truncate_to_container(),
                                )
                                .when(row.placeholder_warning, |d| {
                                    d.child(
                                        symbol_icon(Symbol::WARNING)
                                            .size(px(14.))
                                            .color_override(warn_col),
                                    )
                                })
                                .into_any_element()
                            };

                            div()
                                .id(SharedString::from(format!("loc-row-{ix}")))
                                .relative()
                                .w_full()
                                .h(px(TABLE_ROW_HEIGHT_PX))
                                .px(px(12.))
                                .border_b_1()
                                .border_color(divider_col)
                                .when(row.is_modified, |d| {
                                    d.bg(mod_bg).child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .top(px(6.))
                                            .bottom(px(6.))
                                            .w(px(3.))
                                            .rounded_r_full()
                                            .bg(accent_bar),
                                    )
                                })
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .w(px(210.))
                                        .flex_shrink_0()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(
                                            Text::label_medium(row.key.clone())
                                                .monospace(true)
                                                .color(ColorRole::OnSurface)
                                                .truncate_to_container(),
                                        )
                                        .when(show_file_pill, |col| {
                                            col.child(
                                                Text::label_small(row.target_csv.clone())
                                                    .monospace(true)
                                                    .color(ColorRole::OnSurfaceVariant)
                                                    .truncate_to_container(),
                                            )
                                        }),
                                )
                                .child(
                                    div().flex_1().min_w_0().overflow_hidden().child(
                                        Text::body_small(row.base_value.clone())
                                            .color(ColorRole::OnSurfaceVariant)
                                            .truncate_to_container(),
                                    ),
                                )
                                .child(current_cell)
                                .child(
                                    div()
                                        .w(px(88.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap(px(2.))
                                        .child(Tooltip::plain(
                                            SharedString::from(format!("loc-detail-tip-{ix}")),
                                            IconButton::standard(
                                                SharedString::from(format!("loc-detail-btn-{ix}")),
                                                detail_tip.clone(),
                                                symbol_icon(Symbol::EDIT_NOTE),
                                            )
                                            .size(ControlSize::ExtraSmall)
                                            .on_activate(move |window, cx| {
                                                let row_clone = row_for_detail.clone();
                                                let _ = weak_detail.update(cx, |v, cx| {
                                                    v.open_detail_drawer(row_clone, window, cx);
                                                });
                                            }),
                                            detail_tip.clone(),
                                        ))
                                        .child(Tooltip::plain(
                                            SharedString::from(format!("loc-fav-tip-{ix}")),
                                            IconButton::standard(
                                                SharedString::from(format!("loc-fav-btn-{ix}")),
                                                fav_tip.clone(),
                                                fav_icon,
                                            )
                                            .size(ControlSize::ExtraSmall)
                                            .disabled(is_vanilla)
                                            .on_activate(move |window, cx| {
                                                let _ = weak_fav.update(cx, |v, cx| {
                                                    v.toggle_favorite(
                                                        ix,
                                                        csv_fav.clone(),
                                                        key_fav.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                            fav_tip,
                                        ))
                                        .when(row.is_modified, |actions| {
                                            actions.child(Tooltip::plain(
                                                SharedString::from(format!("loc-rev-tip-{ix}")),
                                                IconButton::standard(
                                                    SharedString::from(format!("loc-rev-btn-{ix}")),
                                                    reset_tip.clone(),
                                                    symbol_icon(Symbol::UNDO),
                                                )
                                                .size(ControlSize::ExtraSmall)
                                                .disabled(is_read_only)
                                                .on_activate(move |window, cx| {
                                                    let _ = weak_rev.update(cx, |v, cx| {
                                                        v.revert_single_entry(
                                                            csv_rev.clone(),
                                                            key_rev.clone(),
                                                            lang_rev.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                                reset_tip.clone(),
                                            ))
                                        }),
                                )
                        })
                        .collect()
                }),
            )
            .size_full()
            .track_scroll(&self.table_scroll);

            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list)
                .child(Scrollbar::vertical(
                    "loc-table-scrollbar",
                    &self.table_scroll,
                ))
                .into_any_element()
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(16.))
            .bg(surface_bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(header_bar)
            .child(body)
    }

    fn render_diff_review(
        &mut self,
        is_read_only: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let diff_query = self.diff_search_input.read(cx).value().to_string();
        if let Some(sess) = self.diff_session.as_mut() {
            sess.ensure_filtered_indices(&diff_query);
        }
        let Some(sess) = self.diff_session.as_ref() else {
            return div().into_any_element();
        };

        let weak = cx.entity().downgrade();
        let pack_name = sess.preview.plan.pack_name.clone();
        let paradigm_label = loc_paradigm_label(sess.preview.plan.paradigm);
        let clean_count = sess.preview.plan.clean_count;
        let conflict_count = sess.preview.plan.conflict_count;
        let added_count = sess.preview.plan.added_count;
        let selected_apply_count = sess.selected_apply_count();
        let applying = sess.applying;
        let active_tab = sess.active_tab;
        let include_added = sess.include_added_keys;
        let all_files_enabled = sess.enabled_files.len() == sess.preview.plan.file_stats.len()
            && !sess.preview.plan.file_stats.is_empty();
        let source_path = sess.preview.source_path.clone();
        let include_unref = sess.preview.include_unreferenced;
        let current_variant_id = sess.preview.selected_variant_id.clone();
        let current_lang_filter = sess.preview.language_filter.clone();

        // Top Diff Review bar
        let weak_back = weak.clone();
        let weak_apply = weak.clone();
        let mut header_left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(
                Button::text(
                    "loc-diff-back",
                    rust_i18n::t!("loc_editor.diff.back_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::ARROW_BACK))
                .disabled(applying)
                .on_activate(move |_, cx| {
                    let _ = weak_back.update(cx, |v, cx| {
                        v.close_diff_session(cx);
                    });
                }),
            )
            .child(
                Text::title_small(pack_name)
                    .color(ColorRole::OnSurface)
                    .truncate_to_container(),
            )
            .child(tonal_pill(
                &paradigm_label,
                ColorRole::SecondaryContainer,
                ColorRole::OnSecondaryContainer,
                true,
                window,
                cx,
            ))
            .child(tonal_pill(
                &rust_i18n::t!("loc_editor.diff.stat_clean", count = clean_count),
                ColorRole::PrimaryContainer,
                ColorRole::OnPrimaryContainer,
                true,
                window,
                cx,
            ));

        if conflict_count > 0 {
            header_left = header_left.child(tonal_pill(
                &rust_i18n::t!("loc_editor.diff.stat_conflict", count = conflict_count),
                ColorRole::ErrorContainer,
                ColorRole::OnErrorContainer,
                true,
                window,
                cx,
            ));
        }
        if added_count > 0 {
            header_left = header_left.child(tonal_pill(
                &rust_i18n::t!("loc_editor.diff.stat_added", count = added_count),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));
        }

        // Optional variant selector (multi-variant Paradigm C packs)
        let mut header_right = div().flex().items_center().gap(px(6.)).flex_shrink_0();

        if sess.preview.variants.len() > 1 {
            let active_v_label = sess
                .preview
                .variants
                .iter()
                .find(|v| v.id == current_variant_id)
                .map(|v| v.label.clone())
                .unwrap_or_else(|| rust_i18n::t!("loc_editor.diff.variant_label").into_owned());
            let v_items: Vec<MenuItem> = sess
                .preview
                .variants
                .iter()
                .map(|v| {
                    let vid = v.id.clone();
                    let sp = source_path.clone();
                    let lf = current_lang_filter.clone();
                    let weak_v = weak.clone();
                    MenuItem::new(
                        SharedString::from(format!("loc-diff-var-{}", v.id)),
                        v.label.clone(),
                    )
                    .on_activate(move |window, cx| {
                        let _ = weak_v.update(cx, |view, cx| {
                            view.reload_diff_preview(
                                sp.clone(),
                                Some(vid.clone()),
                                lf.clone(),
                                include_unref,
                                window,
                                cx,
                            );
                        });
                    })
                })
                .collect();
            let weak_vo = weak.clone();
            header_right = header_right.child(
                Menu::new(
                    "loc-diff-variant-menu",
                    Button::tonal("loc-diff-variant-trigger", active_v_label)
                        .size(ControlSize::Small)
                        .trailing_icon(symbol_icon(Symbol::ARROW_DROP_DOWN)),
                    v_items,
                )
                .anchor(Anchor::TopRight)
                .open(sess.variant_menu_open)
                .on_open_change(move |open, _, cx| {
                    let _ = weak_vo.update(cx, |view, cx| {
                        if let Some(s) = view.diff_session.as_mut() {
                            s.variant_menu_open = open;
                        }
                        cx.notify();
                    });
                }),
            );
        }

        // Language filter dropdown for Diff Review
        if sess.preview.plan.available_languages.len() > 1 {
            let lang_label = current_lang_filter
                .clone()
                .unwrap_or_else(|| rust_i18n::t!("loc_editor.diff.lang_all").into_owned());
            let mut l_items = Vec::new();
            {
                let sp = source_path.clone();
                let vid = current_variant_id.clone();
                let weak_l = weak.clone();
                l_items.push(
                    MenuItem::new(
                        "loc-diff-lang-all",
                        rust_i18n::t!("loc_editor.diff.lang_all").into_owned(),
                    )
                    .on_activate(move |window, cx| {
                        let _ = weak_l.update(cx, |view, cx| {
                            view.reload_diff_preview(
                                sp.clone(),
                                Some(vid.clone()),
                                None,
                                include_unref,
                                window,
                                cx,
                            );
                        });
                    }),
                );
            }
            for lang in &sess.preview.plan.available_languages {
                let sp = source_path.clone();
                let vid = current_variant_id.clone();
                let l_val = lang.clone();
                let weak_l = weak.clone();
                l_items.push(
                    MenuItem::new(
                        SharedString::from(format!("loc-diff-lang-{lang}")),
                        lang.clone(),
                    )
                    .on_activate(move |window, cx| {
                        let _ = weak_l.update(cx, |view, cx| {
                            view.reload_diff_preview(
                                sp.clone(),
                                Some(vid.clone()),
                                Some(l_val.clone()),
                                include_unref,
                                window,
                                cx,
                            );
                        });
                    }),
                );
            }
            let weak_lo = weak.clone();
            header_right = header_right.child(
                Menu::new(
                    "loc-diff-lang-menu",
                    Button::tonal("loc-diff-lang-trigger", lang_label)
                        .size(ControlSize::Small)
                        .trailing_icon(symbol_icon(Symbol::ARROW_DROP_DOWN)),
                    l_items,
                )
                .anchor(Anchor::TopRight)
                .open(sess.lang_menu_open)
                .on_open_change(move |open, _, cx| {
                    let _ = weak_lo.update(cx, |view, cx| {
                        if let Some(s) = view.diff_session.as_mut() {
                            s.lang_menu_open = open;
                        }
                        cx.notify();
                    });
                }),
            );
        }

        header_right = header_right.child(
            Button::filled(
                "loc-diff-apply-btn",
                rust_i18n::t!("loc_editor.diff.apply_btn", count = selected_apply_count)
                    .into_owned(),
            )
            .size(ControlSize::Small)
            .leading_icon(symbol_icon(Symbol::CHECK))
            .disabled(is_read_only || selected_apply_count == 0 || applying)
            .loading(applying)
            .on_activate(move |window, cx| {
                let _ = weak_apply.update(cx, |v, cx| v.apply_diff_session(window, cx));
            }),
        );

        let top_bar = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(header_left)
            .child(header_right);

        // Left affected files sidebar
        let surface_bg = role_color(ColorRole::SurfaceContainerLow, window, cx);
        let weak_all_files = weak.clone();
        let mut files_col = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(10.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(px(4.))
                    .child(
                        Text::label_medium(
                            rust_i18n::t!("loc_editor.diff.files_header").into_owned(),
                        )
                        .color(ColorRole::OnSurfaceVariant),
                    )
                    .child(
                        Checkbox::new(
                            "loc-diff-files-all",
                            rust_i18n::t!("loc_editor.diff.select_all_files").into_owned(),
                            CheckboxState::from(all_files_enabled),
                        )
                        .on_change(move |_, _, cx| {
                            let _ = weak_all_files.update(cx, |v, cx| {
                                if let Some(s) = v.diff_session.as_mut() {
                                    s.toggle_all_files();
                                }
                                cx.notify();
                            });
                        }),
                    ),
            );

        for (fname, stat) in &sess.preview.plan.file_stats {
            let checked = sess.enabled_files.contains(fname);
            let f_toggle = fname.clone();
            let weak_f = weak.clone();
            files_col = files_col.child(
                div()
                    .id(SharedString::from(format!("loc-diff-file-{fname}")))
                    .w_full()
                    .px(px(6.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Checkbox::new(
                                    SharedString::from(format!("loc-diff-file-cb-{fname}")),
                                    fname.clone(),
                                    CheckboxState::from(checked),
                                )
                                .show_label(false)
                                .on_change(move |_, _, cx| {
                                    let _ = weak_f.update(cx, |v, cx| {
                                        if let Some(s) = v.diff_session.as_mut() {
                                            s.toggle_file(&f_toggle);
                                        }
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                Text::label_medium(fname.clone())
                                    .monospace(true)
                                    .color(ColorRole::OnSurface)
                                    .truncate_to_container(),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .flex_shrink_0()
                            .when(stat.conflict_count > 0, |r| {
                                r.child(tonal_pill(
                                    &stat.conflict_count.to_string(),
                                    ColorRole::ErrorContainer,
                                    ColorRole::OnErrorContainer,
                                    true,
                                    window,
                                    cx,
                                ))
                            })
                            .child(tonal_pill(
                                &stat.total_count.to_string(),
                                ColorRole::SurfaceContainerHigh,
                                ColorRole::OnSurfaceVariant,
                                true,
                                window,
                                cx,
                            )),
                    ),
            );
        }

        let files_pane = div()
            .relative()
            .w(px(SIDEBAR_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .rounded(px(16.))
            .bg(surface_bg)
            .overflow_hidden()
            .child(
                div()
                    .id("loc-diff-files-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&sess.files_scroll)
                    .child(files_col),
            )
            .child(Scrollbar::vertical(
                "loc-diff-files-scrollbar",
                &sess.files_scroll,
            ));

        let filtered_len = sess.filtered_indices.len();

        let weak_tc = weak.clone();
        let weak_tn = weak.clone();
        let weak_ta = weak.clone();
        let weak_keep = weak.clone();
        let weak_use = weak.clone();
        let weak_inc = weak.clone();

        let diff_toolbar = div()
            .w_full()
            .px(px(12.))
            .py(px(10.))
            .bg(role_color(ColorRole::SurfaceContainerHigh, window, cx))
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        Chip::filter(
                            "loc-diff-tab-conflicts",
                            rust_i18n::t!("loc_editor.diff.tab_conflicts", count = conflict_count)
                                .into_owned(),
                        )
                        .tonal(true)
                        .selected(active_tab == DiffTab::Conflicts)
                        .on_change(move |_, _, cx| {
                            let _ = weak_tc.update(cx, |v, cx| {
                                if let Some(s) = v.diff_session.as_mut() {
                                    s.active_tab = DiffTab::Conflicts;
                                }
                                cx.notify();
                            });
                        }),
                    )
                    .child(
                        Chip::filter(
                            "loc-diff-tab-clean",
                            rust_i18n::t!("loc_editor.diff.tab_clean", count = clean_count)
                                .into_owned(),
                        )
                        .tonal(true)
                        .selected(active_tab == DiffTab::Clean)
                        .on_change(move |_, _, cx| {
                            let _ = weak_tn.update(cx, |v, cx| {
                                if let Some(s) = v.diff_session.as_mut() {
                                    s.active_tab = DiffTab::Clean;
                                }
                                cx.notify();
                            });
                        }),
                    )
                    .when(added_count > 0, |row| {
                        row.child(
                            Chip::filter(
                                "loc-diff-tab-added",
                                rust_i18n::t!("loc_editor.diff.tab_added", count = added_count)
                                    .into_owned(),
                            )
                            .tonal(true)
                            .selected(active_tab == DiffTab::Added)
                            .on_change(move |_, _, cx| {
                                let _ = weak_ta.update(cx, |v, cx| {
                                    if let Some(s) = v.diff_session.as_mut() {
                                        s.active_tab = DiffTab::Added;
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(
                        active_tab == DiffTab::Conflicts && conflict_count > 0,
                        |r| {
                            r.child(
                                Button::text(
                                    "loc-diff-keep-all",
                                    rust_i18n::t!("loc_editor.diff.conflicts_keep_current")
                                        .into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .on_activate(move |_, cx| {
                                    let _ = weak_keep.update(cx, |v, cx| {
                                        if let Some(s) = v.diff_session.as_mut() {
                                            s.set_all_conflicts(false);
                                        }
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                Button::tonal(
                                    "loc-diff-use-all",
                                    rust_i18n::t!("loc_editor.diff.conflicts_use_incoming")
                                        .into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .on_activate(move |_, cx| {
                                    let _ = weak_use.update(cx, |v, cx| {
                                        if let Some(s) = v.diff_session.as_mut() {
                                            s.set_all_conflicts(true);
                                        }
                                        cx.notify();
                                    });
                                }),
                            )
                        },
                    )
                    .when(active_tab == DiffTab::Added && added_count > 0, |r| {
                        r.child(
                            Checkbox::new(
                                "loc-diff-include-added",
                                rust_i18n::t!("loc_editor.diff.include_added_keys").into_owned(),
                                CheckboxState::from(include_added),
                            )
                            .on_change(move |state, _, cx| {
                                let _ = weak_inc.update(cx, |v, cx| {
                                    if let Some(s) = v.diff_session.as_mut() {
                                        s.set_include_added(state.is_checked());
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                    })
                    .child(div().w(px(190.)).child({
                        let ph = rust_i18n::t!("loc_editor.diff.search_placeholder").into_owned();
                        render_toolbar_search_field(
                            "loc-diff-search",
                            "loc-diff-search-clear",
                            ph.clone(),
                            ph,
                            &self.diff_search_input,
                            32.0,
                            None,
                            window,
                            cx,
                        )
                    })),
            );

        let total_entries = sess.preview.plan.entries.len();
        let diff_scroll = sess.diff_scroll.clone();
        let diff_body: AnyElement = if total_entries == 0 {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    EmptyView::new(
                        "loc-diff-no-changes",
                        rust_i18n::t!("loc_editor.diff.no_changes").into_owned(),
                    )
                    .icon(symbol_icon(Symbol::CHECK_CIRCLE)),
                )
                .into_any_element()
        } else if filtered_len == 0 {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    EmptyView::new(
                        "loc-diff-empty-tab",
                        rust_i18n::t!("loc_editor.diff.empty_tab").into_owned(),
                    )
                    .icon(symbol_icon(Symbol::FILTER_LIST)),
                )
                .into_any_element()
        } else {
            let is_conflict_tab = active_tab == DiffTab::Conflicts;
            let row_h = if is_conflict_tab {
                DIFF_CONFLICT_ROW_HEIGHT_PX
            } else {
                DIFF_SIMPLE_ROW_HEIGHT_PX
            };

            let list = uniform_list(
                "loc-diff-uniform-list",
                filtered_len,
                cx.processor(move |view, range: std::ops::Range<usize>, window, cx| {
                    let Some(sess) = view.diff_session.as_ref() else {
                        return Vec::new();
                    };
                    let primary = role_color(ColorRole::Primary, window, cx);
                    let card_idle = role_color(ColorRole::SurfaceContainerLowest, window, cx);
                    let card_selected =
                        role_color(ColorRole::PrimaryContainer, window, cx).opacity(0.45);
                    let border_idle =
                        role_color(ColorRole::OutlineVariant, window, cx).opacity(0.5);
                    let divider = role_color(ColorRole::OutlineVariant, window, cx).opacity(0.4);
                    let weak_row = cx.entity().downgrade();

                    range
                        .filter_map(|ix| {
                            let &entry_idx = sess.filtered_indices.get(ix)?;
                            let entry = sess.preview.plan.entries.get(entry_idx)?;
                            let use_incoming =
                                sess.selected.get(entry_idx).copied().unwrap_or(false);
                            let w_keep = weak_row.clone();
                            let w_use = weak_row.clone();
                            let w_toggle = weak_row.clone();

                            let row_el = if is_conflict_tab {
                                let cur_src = entry
                                    .current_source_label
                                    .as_deref()
                                    .map(|s| format!(" · {s}"))
                                    .unwrap_or_default();
                                let cur_header = format!(
                                    "{}{}",
                                    rust_i18n::t!("loc_editor.diff.current_label"),
                                    cur_src
                                );
                                let inc_header =
                                    rust_i18n::t!("loc_editor.diff.incoming_label").into_owned();
                                let chosen =
                                    rust_i18n::t!("loc_editor.diff.chosen_badge").into_owned();

                                div()
                                    .id(SharedString::from(format!("loc-diff-conflict-{ix}")))
                                    .w_full()
                                    .h(px(row_h))
                                    .px(px(12.))
                                    .py(px(8.))
                                    .border_b_1()
                                    .border_color(divider)
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.))
                                            .child(
                                                Text::label_medium(entry.key.clone())
                                                    .monospace(true)
                                                    .color(ColorRole::OnSurface)
                                                    .truncate_to_container(),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .flex_shrink_0()
                                                    .child(tonal_pill(
                                                        &entry.target_csv,
                                                        ColorRole::SurfaceContainerHigh,
                                                        ColorRole::OnSurfaceVariant,
                                                        true,
                                                        window,
                                                        cx,
                                                    ))
                                                    .child(tonal_pill(
                                                        &entry.language,
                                                        ColorRole::SecondaryContainer,
                                                        ColorRole::OnSecondaryContainer,
                                                        false,
                                                        window,
                                                        cx,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .flex_1()
                                            .min_h_0()
                                            .flex()
                                            .items_stretch()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "loc-diff-pick-cur-{ix}"
                                                    )))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .px(px(10.))
                                                    .py(px(6.))
                                                    .rounded(px(10.))
                                                    .cursor_pointer()
                                                    .bg(if !use_incoming {
                                                        card_selected
                                                    } else {
                                                        card_idle
                                                    })
                                                    .border_1()
                                                    .border_color(if !use_incoming {
                                                        primary
                                                    } else {
                                                        border_idle
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        let _ = w_keep.update(cx, |v, cx| {
                                                            if let Some(s) = v.diff_session.as_mut()
                                                            {
                                                                s.set_entry_selected(
                                                                    entry_idx, false,
                                                                );
                                                            }
                                                            cx.notify();
                                                        });
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .child(
                                                                Text::label_small(cur_header)
                                                                    .color(
                                                                        ColorRole::OnSurfaceVariant,
                                                                    ),
                                                            )
                                                            .when(!use_incoming, |r| {
                                                                r.child(tonal_pill(
                                                                    &chosen,
                                                                    ColorRole::Primary,
                                                                    ColorRole::OnPrimary,
                                                                    false,
                                                                    window,
                                                                    cx,
                                                                ))
                                                            }),
                                                    )
                                                    .child(
                                                        Text::body_small(
                                                            entry
                                                                .current_value
                                                                .clone()
                                                                .unwrap_or_default(),
                                                        )
                                                        .color(ColorRole::OnSurface)
                                                        .truncate_to_container(),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "loc-diff-pick-inc-{ix}"
                                                    )))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .px(px(10.))
                                                    .py(px(6.))
                                                    .rounded(px(10.))
                                                    .cursor_pointer()
                                                    .bg(if use_incoming {
                                                        card_selected
                                                    } else {
                                                        card_idle
                                                    })
                                                    .border_1()
                                                    .border_color(if use_incoming {
                                                        primary
                                                    } else {
                                                        border_idle
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        let _ = w_use.update(cx, |v, cx| {
                                                            if let Some(s) = v.diff_session.as_mut()
                                                            {
                                                                s.set_entry_selected(
                                                                    entry_idx, true,
                                                                );
                                                            }
                                                            cx.notify();
                                                        });
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .child(
                                                                Text::label_small(inc_header)
                                                                    .color(
                                                                        ColorRole::OnSurfaceVariant,
                                                                    ),
                                                            )
                                                            .when(use_incoming, |r| {
                                                                r.child(tonal_pill(
                                                                    &chosen,
                                                                    ColorRole::Primary,
                                                                    ColorRole::OnPrimary,
                                                                    false,
                                                                    window,
                                                                    cx,
                                                                ))
                                                            }),
                                                    )
                                                    .child(
                                                        Text::body_small(
                                                            entry.incoming_value.clone(),
                                                        )
                                                        .color(ColorRole::OnSurface)
                                                        .truncate_to_container(),
                                                    ),
                                            ),
                                    )
                            } else {
                                let base_display =
                                    entry.base_value.clone().unwrap_or_else(|| "—".to_string());
                                div()
                                    .id(SharedString::from(format!("loc-diff-row-{ix}")))
                                    .w_full()
                                    .h(px(row_h))
                                    .px(px(12.))
                                    .border_b_1()
                                    .border_color(divider)
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(
                                        Checkbox::new(
                                            SharedString::from(format!("loc-diff-cb-{ix}")),
                                            entry.key.clone(),
                                            CheckboxState::from(use_incoming),
                                        )
                                        .show_label(false)
                                        .on_change(
                                            move |state, _, cx| {
                                                let _ = w_toggle.update(cx, |v, cx| {
                                                    if let Some(s) = v.diff_session.as_mut() {
                                                        s.set_entry_selected(
                                                            entry_idx,
                                                            state.is_checked(),
                                                        );
                                                    }
                                                    cx.notify();
                                                });
                                            },
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(
                                                        Text::label_medium(entry.key.clone())
                                                            .monospace(true)
                                                            .color(ColorRole::OnSurface)
                                                            .truncate_to_container(),
                                                    )
                                                    .child(tonal_pill(
                                                        &entry.target_csv,
                                                        ColorRole::SurfaceContainerHigh,
                                                        ColorRole::OnSurfaceVariant,
                                                        true,
                                                        window,
                                                        cx,
                                                    ))
                                                    .child(tonal_pill(
                                                        &entry.language,
                                                        ColorRole::SecondaryContainer,
                                                        ColorRole::OnSecondaryContainer,
                                                        false,
                                                        window,
                                                        cx,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.))
                                                    .min_w_0()
                                                    .child(
                                                        div().flex_1().min_w_0().child(
                                                            Text::body_small(base_display)
                                                                .color(ColorRole::OnSurfaceVariant)
                                                                .truncate_to_container(),
                                                        ),
                                                    )
                                                    .child(
                                                        Text::label_small("→")
                                                            .color(ColorRole::Primary),
                                                    )
                                                    .child(
                                                        div().flex_1().min_w_0().child(
                                                            Text::body_small(
                                                                entry.incoming_value.clone(),
                                                            )
                                                            .color(ColorRole::OnSurface)
                                                            .truncate_to_container(),
                                                        ),
                                                    ),
                                            ),
                                    )
                            };
                            Some(row_el)
                        })
                        .collect()
                }),
            )
            .size_full()
            .track_scroll(&diff_scroll);

            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list)
                .child(Scrollbar::vertical("loc-diff-scrollbar", &diff_scroll))
                .into_any_element()
        };

        let right_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(16.))
            .bg(surface_bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(diff_toolbar)
            .child(diff_body);

        div()
            .id("loc-diff-review-workspace")
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(top_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .gap(px(12.))
                    .child(files_pane)
                    .child(right_pane),
            )
            .into_any_element()
    }

    fn render_detail_sheet(
        &self,
        is_read_only: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        let surface_bg = role_color(ColorRole::SurfaceContainerLow, window, cx);
        let err_bg = role_color(ColorRole::ErrorContainer, window, cx);
        let err_fg = role_color(ColorRole::OnErrorContainer, window, cx);
        let warn_bg = role_color(ColorRole::TertiaryContainer, window, cx);
        let warn_fg = role_color(ColorRole::OnTertiaryContainer, window, cx);

        let body: AnyElement = if let Some(row) = &self.detail_row {
            let base_colors = extract_color_tags(&row.base_value);
            let mut content = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(tonal_pill(
                            &row.target_csv,
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        ))
                        .child(tonal_pill(
                            &row.language,
                            ColorRole::SecondaryContainer,
                            ColorRole::OnSecondaryContainer,
                            false,
                            window,
                            cx,
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            Text::label_small(rust_i18n::t!("loc_editor.col_key").into_owned())
                                .color(ColorRole::OnSurfaceVariant),
                        )
                        .child(
                            div()
                                .w_full()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(10.))
                                .bg(surface_bg)
                                .child(
                                    Text::body_small(row.key.clone())
                                        .monospace(true)
                                        .color(ColorRole::OnSurface),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            Text::label_small(rust_i18n::t!("loc_editor.col_base").into_owned())
                                .color(ColorRole::OnSurfaceVariant),
                        )
                        .child(
                            div()
                                .w_full()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(10.))
                                .bg(surface_bg)
                                .child(
                                    Text::body_small(if row.base_value.is_empty() {
                                        "—".to_string()
                                    } else {
                                        row.base_value.clone()
                                    })
                                    .color(ColorRole::OnSurfaceVariant),
                                ),
                        )
                        .when(!base_colors.is_empty(), |col| {
                            col.child(render_color_swatches_row(
                                "loc-detail-base-color",
                                &base_colors,
                                window,
                                cx,
                            ))
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            Text::label_small(rust_i18n::t!("loc_editor.col_current").into_owned())
                                .color(ColorRole::OnSurfaceVariant),
                        )
                        .child(
                            TextField::outlined(
                                "loc-detail-value-input",
                                rust_i18n::t!("loc_editor.col_current").into_owned(),
                                &self.detail_input,
                            )
                            .show_label(false)
                            .disabled(is_read_only)
                            .when(!self.detail_issues.is_empty(), |tf| tf.error("")),
                        )
                        .when(!self.detail_colors.is_empty(), |col| {
                            col.child(render_color_swatches_row(
                                "loc-detail-edit-color",
                                &self.detail_colors,
                                window,
                                cx,
                            ))
                        }),
                );

            if !self.detail_issues.is_empty() {
                let mut issues_col = div().w_full().flex().flex_col().gap(px(6.)).child(
                    Text::label_small(rust_i18n::t!("loc_editor.validation.title").into_owned())
                        .color(ColorRole::Error),
                );
                for (idx, issue) in self.detail_issues.iter().enumerate() {
                    let is_err = issue.severity == LocValidationSeverity::Error;
                    let (bg, fg, sym) = if is_err {
                        (err_bg, err_fg, Symbol::ERROR)
                    } else {
                        (warn_bg, warn_fg, Symbol::WARNING)
                    };
                    issues_col = issues_col.child(
                        div()
                            .id(SharedString::from(format!("loc-detail-issue-{idx}")))
                            .w_full()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(10.))
                            .bg(bg)
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(symbol_icon(sym).size(px(16.)).color_override(fg))
                            .child(div().flex_1().min_w_0().child(
                                Text::body_small(format_validation_issue(issue)).color_override(fg),
                            )),
                    );
                }
                content = content.child(issues_col);
            }

            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("loc-detail-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.detail_scroll)
                        .child(content),
                )
                .child(Scrollbar::vertical(
                    "loc-detail-scrollbar",
                    &self.detail_scroll,
                ))
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let weak_save = weak.clone();
        let weak_revert = weak.clone();
        let weak_close = weak.clone();
        let weak_closed = weak;
        let is_modified = self.detail_row.as_ref().is_some_and(|r| r.is_modified);
        let revert_target = self
            .detail_row
            .as_ref()
            .map(|r| (r.target_csv.clone(), r.key.clone(), r.language.clone()));

        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(div().flex().items_center().gap(px(6.)).when(
                is_modified && !is_read_only,
                |d| {
                    let target = revert_target.clone();
                    let w_rev = weak_revert.clone();
                    d.child(
                        Button::outlined(
                            "loc-detail-revert-btn",
                            rust_i18n::t!("loc_editor.reset_row_tip").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .leading_icon(symbol_icon(Symbol::UNDO))
                        .on_activate(move |window, cx| {
                            if let Some((csv, key, lang)) = target.clone() {
                                let _ = w_rev.update(cx, |v, cx| {
                                    v.revert_single_entry(csv, key, lang, window, cx);
                                    v.detail_sheet.update(cx, |s, cx| s.close(window, cx));
                                });
                            }
                        }),
                    )
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Button::text(
                            "loc-detail-close-btn",
                            rust_i18n::t!("manage.detail_close").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .on_activate(move |window, cx| {
                            let _ = weak_close.update(cx, |v, cx| {
                                v.detail_sheet.update(cx, |s, cx| s.close(window, cx));
                            });
                        }),
                    )
                    .child(
                        Button::filled(
                            "loc-detail-save-btn",
                            rust_i18n::t!("loc_editor.detail_save_btn").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .disabled(is_read_only)
                        .on_activate(move |window, cx| {
                            let _ = weak_save.update(cx, |v, cx| {
                                v.save_detail_drawer(window, cx);
                            });
                        }),
                    ),
            );

        Sheet::new(
            "loc-detail-edit-sheet",
            &self.detail_sheet,
            rust_i18n::t!("loc_editor.detail_drawer_title").into_owned(),
            body,
        )
        .edge(SheetEdge::End)
        .mode(SheetMode::Modal)
        .placement(SheetPlacement::Docked)
        .extent(px(432.))
        .max_width(px(448.))
        .show_close(true)
        .footer(footer)
        .on_closed(move |_, _, cx| {
            let _ = weak_closed.update(cx, |v, cx| {
                v.detail_row = None;
                v.detail_issues.clear();
                v.detail_colors.clear();
                cx.notify();
            });
        })
    }

    fn render_copy_lang_dialog(
        &self,
        available_langs: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        let selected_style = MenuItemStyle {
            container: Some(ColorRole::SecondaryContainer),
            content: Some(ColorRole::OnSecondaryContainer),
            ..MenuItemStyle::default()
        };

        let from_items: Vec<MenuItem> = available_langs
            .iter()
            .map(|lang| {
                let l = lang.clone();
                let w = weak.clone();
                let is_sel = lang.eq_ignore_ascii_case(&self.copy_from_lang);
                let mut item = MenuItem::new(
                    SharedString::from(format!("loc-copy-from-{lang}")),
                    lang.clone(),
                )
                .on_activate(move |_, cx| {
                    let _ = w.update(cx, |v, cx| {
                        v.copy_from_lang = l.clone();
                        cx.notify();
                    });
                });
                if is_sel {
                    item = item.appearance(selected_style);
                }
                item
            })
            .collect();

        let to_items: Vec<MenuItem> = available_langs
            .iter()
            .map(|lang| {
                let l = lang.clone();
                let w = weak.clone();
                let is_sel = lang.eq_ignore_ascii_case(&self.copy_to_lang);
                let mut item = MenuItem::new(
                    SharedString::from(format!("loc-copy-to-{lang}")),
                    lang.clone(),
                )
                .on_activate(move |_, cx| {
                    let _ = w.update(cx, |v, cx| {
                        v.copy_to_lang = l.clone();
                        cx.notify();
                    });
                });
                if is_sel {
                    item = item.appearance(selected_style);
                }
                item
            })
            .collect();

        let w_from_open = weak.clone();
        let w_to_open = weak.clone();
        let w_only_empty = weak.clone();
        let w_confirm = weak;

        let from_menu = Menu::new(
            "loc-copy-from-menu",
            Button::tonal("loc-copy-from-trigger", self.copy_from_lang.clone())
                .size(ControlSize::Small)
                .trailing_icon(symbol_icon(Symbol::ARROW_DROP_DOWN)),
            from_items,
        )
        .anchor(Anchor::TopLeft)
        .open(self.copy_from_menu_open)
        .on_open_change(move |open, _, cx| {
            let _ = w_from_open.update(cx, |v, cx| {
                v.copy_from_menu_open = open;
                cx.notify();
            });
        });

        let to_menu = Menu::new(
            "loc-copy-to-menu",
            Button::tonal("loc-copy-to-trigger", self.copy_to_lang.clone())
                .size(ControlSize::Small)
                .trailing_icon(symbol_icon(Symbol::ARROW_DROP_DOWN)),
            to_items,
        )
        .anchor(Anchor::TopLeft)
        .open(self.copy_to_menu_open)
        .on_open_change(move |open, _, cx| {
            let _ = w_to_open.update(cx, |v, cx| {
                v.copy_to_menu_open = open;
                cx.notify();
            });
        });

        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(4.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        Text::body_medium(
                            rust_i18n::t!("loc_editor.copy_lang.from_label").into_owned(),
                        )
                        .color(ColorRole::OnSurface),
                    )
                    .child(from_menu),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        Text::body_medium(
                            rust_i18n::t!("loc_editor.copy_lang.to_label").into_owned(),
                        )
                        .color(ColorRole::OnSurface),
                    )
                    .child(to_menu),
            )
            .child(
                Checkbox::new(
                    "loc-copy-only-empty-cb",
                    rust_i18n::t!("loc_editor.copy_lang.only_empty").into_owned(),
                    CheckboxState::from(self.copy_only_empty),
                )
                .on_change(move |state, _, cx| {
                    let _ = w_only_empty.update(cx, |v, cx| {
                        v.copy_only_empty = state.is_checked();
                        cx.notify();
                    });
                }),
            );

        Dialog::new(
            "loc-copy-lang-dialog",
            &self.copy_lang_dialog,
            rust_i18n::t!("loc_editor.copy_lang.title").into_owned(),
        )
        .width(px(420.))
        .icon(symbol_icon(Symbol::CONTENT_COPY).size(px(24.)))
        .body(body)
        .confirm(
            rust_i18n::t!("loc_editor.copy_lang.confirm").into_owned(),
            move |window, cx| {
                w_confirm
                    .update(cx, |v, cx| v.confirm_copy_language_column(window, cx))
                    .unwrap_or(true)
            },
        )
    }
}

impl Render for LocalizationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.inline_focus_pending {
            self.inline_focus_pending = false;
            self.inline_input
                .update(cx, |input, cx| input.focus(window, cx));
        }

        let (snap, is_read_only, is_vanilla, has_game_dir) = {
            let s = self.store.read(cx);
            let m = s.manage_snapshot().clone();
            let vanilla = s.manage_playset_id().is_none();
            let ro = vanilla || s.is_manage_playset_locked();
            let has_game = m.overview.game_dir.is_some();
            (m, ro, vanilla, has_game)
        };

        // Import Diff Review mode takes precedence when active; aligned to Manage's 1120px container.
        if self.diff_session.is_some() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .max_w(px(1120.))
                        .mx_auto()
                        .px(px(28.))
                        .pt(px(14.))
                        .pb(px(20.))
                        .flex()
                        .flex_col()
                        .child(self.render_diff_review(is_read_only, window, cx)),
                )
                .into_any_element();
        }

        let loc = &snap.localization;

        // Auto-collapse left file sidebar on narrow windows (< 960px) unless user explicitly toggled it.
        if !self.sidebar_user_toggled {
            let viewport_w: f32 = window.viewport_size().width.into();
            self.sidebar_open = viewport_w >= AUTO_COLLAPSE_VIEWPORT_PX;
        }

        let weak = cx.entity().downgrade();
        let on_files = Rc::clone(&self.callbacks.on_import_files);
        let modified_count = loc.modified_entry_count;

        let main_content: AnyElement = if !has_game_dir {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w(px(1120.))
                .mx_auto()
                .px(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    EmptyView::new(
                        "loc-empty-no-game",
                        rust_i18n::t!("loc_editor.empty_no_game_dir").into_owned(),
                    )
                    .icon(symbol_icon(Symbol::TRANSLATE)),
                )
                .into_any_element()
        } else if !loc.has_lang_dir || (loc.csv_files.is_empty() && modified_count == 0) {
            let weak_enable = weak.clone();
            let weak_refresh = weak.clone();
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w(px(1120.))
                .mx_auto()
                .px(px(28.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .child(
                    EmptyView::new(
                        "loc-empty-no-lang",
                        rust_i18n::t!("loc_editor.empty_no_lang").into_owned(),
                    )
                    .icon(symbol_icon(Symbol::TRANSLATE)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            Button::filled(
                                "loc-enable-testloc-btn",
                                rust_i18n::t!("loc_editor.enable_test_loc_btn").into_owned(),
                            )
                            .size(ControlSize::Small)
                            .leading_icon(symbol_icon(Symbol::BUILD))
                            .disabled(snap.overview.game_running)
                            .on_activate(move |window, cx| {
                                let _ = weak_enable.update(cx, |v, cx| {
                                    v.run_enable_test_localization(window, cx);
                                });
                            }),
                        )
                        .child(
                            Button::tonal(
                                "loc-refresh-lang-btn",
                                rust_i18n::t!("loc_editor.refresh_lang_btn").into_owned(),
                            )
                            .size(ControlSize::Small)
                            .leading_icon(symbol_icon(Symbol::REFRESH))
                            .on_activate(move |window, cx| {
                                let _ = weak_refresh.update(cx, |v, cx| {
                                    v.run_refresh_lang(window, cx);
                                });
                            }),
                        )
                        .child(
                            Button::outlined(
                                "loc-empty-import-btn",
                                rust_i18n::t!("manage.import_action").into_owned(),
                            )
                            .size(ControlSize::Small)
                            .leading_icon(symbol_icon(Symbol::UPLOAD))
                            .on_activate(move |window, cx| on_files(window, cx)),
                        ),
                )
                .into_any_element()
        } else {
            self.ensure_query_cache(window, cx);
            let favorite_count = loc.favorite_entry_count;
            let toolbar = self.render_toolbar(
                is_read_only,
                &loc.languages,
                &loc.sources,
                modified_count,
                window,
                cx,
            );
            let sidebar = self.sidebar_open.then(|| {
                self.render_sidebar(&loc.csv_files, modified_count, favorite_count, window, cx)
            });
            let table_pane = self.render_table_pane(is_read_only, is_vanilla, window, cx);

            div()
                .id("loc-csv-workspace")
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w(px(1120.))
                .mx_auto()
                .px(px(28.))
                .pt(px(14.))
                .pb(px(20.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .when(loc.base_stale, |col| {
                    let weak_refresh = weak.clone();
                    col.child(
                        Banner::new(
                            "loc-base-stale-banner",
                            rust_i18n::t!("loc_editor.base_stale_banner").into_owned(),
                        )
                        .tone(SemanticTone::Warning)
                        .icon(symbol_icon(Symbol::HISTORY))
                        .action(
                            rust_i18n::t!("loc_editor.refresh_lang_btn").into_owned(),
                            move |window, cx| {
                                let _ = weak_refresh.update(cx, |v, cx| {
                                    v.run_refresh_lang(window, cx);
                                });
                            },
                        ),
                    )
                })
                .child(toolbar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .gap(px(12.))
                        .children(sidebar)
                        .child(table_pane),
                )
                .into_any_element()
        };

        // Global Reset All confirmation dialog
        let weak_confirm_reset = weak.clone();
        let reset_dialog = Dialog::new(
            "loc-reset-all-dialog",
            &self.reset_all_dialog,
            rust_i18n::t!("loc_editor.reset_all_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::RESTART_ALT).size(px(24.)))
        .description(
            rust_i18n::t!("loc_editor.reset_all_desc", count = modified_count).into_owned(),
        )
        .confirm_tone(SemanticTone::Danger)
        .on_confirm(
            rust_i18n::t!("loc_editor.reset_all_confirm").into_owned(),
            move |window, cx| {
                let _ = weak_confirm_reset.update(cx, |v, cx| {
                    v.confirm_reset_all(window, cx);
                });
            },
        );

        let detail_sheet = self.render_detail_sheet(is_read_only, window, cx);
        let copy_lang_dialog = self.render_copy_lang_dialog(&loc.languages, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(main_content)
            .child(reset_dialog)
            .child(copy_lang_dialog)
            .child(detail_sheet)
            .into_any_element()
    }
}

fn format_validation_issue(issue: &LocValidationIssue) -> String {
    match &issue.kind {
        LocValidationKind::UnclosedColorTag { tag } => {
            rust_i18n::t!("loc_editor.validation.unclosed_color", tag = tag).into_owned()
        }
        LocValidationKind::StrayClosingColorTag => {
            rust_i18n::t!("loc_editor.validation.stray_closing_color").into_owned()
        }
        LocValidationKind::InvalidColorFormat { raw } => {
            rust_i18n::t!("loc_editor.validation.invalid_color", raw = raw).into_owned()
        }
        LocValidationKind::MissingPlaceholder {
            token,
            expected,
            actual,
        } => rust_i18n::t!(
            "loc_editor.validation.missing_placeholder",
            token = token,
            expected = expected,
            actual = actual
        )
        .into_owned(),
        LocValidationKind::ExtraPlaceholder {
            token,
            expected,
            actual,
        } => rust_i18n::t!(
            "loc_editor.validation.extra_placeholder",
            token = token,
            expected = expected,
            actual = actual
        )
        .into_owned(),
    }
}

fn parse_loc_hex_color(raw: &str) -> Option<Hsla> {
    let hex = raw.strip_prefix('#')?;
    let argb = match hex.len() {
        3 => {
            let r = u32::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u32::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u32::from_str_radix(&hex[2..3], 16).ok()? * 17;
            0xFF00_0000 | (r << 16) | (g << 8) | b
        }
        6 => {
            let rgb = u32::from_str_radix(hex, 16).ok()?;
            0xFF00_0000 | rgb
        }
        8 => u32::from_str_radix(hex, 16).ok()?,
        _ => return None,
    };
    Some(argb_hsla(argb))
}

fn render_color_swatches_row(
    id_prefix: &'static str,
    colors: &[String],
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let pill_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);
    let border_col = role_color(ColorRole::OutlineVariant, window, cx);

    let mut row = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
    for (idx, raw) in colors.iter().enumerate() {
        let swatch = if let Some(hsla) = parse_loc_hex_color(raw) {
            div()
                .size(px(12.))
                .rounded_full()
                .bg(hsla)
                .border_1()
                .border_color(border_col)
                .flex_shrink_0()
                .into_any_element()
        } else {
            symbol_icon(Symbol::PALETTE)
                .size(px(12.))
                .into_any_element()
        };
        row = row.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .px(px(8.))
                .py(px(3.))
                .rounded_full()
                .bg(pill_bg)
                .flex()
                .items_center()
                .gap(px(5.))
                .child(swatch)
                .child(
                    Text::label_small(raw.clone())
                        .monospace(true)
                        .color(ColorRole::OnSurface),
                ),
        );
    }
    row
}
