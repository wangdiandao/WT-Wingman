//! Docked Material 3 Sight Detail `SideSheet` (`SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Docked`) scoped to [`crate::features::manage::ManageView`].
//!
//! Features:
//! - Shared prev/next navigation, favorite star, and inline enable toggle
//! - Top connected segmented switcher (`Preview` / `Sight`) switching cleanly between the uniform
//!   `4:5` (`384×480px`) Cover Image (`render_preview_pane`) and the live GPU vector Reticle
//!   Preview (`render_sight_canvas` with full-window Reticle Lightbox and always-visible
//!   multi-`.blk` switcher across `Loading`, `Ready`, and `Error` states)
//! - Unified search-dropdown + bounded clickable capsule target selector for both structured
//!   `UserSights/<target>/` packs and bare `.blk` sights
//! - Custom tags & optional source URL metadata

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, rgba,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ControlSize, DialogCloseReason, DialogState, Scrollbar, SemanticTone, Sheet,
    SheetEdge, SheetMode, SheetPlacement, Switch, Text, TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    AppSnapshot, ModKind, SightConflict, SightDetails, SightGeometry, SightParamPatch, SightRecord,
    SightScope,
};
use wingman_editor::{
    CodeEditor, EditorLanguage, EditorState, create_editor_state, editor_is_dirty,
};

use crate::components::detail_meta::{
    DetailMetaCallbacks, DetailMetaState, localized_sight_canvas_labels,
    render_compact_mode_switcher, render_detail_footer, render_detail_header_bar,
    render_detail_preview_pane, render_detail_tags_and_source,
};
use crate::components::sight_canvas::{
    SIGHT_CANVAS_HEIGHT_PX, SightCanvasContent, SightCanvasProps, SightCanvasState,
    SightCanvasStateChangeFn, render_sight_canvas,
};
use crate::components::{
    DETAIL_RENAME_ROW_HEIGHT_PX, TOOLBAR_CONTROL_HEIGHT_PX, render_toolbar_search_field, tonal_pill,
};
use crate::icons::symbol_icon;
use crate::store::{
    AppCore, StoreResult, format_bytes, localized_vehicle_name, lock_and_run_for_manage,
};
use crate::theme::role_color;

/// Maximum dropdown search suggestions rendered simultaneously below the search input.
const MAX_DROPDOWN_RESULTS: usize = 12;
/// Maximum applied target capsules rendered before collapsing behind a `+N more` expand button.
const MAX_COLLAPSED_APPLIED_TARGETS: usize = 24;

/// Active preview tab inside the Sight Detail `SideSheet` (`Preview` / `Sight`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SightPreviewMode {
    /// Uniform `4:5` (`384×480px`) cover image preview (or compact `40px` add-cover strip).
    Preview,
    /// Native GPUI Canvas reticle preview (`260px` optics frame + multi-`.blk` switcher + Lightbox).
    Reticle,
}

/// Curated tactical RGBA color presets for lossless `crosshairColor` / `crosshairLightColor`
/// quick patching (Black, Crisp White, Tactical Green, Illuminated Red, Warm Amber, Optics Cyan).
const SIGHT_COLOR_PRESETS: [[u8; 4]; 6] = [
    [0, 0, 0, 255],
    [240, 244, 248, 255],
    [40, 220, 110, 255],
    [255, 64, 48, 255],
    [255, 184, 32, 255],
    [56, 212, 248, 255],
];

/// Editable draft of lossless common War Thunder sight `.blk` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SightParamDraft {
    /// `fontSizeMult:r=...`
    pub font_size_mult: f32,
    /// `lineSizeMult:r=...`
    pub line_size_mult: f32,
    /// `crosshairColor:c=r, g, b, a`
    pub crosshair_color: [u8; 4],
    /// `crosshairLightColor:c=r, g, b, a`
    pub crosshair_light_color: [u8; 4],
    /// `drawCentralLineVert:b=yes/no`
    pub draw_central_line_vert: bool,
    /// `drawCentralLineHorz:b=yes/no`
    pub draw_central_line_horz: bool,
    /// `drawSightMask:b=yes/no`
    pub draw_sight_mask: bool,
}

impl Default for SightParamDraft {
    fn default() -> Self {
        Self {
            font_size_mult: 1.0,
            line_size_mult: 1.0,
            crosshair_color: [0, 0, 0, 255],
            crosshair_light_color: [255, 64, 48, 255],
            draw_central_line_vert: true,
            draw_central_line_horz: true,
            draw_sight_mask: false,
        }
    }
}

impl SightParamDraft {
    /// Initializes a draft from parsed [`SightGeometry`].
    #[must_use]
    pub fn from_geometry(geom: &SightGeometry) -> Self {
        let crosshair_color = geom
            .crosshair_color
            .map(|c| [c.r, c.g, c.b, c.a])
            .unwrap_or([0, 0, 0, 255]);
        let crosshair_light_color = geom
            .crosshair_light_color
            .map(|c| [c.r, c.g, c.b, c.a])
            .unwrap_or([255, 64, 48, 255]);
        Self {
            font_size_mult: geom.font_size_mult.clamp(0.3, 3.0),
            line_size_mult: geom.line_size_mult.clamp(0.3, 4.0),
            crosshair_color,
            crosshair_light_color,
            draw_central_line_vert: geom.draw_central_line_vert,
            draw_central_line_horz: geom.draw_central_line_horz,
            draw_sight_mask: geom.draw_sight_mask,
        }
    }

    /// Builds a [`SightParamPatch`] containing all common sight parameters in this draft.
    #[must_use]
    pub fn to_patch(&self) -> SightParamPatch {
        SightParamPatch {
            font_size_mult: Some((self.font_size_mult * 10.0).round() / 10.0),
            line_size_mult: Some((self.line_size_mult * 10.0).round() / 10.0),
            crosshair_color: Some(self.crosshair_color),
            crosshair_light_color: Some(self.crosshair_light_color),
            draw_central_line_vert: Some(self.draw_central_line_vert),
            draw_central_line_horz: Some(self.draw_central_line_horz),
            draw_sight_mask: Some(self.draw_sight_mask),
        }
    }
}

/// Active Sight Detail inspection/edit session owned locally by `ManageView`.
#[derive(Debug, Clone)]
pub struct SightDetailSession {
    /// Library ID of the inspected sight.
    pub sight_id: String,
    /// Display name of the inspected sight.
    pub display_name: String,
    /// Current on-disk byte size of the managed sight directory.
    pub byte_size: u64,
    /// Available `.blk` relative paths inside the managed sight for multi-`.blk` reticle preview.
    pub blk_files: Vec<String>,
    /// Active top segmented preview tab (`Preview` when a cover exists, `Reticle` otherwise).
    pub preview_mode: SightPreviewMode,
    /// Interactive optics state (day/night backdrop, illumination, selected `.blk` index).
    pub canvas_state: SightCanvasState,
    /// Lazily loaded [`SightGeometry`] for the currently selected `.blk` file.
    pub geometry: Option<SightGeometry>,
    /// `true` while [`SightGeometry`] is being parsed on a background thread.
    pub geometry_loading: bool,
    /// `true` only after an uncached parse exceeds the `180ms` debounce threshold, suppressing
    /// `"Loading..."` flicker on normal ~2–10ms local `.blk` parses.
    pub show_loading_indicator: bool,
    /// Optional concise parse error message when the selected `.blk` cannot be rendered.
    pub geometry_error: Option<SharedString>,
    /// Authoritative on-disk layout, supported target directories, and `matchExpClass` state.
    pub details: SightDetails,
    /// Currently applied target IDs:
    /// - For structured packs: `None` means all supported subdirectories in `details.target_dirs`
    ///   are applied; `Some(list)` means only those subdirectories are applied.
    /// - For bare `.blk` sights: always `Some(list)` (e.g. `["all_tanks"]`, `["us_m4a3_75"]`, or `[]`).
    pub applied_targets: Option<Vec<String>>,
    /// `true` when the user expanded an applied-target list longer than `24` vehicles.
    pub show_all_applied_targets: bool,
    /// `true` while a display-name rename is running in the background.
    pub renaming: bool,
    /// `true` while a target update, `matchExpClass` patch, or common param patch is running.
    pub saving: bool,
    /// `true` when the collapsible lossless sight parameters section is expanded.
    pub params_expanded: bool,
    /// Current editable draft of common sight parameters for the active `.blk`.
    pub param_draft: Option<SightParamDraft>,
    /// `true` when the embedded `.blk` code editor card is open.
    pub blk_editor_open: bool,
    /// `true` while reading `.blk` text from disk for the embedded editor.
    pub blk_editor_loading: bool,
    /// `true` while saving `.blk` text to disk from the embedded editor.
    pub blk_editor_saving: bool,
    /// Optional inline validation or I/O error from `.blk` read/save.
    pub blk_editor_error: Option<SharedString>,
    /// Relative `.blk` path currently open in the embedded editor.
    pub blk_editor_rel: Option<String>,
    /// Original `.blk` text loaded into the embedded editor (for dirty detection).
    pub blk_editor_original: String,
}

impl SightDetailSession {
    /// Builds an immediate optimistic session directly from an in-memory [`SightRecord`] so the
    /// `SideSheet` opens instantaneously on click with zero synchronous disk I/O.
    pub fn from_record_optimistic(record: &SightRecord) -> Self {
        let target_dirs = if record.has_usersights_structure {
            let mut dirs = BTreeSet::new();
            for blk in &record.blk_files {
                if let Some((first, _)) = blk.split_once('/')
                    && !first.is_empty()
                {
                    dirs.insert(first.to_owned());
                }
            }
            dirs.into_iter().collect()
        } else {
            match &record.scope {
                SightScope::AllTanks => vec!["all_tanks".to_owned()],
                SightScope::Vehicles(vs) => vs.clone(),
            }
        };
        let details = SightDetails {
            has_subdir_layout: record.has_usersights_structure,
            target_dirs,
            blk_files: record.blk_files.clone(),
            missing_match_exp_class_count: 0,
        };
        Self::from_record(record, details)
    }

    /// Builds a detail session from a [`SightRecord`] and its inspected [`SightDetails`].
    pub fn from_record(record: &SightRecord, details: SightDetails) -> Self {
        let applied_targets = if details.has_subdir_layout {
            record.selected_targets.clone()
        } else {
            let list = match &record.scope {
                SightScope::AllTanks => vec!["all_tanks".to_owned()],
                SightScope::Vehicles(vs) => vs.clone(),
            };
            Some(list)
        };

        let blk_files = if !details.blk_files.is_empty() {
            details.blk_files.clone()
        } else {
            record.blk_files.clone()
        };

        let preview_mode = if record.preview_image.is_some() {
            SightPreviewMode::Preview
        } else {
            SightPreviewMode::Reticle
        };

        Self {
            sight_id: record.id.clone(),
            display_name: record.display_name.clone(),
            byte_size: record.byte_size,
            blk_files,
            preview_mode,
            canvas_state: SightCanvasState::default(),
            geometry: None,
            geometry_loading: true,
            show_loading_indicator: false,
            geometry_error: None,
            details,
            applied_targets,
            show_all_applied_targets: false,
            renaming: false,
            saving: false,
            params_expanded: false,
            param_draft: None,
            blk_editor_open: false,
            blk_editor_loading: false,
            blk_editor_saving: false,
            blk_editor_error: None,
            blk_editor_rel: None,
            blk_editor_original: String::new(),
        }
    }

    /// Returns the currently selected `.blk` relative path, if any.
    #[must_use]
    pub fn active_blk_rel(&self) -> Option<&str> {
        if self.blk_files.is_empty() {
            return None;
        }
        let idx = self
            .canvas_state
            .selected_blk_idx
            .min(self.blk_files.len() - 1);
        self.blk_files.get(idx).map(String::as_str)
    }

    /// Resets `param_draft` from the currently loaded [`SightGeometry`], if available.
    pub fn sync_param_draft_from_geometry(&mut self) {
        self.param_draft = self.geometry.as_ref().map(SightParamDraft::from_geometry);
    }

    /// Returns the active [`SightParamDraft`], falling back to the loaded geometry or defaults.
    #[must_use]
    pub fn effective_param_draft(&self) -> SightParamDraft {
        self.param_draft
            .or_else(|| self.geometry.as_ref().map(SightParamDraft::from_geometry))
            .unwrap_or_default()
    }

    /// Updates this session in place once async `inspect_sight` completes.
    pub fn apply_inspected_details(&mut self, details: SightDetails) {
        if !details.blk_files.is_empty() {
            self.blk_files = details.blk_files.clone();
            if self.canvas_state.selected_blk_idx >= self.blk_files.len() {
                self.canvas_state.selected_blk_idx = 0;
            }
        }
        self.details = details;
    }

    /// Returns the active [`SightCanvasContent`] for both the docked canvas and Reticle Lightbox.
    ///
    /// Keeps previously rendered [`SightGeometry`] visible during `.blk` switches
    /// (stale-while-revalidate) and suppresses the loading indicator during the first `180ms`
    /// (`SightCanvasContent::Pending`) so fast parses never flash `"Loading..."`.
    pub fn canvas_content(&self) -> SightCanvasContent<'_> {
        if let Some(geom) = self.geometry.as_ref() {
            SightCanvasContent::Ready(geom)
        } else if self.geometry_loading {
            if self.show_loading_indicator {
                SightCanvasContent::Loading
            } else {
                SightCanvasContent::Pending
            }
        } else {
            SightCanvasContent::Error(self.geometry_error.clone().unwrap_or_else(|| {
                rust_i18n::t!("detail_ux.sight_canvas_empty")
                    .into_owned()
                    .into()
            }))
        }
    }

    /// Returns whether `"all_tanks"` is currently applied on a bare `.blk` sight.
    pub fn bare_has_all_tanks(&self) -> bool {
        !self.details.has_subdir_layout
            && self
                .applied_targets
                .as_ref()
                .is_some_and(|list| list.iter().any(|t| t.eq_ignore_ascii_case("all_tanks")))
    }
}

/// Action callback taking no payload.
pub type DetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback taking a target ID string (vehicle ID or `"all_tanks"`).
pub type DetailTargetFn = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback invoked when the detail sheet closes.
pub type DetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callback invoked when switching the Sight Detail preview tab (`Preview` / `Sight`).
pub type SightPreviewModeFn = Rc<dyn Fn(SightPreviewMode, &mut Window, &mut App)>;
/// Callback invoked when the user adjusts a lossless sight parameter in the draft panel.
pub type SightParamDraftFn = Rc<dyn Fn(SightParamDraft, &mut Window, &mut App)>;
/// Callback invoked to apply a lossless [`SightParamPatch`] to `(blk_rel, patch)`.
pub type SightPatchParamsFn = Rc<dyn Fn(String, SightParamPatch, &mut Window, &mut App)>;
/// Callback invoked to save edited `.blk` text `(blk_rel, content)`.
pub type SightBlkSaveFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;

/// Optional extended data and callbacks for [`render_sight_detail_sheet_ext`], keeping
/// [`render_sight_detail_sheet`] and [`SightDetailCallbacks`] backwards-compatible.
#[derive(Clone, Default)]
pub struct SightDetailExtensions<'a> {
    /// Active playset sight conflicts from `SightsSlice::sight_conflicts`.
    pub sight_conflicts: &'a [SightConflict],
    /// Embedded `wingman_editor::CodeEditor` state for `.blk` editing when open.
    pub blk_editor_state: Option<&'a Entity<EditorState>>,
    /// Toggles the collapsible common sight parameters section.
    pub on_toggle_params_expanded: Option<DetailActionFn>,
    /// Updates the local [`SightParamDraft`] as controls are edited.
    pub on_update_param_draft: Option<SightParamDraftFn>,
    /// Persists a [`SightParamPatch`] via `WingmanCore::patch_sight_params` and refreshes canvas.
    pub on_apply_sight_params: Option<SightPatchParamsFn>,
    /// Opens the embedded `.blk` editor for the active `blk_rel` (`read_mod_blk_text`).
    pub on_open_blk_editor: Option<DetailTargetFn>,
    /// Saves the embedded `.blk` editor buffer (`save_mod_blk_text`) and refreshes `SightCanvas`.
    pub on_save_blk_editor: Option<SightBlkSaveFn>,
    /// Closes the embedded `.blk` editor card.
    pub on_close_blk_editor: Option<DetailActionFn>,
}

/// Creates a configured [`EditorState`] (`EditorLanguage::Blk`) for editing a sight `.blk` file.
pub fn create_sight_blk_editor_state(
    content: impl Into<String>,
    readonly: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    create_editor_state(EditorLanguage::Blk, content, readonly, window, cx)
}

/// Runs [`wingman_core::WingmanCore::patch_sight_params`] on a background thread and returns
/// refreshed active + manage snapshots for `AppStore::apply_snapshots`.
pub fn patch_sight_params_on_core(
    core: &Arc<Mutex<AppCore>>,
    manage_playset_id: Option<String>,
    sight_id: &str,
    blk_rel: &str,
    patch: &SightParamPatch,
) -> (StoreResult<()>, AppSnapshot, AppSnapshot) {
    lock_and_run_for_manage(core, manage_playset_id, |c| {
        c.patch_sight_params(sight_id, blk_rel, patch)
            .map_err(Box::new)
    })
}

/// Reads decoded `.blk` text for a managed sight via [`wingman_core::WingmanCore::read_mod_blk_text`].
pub fn read_sight_blk_text_on_core(
    core: &Arc<Mutex<AppCore>>,
    sight_id: &str,
    blk_rel: &str,
) -> StoreResult<String> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard
        .read_mod_blk_text(ModKind::Sight, sight_id, blk_rel)
        .map_err(Box::new)
}

/// Validates and saves `.blk` text for a managed sight via
/// [`wingman_core::WingmanCore::save_mod_blk_text`], returning refreshed active + manage snapshots.
pub fn save_sight_blk_text_on_core(
    core: &Arc<Mutex<AppCore>>,
    manage_playset_id: Option<String>,
    sight_id: &str,
    blk_rel: &str,
    content: &str,
) -> (StoreResult<()>, AppSnapshot, AppSnapshot) {
    lock_and_run_for_manage(core, manage_playset_id, |c| {
        c.save_mod_blk_text(ModKind::Sight, sight_id, blk_rel, content)
            .map_err(Box::new)
    })
}

/// Callbacks wired from `ManageView` into the Sight Detail `SideSheet`.
#[derive(Clone)]
pub struct SightDetailCallbacks {
    /// Shared metadata, navigation, cover preview, tags, and source URL callbacks.
    pub meta: DetailMetaCallbacks,
    /// Switches between the `Preview` cover tab and the `Sight` reticle canvas tab.
    pub on_preview_mode_change: SightPreviewModeFn,
    /// Updates day/night backdrop, illumination, or selected `.blk` index in `SightCanvasState`.
    pub on_canvas_state_change: SightCanvasStateChangeFn,
    /// Opens the full-window Reticle Lightbox for the currently loaded reticle preview.
    pub on_open_reticle_lightbox: DetailActionFn,
    /// Toggles expanding/collapsing applied target capsules when more than 24 targets exist.
    pub on_toggle_show_all_targets: DetailActionFn,
    /// Commits the edited display name for the sight.
    pub on_rename: DetailActionFn,
    /// Immediately applies a supported target selected from the search dropdown.
    pub on_add_target: DetailTargetFn,
    /// Immediately un-applies a target when its capsule is clicked.
    pub on_remove_target: DetailTargetFn,
    /// Clears "all supported targets" on a structured pack so the user can choose specific vehicles.
    pub on_clear_all_targets: DetailActionFn,
    /// Restores "all supported targets" on a structured pack.
    pub on_apply_all_targets: DetailActionFn,
    /// Immediately patches missing `matchExpClass` entries on disk for a bare `.blk` sight.
    pub on_patch_match_now: DetailActionFn,
    /// Reveals the sight's managed library folder in the OS file explorer.
    pub on_reveal: DetailActionFn,
    /// Closes the detail sheet explicitly.
    pub on_close: DetailActionFn,
    /// Invoked after the sheet finishes closing by any reason.
    pub on_closed: DetailClosedFn,
}

/// Renders the docked Sight Detail `SideSheet`.
#[allow(clippy::too_many_arguments)]
pub fn render_sight_detail_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&SightDetailSession>,
    meta: Option<&DetailMetaState>,
    vehicle_names: &BTreeMap<String, String>,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    search_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SightDetailCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    render_sight_detail_sheet_ext(
        sheet_state,
        session,
        meta,
        vehicle_names,
        is_locked,
        rename_input,
        search_input,
        tag_input,
        url_input,
        scroll,
        callbacks,
        SightDetailExtensions::default(),
        window,
        cx,
    )
}

/// Renders the docked Sight Detail `SideSheet` with extended conflict warnings, lossless common
/// parameter patching, and embedded `.blk` code editing.
#[allow(clippy::too_many_arguments)]
pub fn render_sight_detail_sheet_ext(
    sheet_state: &Entity<DialogState>,
    session: Option<&SightDetailSession>,
    meta: Option<&DetailMetaState>,
    vehicle_names: &BTreeMap<String, String>,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    search_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SightDetailCallbacks,
    ext: SightDetailExtensions<'_>,
    window: &Window,
    cx: &App,
) -> Sheet {
    let body = if let (Some(sess), Some(meta_state)) = (session, meta) {
        render_body(
            sess,
            meta_state,
            vehicle_names,
            is_locked,
            rename_input,
            search_input,
            tag_input,
            url_input,
            scroll,
            &callbacks,
            &ext,
            window,
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };

    let saving = session.is_some_and(|s| s.saving || s.renaming || s.blk_editor_saving)
        || meta.is_some_and(|m| m.preview_busy || m.meta_busy);
    let on_reveal = Rc::clone(&callbacks.on_reveal);
    let on_open_url = Rc::clone(&callbacks.meta.on_open_url);
    let on_close = Rc::clone(&callbacks.on_close);
    let on_closed = Rc::clone(&callbacks.on_closed);

    let footer = render_detail_footer(
        "sight-detail",
        meta.and_then(|m| m.source_url.as_deref()),
        saving,
        on_reveal,
        on_open_url,
        on_close,
    );

    Sheet::new(
        "wingman-sight-detail-sheet",
        sheet_state,
        rust_i18n::t!("manage.sight_detail.title").into_owned(),
        body,
    )
    .edge(SheetEdge::End)
    .mode(SheetMode::Modal)
    .placement(SheetPlacement::Docked)
    .extent(px(432.))
    .max_width(px(448.))
    .show_close(true)
    .footer(footer)
    .on_closed(move |reason, window, cx| on_closed(reason, window, cx))
}

#[allow(clippy::too_many_arguments)]
fn render_body(
    sess: &SightDetailSession,
    meta: &DetailMetaState,
    vehicle_names: &BTreeMap<String, String>,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    search_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &SightDetailCallbacks,
    ext: &SightDetailExtensions<'_>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let draft_name = rename_input.read(cx).value().trim().to_owned();
    let can_rename = !is_locked
        && !sess.renaming
        && !sess.saving
        && !draft_name.is_empty()
        && draft_name != sess.display_name;
    let on_rename = Rc::clone(&callbacks.on_rename);

    let on_select_preview = Rc::clone(&callbacks.on_preview_mode_change);
    let on_select_reticle = Rc::clone(&callbacks.on_preview_mode_change);
    let preview_switcher = render_compact_mode_switcher(
        "sight-detail-preview-mode",
        "sight-detail-preview-tab-preview",
        rust_i18n::t!("detail_ux.sight_tab_preview").into_owned(),
        "sight-detail-preview-tab-reticle",
        rust_i18n::t!("detail_ux.sight_tab_reticle").into_owned(),
        sess.preview_mode == SightPreviewMode::Reticle,
        Rc::new(move |window, cx| on_select_preview(SightPreviewMode::Preview, window, cx)),
        Rc::new(move |window, cx| on_select_reticle(SightPreviewMode::Reticle, window, cx)),
        window,
        cx,
    );

    let active_preview_el = match sess.preview_mode {
        SightPreviewMode::Preview => render_detail_preview_pane(
            "sight-detail-preview",
            meta,
            false,
            &callbacks.meta,
            window,
            cx,
        ),
        SightPreviewMode::Reticle => {
            let mut canvas_props = SightCanvasProps::with_content(
                "sight-detail-canvas",
                sess.canvas_content(),
                sess.canvas_state,
                &sess.blk_files,
            );
            canvas_props.height_px = SIGHT_CANVAS_HEIGHT_PX;
            canvas_props.labels = localized_sight_canvas_labels();
            canvas_props.on_open_lightbox = Some(Rc::clone(&callbacks.on_open_reticle_lightbox));
            render_sight_canvas(
                canvas_props,
                Some(Rc::clone(&callbacks.on_canvas_state_change)),
                window,
                cx,
            )
        }
    };

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .py(px(8.))
        .child(render_detail_header_bar(
            "sight-detail",
            meta,
            &callbacks.meta,
            window,
            cx,
        ))
        .child(preview_switcher)
        .child(active_preview_el);

    // Header summary + inline rename card
    content = content.child(
        div()
            .w_full()
            .p(px(14.))
            .rounded(px(14.))
            .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            TextField::outlined(
                                "sight-detail-rename-input",
                                rust_i18n::t!("manage.rename_label").into_owned(),
                                rename_input,
                            )
                            .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                            .clearable(false),
                        ),
                    )
                    .child(
                        Button::tonal(
                            "sight-detail-rename-save",
                            rust_i18n::t!("manage.rename_save_btn").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                        .disabled(!can_rename)
                        .loading(sess.renaming)
                        .on_activate(move |window, cx| on_rename(window, cx)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(tonal_pill(
                        &format_bytes(sess.byte_size),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                        true,
                        window,
                        cx,
                    ))
                    .when_some(
                        sess.active_blk_rel()
                            .map(str::to_owned)
                            .zip(ext.on_open_blk_editor.clone()),
                        |row, (blk_rel, on_open_blk)| {
                            row.child(
                                Button::outlined(
                                    "sight-detail-edit-blk",
                                    rust_i18n::t!("manage.sight_detail.edit_blk_btn").into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .leading_icon(symbol_icon(Symbol::CODE))
                                .disabled(sess.blk_editor_loading || sess.blk_editor_saving)
                                .loading(sess.blk_editor_loading)
                                .on_activate(move |window, cx| {
                                    on_open_blk(blk_rel.clone(), window, cx);
                                }),
                            )
                        },
                    ),
            ),
    );

    // Low-noise conflict warning when this sight participates in `SightsSlice::sight_conflicts`
    if let Some(conflict_msg) = format_sight_conflict_summary(&sess.sight_id, ext.sight_conflicts) {
        content = content.child(
            Banner::new("sight-detail-conflict-banner", conflict_msg)
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::WARNING)),
        );
    }

    // Embedded `wingman_editor::CodeEditor` (`EditorLanguage::Blk`) card when open
    if sess.blk_editor_open
        && let Some(editor_state) = ext.blk_editor_state
    {
        content = content.child(render_sight_blk_editor_card(
            sess,
            editor_state,
            is_locked,
            ext,
            window,
            cx,
        ));
    }

    // Compact collapsible lossless common sight parameters section
    if let Some(blk_rel) = sess.active_blk_rel()
        && ext.on_toggle_params_expanded.is_some()
        && ext.on_apply_sight_params.is_some()
    {
        content = content.child(render_sight_params_section(
            sess, blk_rel, is_locked, ext, window, cx,
        ));
    }

    // Optional missing `matchExpClass` warning for bare `.blk` sights targeting `all_tanks`
    if sess.bare_has_all_tanks() && sess.details.missing_match_exp_class_count > 0 {
        let on_patch = Rc::clone(&callbacks.on_patch_match_now);
        content = content
            .child(
                Banner::new(
                    "sight-detail-missing-match-banner",
                    rust_i18n::t!(
                        "manage.sight_detail.missing_match_banner",
                        count = sess.details.missing_match_exp_class_count
                    )
                    .into_owned(),
                )
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::WARNING)),
            )
            .child(
                Button::tonal(
                    "sight-detail-patch-match",
                    rust_i18n::t!("manage.sight_detail.patch_match_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .disabled(is_locked || sess.saving)
                .loading(sess.saving)
                .on_activate(move |window, cx| on_patch(window, cx)),
            );
    }

    // Unified Search-Dropdown + Clickable Capsule Target Selector
    let query = search_input.read(cx).value().trim().to_owned();
    let has_query = !query.is_empty();
    let show_apply_all_btn = sess.details.has_subdir_layout
        && sess.applied_targets.is_some()
        && !sess.details.target_dirs.is_empty();
    let on_apply_all = Rc::clone(&callbacks.on_apply_all_targets);

    let mut target_section = div().w_full().flex().flex_col().gap(px(10.)).child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                Text::title_small(rust_i18n::t!("manage.sight_detail.targets_title").into_owned())
                    .color(ColorRole::OnSurface),
            )
            .when(show_apply_all_btn, |row| {
                row.child(
                    Button::text(
                        "sight-detail-apply-all",
                        rust_i18n::t!(
                            "manage.sight_detail.apply_all_btn",
                            count = sess.details.target_dirs.len()
                        )
                        .into_owned(),
                    )
                    .size(ControlSize::ExtraSmall)
                    .disabled(is_locked || sess.saving)
                    .on_activate(move |window, cx| on_apply_all(window, cx)),
                )
            }),
    );

    target_section = target_section.child(render_toolbar_search_field(
        "sight-detail-target-search",
        "sight-detail-target-search-clear",
        rust_i18n::t!("manage.sight_detail.targets_title").into_owned(),
        rust_i18n::t!("manage.sight_detail.targets_search_placeholder").into_owned(),
        search_input,
        TOOLBAR_CONTROL_HEIGHT_PX,
        None,
        window,
        cx,
    ));

    if has_query {
        let candidates = search_supported_targets(sess, vehicle_names, &query);
        let dropdown_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);
        let dropdown_border = role_color(ColorRole::OutlineVariant, window, cx);
        let hover_bg = role_color(ColorRole::SecondaryContainer, window, cx);
        let hover_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
        let fg = role_color(ColorRole::OnSurface, window, cx);
        let muted = role_color(ColorRole::OnSurfaceVariant, window, cx);

        let mut dropdown = div()
            .id("sight-detail-search-dropdown")
            .w_full()
            .p(px(6.))
            .rounded(px(12.))
            .bg(dropdown_bg)
            .border_1()
            .border_color(dropdown_border)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(2.));

        if candidates.is_empty() {
            dropdown = dropdown.child(
                div().px(px(10.)).py(px(8.)).child(
                    Text::body_medium(
                        rust_i18n::t!("manage.sight_detail.targets_empty").into_owned(),
                    )
                    .color(ColorRole::OnSurfaceVariant),
                ),
            );
        } else {
            let disabled = is_locked || sess.saving;
            for (target_id, display_name) in candidates {
                let on_add = Rc::clone(&callbacks.on_add_target);
                let tid_click = target_id.clone();
                let a11y_label = rust_i18n::t!(
                    "manage.sight_detail.add_target_label",
                    name = display_name.clone()
                )
                .into_owned();
                let row_id = SharedString::from(format!("sight-target-option-{target_id}"));

                let btn = gpui_base::Button::new(row_id)
                    .role(Role::Button)
                    .accessibility_label(a11y_label)
                    .disabled(disabled)
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .text_color(fg)
                    .when(!disabled, |b| {
                        b.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                            .on_click(move |_, window, cx| {
                                on_add(tid_click.clone(), window, cx);
                            })
                    })
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::body_medium(display_name)
                                .color_override(fg)
                                .truncate_to_container(),
                        ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .child(symbol_icon(Symbol::ADD).size(px(16.)).color_override(muted)),
                    );
                dropdown = dropdown.child(btn);
            }
        }

        target_section = target_section.child(dropdown);
    }

    // Currently applied targets rendered as bounded clickable capsules
    let pill_bg = role_color(ColorRole::SecondaryContainer, window, cx);
    let pill_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
    let pill_hover_bg = role_color(ColorRole::ErrorContainer, window, cx);
    let pill_hover_fg = role_color(ColorRole::OnErrorContainer, window, cx);
    let pill_disabled = is_locked || sess.saving;

    let applied_area: gpui::AnyElement = match &sess.applied_targets {
        None if sess.details.has_subdir_layout => {
            let label = rust_i18n::t!(
                "manage.sight_detail.all_supported_pill",
                count = sess.details.target_dirs.len()
            )
            .into_owned();
            let a11y = rust_i18n::t!(
                "manage.sight_detail.remove_target_label",
                name = label.clone()
            )
            .into_owned();
            let on_clear = Rc::clone(&callbacks.on_clear_all_targets);

            div()
                .w_full()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .child(render_removable_capsule(
                    "sight-target-pill-all-supported".into(),
                    label,
                    a11y,
                    pill_bg,
                    pill_fg,
                    pill_hover_bg,
                    pill_hover_fg,
                    pill_disabled,
                    move |window, cx| on_clear(window, cx),
                ))
                .into_any_element()
        }
        Some(list) if !list.is_empty() => {
            let visible_count = if sess.show_all_applied_targets {
                list.len()
            } else {
                list.len().min(MAX_COLLAPSED_APPLIED_TARGETS)
            };
            let hidden_count = list.len().saturating_sub(visible_count);
            let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
            for target_id in &list[..visible_count] {
                let display_name = localized_vehicle_name(vehicle_names, target_id);
                let a11y = rust_i18n::t!(
                    "manage.sight_detail.remove_target_label",
                    name = display_name.clone()
                )
                .into_owned();
                let tid_remove = target_id.clone();
                let on_remove = Rc::clone(&callbacks.on_remove_target);
                pills = pills.child(render_removable_capsule(
                    SharedString::from(format!("sight-target-pill-{target_id}")),
                    display_name,
                    a11y,
                    pill_bg,
                    pill_fg,
                    pill_hover_bg,
                    pill_hover_fg,
                    pill_disabled,
                    move |window, cx| on_remove(tid_remove.clone(), window, cx),
                ));
            }
            if hidden_count > 0
                || (sess.show_all_applied_targets && list.len() > MAX_COLLAPSED_APPLIED_TARGETS)
            {
                let on_toggle_more = Rc::clone(&callbacks.on_toggle_show_all_targets);
                let toggle_label = if hidden_count > 0 {
                    rust_i18n::t!("detail_ux.sight_targets_show_more", count = hidden_count)
                        .into_owned()
                } else {
                    rust_i18n::t!("detail_ux.sight_targets_show_less").into_owned()
                };
                pills = pills.child(
                    Button::text("sight-targets-toggle-more", toggle_label)
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |window, cx| on_toggle_more(window, cx)),
                );
            }
            pills.into_any_element()
        }
        _ => Text::body_medium(rust_i18n::t!("manage.sight_detail.applied_empty").into_owned())
            .color(ColorRole::OnSurfaceVariant)
            .into_any_element(),
    };

    target_section = target_section.child(applied_area);
    content = content
        .child(target_section)
        .child(render_detail_tags_and_source(
            "sight-detail",
            meta,
            tag_input,
            url_input,
            &callbacks.meta,
            window,
            cx,
        ));

    div()
        .relative()
        .size_full()
        .child(
            div()
                .id("sight-detail-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical("sight-detail-sheet-scrollbar", scroll))
}

#[allow(clippy::too_many_arguments)]
fn render_removable_capsule(
    id: SharedString,
    label: String,
    a11y_label: String,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    hover_bg: gpui::Hsla,
    hover_fg: gpui::Hsla,
    disabled: bool,
    on_remove: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    gpui_base::Button::new(id)
        .role(Role::Button)
        .accessibility_label(a11y_label)
        .disabled(disabled)
        .px(px(10.))
        .py(px(5.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .flex()
        .items_center()
        .gap(px(5.))
        .flex_shrink_0()
        .when(!disabled, |b| {
            b.cursor_pointer()
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .on_click(move |_, window, cx| on_remove(window, cx))
        })
        .child(Text::label_medium(label).color_override(fg))
        .child(symbol_icon(Symbol::CLOSE).size(px(14.)).color_override(fg))
}

fn search_supported_targets(
    sess: &SightDetailSession,
    vehicle_names: &BTreeMap<String, String>,
    query: &str,
) -> Vec<(String, String)> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    let already_applied: BTreeSet<String> = sess
        .applied_targets
        .as_ref()
        .map(|list| list.iter().map(|t| t.to_ascii_lowercase()).collect())
        .unwrap_or_default();

    let mut scored: Vec<(u8, String, String)> = Vec::new();

    if sess.details.has_subdir_layout {
        for dir in &sess.details.target_dirs {
            let id_lower = dir.to_ascii_lowercase();
            if already_applied.contains(&id_lower) {
                continue;
            }
            let display = localized_vehicle_name(vehicle_names, dir);
            let display_lower = display.to_lowercase();
            if let Some(rank) = fuzzy_match_rank(&tokens, &display_lower, &id_lower) {
                scored.push((rank, dir.clone(), display));
            }
        }
    } else {
        if !already_applied.contains("all_tanks") {
            let all_label = rust_i18n::t!("import.sight_scope_all").into_owned();
            let all_lower = all_label.to_lowercase();
            if let Some(rank) = fuzzy_match_rank(&tokens, &all_lower, "all_tanks") {
                scored.push((rank, "all_tanks".to_owned(), all_label));
            }
        }
        for (id_lower, display) in vehicle_names {
            if already_applied.contains(id_lower) {
                continue;
            }
            let display_lower = display.to_lowercase();
            if let Some(rank) = fuzzy_match_rank(&tokens, &display_lower, id_lower) {
                scored.push((rank, id_lower.clone(), display.clone()));
            }
        }

        if scored.is_empty() {
            let trimmed = query.trim();
            let is_clean_slug = !trimmed.is_empty()
                && trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
            if is_clean_slug && !already_applied.contains(&trimmed.to_ascii_lowercase()) {
                scored.push((3, trimmed.to_owned(), trimmed.to_owned()));
            }
        }
    }

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase()))
            .then_with(|| a.1.cmp(&b.1))
    });
    scored
        .into_iter()
        .take(MAX_DROPDOWN_RESULTS)
        .map(|(_, id, display)| (id, display))
        .collect()
}

fn fuzzy_match_rank(tokens: &[String], display_lower: &str, id_lower: &str) -> Option<u8> {
    if !tokens
        .iter()
        .all(|tok| display_lower.contains(tok) || id_lower.contains(tok))
    {
        return None;
    }
    let first = &tokens[0];
    if display_lower == first || id_lower == first {
        Some(0)
    } else if display_lower.starts_with(first) {
        Some(1)
    } else if id_lower.starts_with(first) {
        Some(2)
    } else {
        Some(3)
    }
}

/// Builds a concise, low-noise conflict warning message when `sight_id` appears in
/// `SightsSlice::sight_conflicts` (either overridden by a higher-priority sight or overriding
/// lower-priority sights). Returns `None` when no conflicts involve `sight_id`.
pub fn format_sight_conflict_summary(
    sight_id: &str,
    conflicts: &[SightConflict],
) -> Option<String> {
    let mut overridden_count = 0usize;
    let mut first_winner: Option<&str> = None;
    let mut winning_overridden_mods = BTreeSet::new();

    for c in conflicts {
        if c.overridden_mod_ids.iter().any(|id| id == sight_id) {
            overridden_count += 1;
            if first_winner.is_none() {
                first_winner = Some(c.winner_display_name.as_str());
            }
        } else if c.winner_mod_id == sight_id {
            for overridden_id in &c.overridden_mod_ids {
                winning_overridden_mods.insert(overridden_id.as_str());
            }
        }
    }

    if overridden_count > 0 {
        return Some(
            rust_i18n::t!(
                "manage.sight_detail.conflict_overridden_banner",
                winner = first_winner.unwrap_or_default(),
                count = overridden_count
            )
            .into_owned(),
        );
    }
    if !winning_overridden_mods.is_empty() {
        return Some(
            rust_i18n::t!(
                "manage.sight_detail.conflict_winner_banner",
                count = winning_overridden_mods.len()
            )
            .into_owned(),
        );
    }
    None
}

fn render_sight_blk_editor_card(
    sess: &SightDetailSession,
    editor_state: &Entity<EditorState>,
    is_locked: bool,
    ext: &SightDetailExtensions<'_>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let blk_rel = sess
        .blk_editor_rel
        .as_deref()
        .or_else(|| sess.active_blk_rel())
        .unwrap_or_default()
        .to_owned();
    let display_name = blk_rel
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&blk_rel)
        .to_owned();
    let is_dirty = editor_is_dirty(editor_state, &sess.blk_editor_original, cx);
    let can_save = !is_locked
        && !sess.blk_editor_saving
        && !sess.blk_editor_loading
        && is_dirty
        && ext.on_save_blk_editor.is_some();

    let editor_for_save = editor_state.clone();
    let blk_rel_save = blk_rel.clone();
    let on_save = ext.on_save_blk_editor.clone();
    let on_close = ext.on_close_blk_editor.clone();

    div()
        .id("sight-detail-blk-editor-card")
        .w_full()
        .p(px(12.))
        .rounded(px(14.))
        .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
        .border_1()
        .border_color(role_color(ColorRole::OutlineVariant, window, cx))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w_0().child(
                        Text::label_medium(display_name)
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when_some(on_save, |row, cb| {
                            row.child(
                                Button::filled(
                                    "sight-detail-blk-save",
                                    rust_i18n::t!("manage.sight_detail.blk_save_btn").into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .disabled(!can_save)
                                .loading(sess.blk_editor_saving)
                                .on_activate(move |window, cx| {
                                    let text = editor_for_save.read(cx).value().to_string();
                                    cb(blk_rel_save.clone(), text, window, cx);
                                }),
                            )
                        })
                        .when_some(on_close, |row, cb| {
                            row.child(
                                Button::text(
                                    "sight-detail-blk-close",
                                    rust_i18n::t!("manage.sight_detail.blk_close_btn").into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .disabled(sess.blk_editor_saving)
                                .on_activate(move |window, cx| cb(window, cx)),
                            )
                        }),
                ),
        )
        .when_some(sess.blk_editor_error.clone(), |card, err| {
            card.child(
                Banner::new("sight-detail-blk-error", err)
                    .tone(SemanticTone::Danger)
                    .icon(symbol_icon(Symbol::ERROR)),
            )
        })
        .child(
            div().w_full().h(px(260.)).child(
                CodeEditor::new("sight-detail-blk-editor", editor_state)
                    .bordered(true)
                    .show_gutter(true)
                    .readonly(is_locked || sess.blk_editor_saving),
            ),
        )
}

fn render_sight_params_section(
    sess: &SightDetailSession,
    blk_rel: &str,
    is_locked: bool,
    ext: &SightDetailExtensions<'_>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let draft = sess.effective_param_draft();
    let disabled = is_locked || sess.saving || sess.blk_editor_saving;
    let chevron = if sess.params_expanded {
        Symbol::EXPAND_LESS
    } else {
        Symbol::EXPAND_MORE
    };
    let on_toggle = ext.on_toggle_params_expanded.clone();
    let on_update = ext.on_update_param_draft.clone();
    let on_apply = ext.on_apply_sight_params.clone();
    let blk_rel_owned = blk_rel.to_owned();
    let geometry_baseline = sess.geometry.as_ref().map(SightParamDraft::from_geometry);

    let fg = role_color(ColorRole::OnSurface, window, cx);
    let muted = role_color(ColorRole::OnSurfaceVariant, window, cx);
    let hover_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);

    let header = gpui_base::Button::new("sight-detail-params-toggle")
        .role(Role::Button)
        .accessibility_label(rust_i18n::t!("manage.sight_detail.params_title").into_owned())
        .w_full()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(move |_, window, cx| {
            if let Some(cb) = &on_toggle {
                cb(window, cx);
            }
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    symbol_icon(Symbol::TUNE)
                        .size(px(18.))
                        .color_override(muted),
                )
                .child(
                    Text::title_small(
                        rust_i18n::t!("manage.sight_detail.params_title").into_owned(),
                    )
                    .color_override(fg),
                ),
        )
        .child(symbol_icon(chevron).size(px(18.)).color_override(muted));

    div()
        .id("sight-detail-params-card")
        .w_full()
        .rounded(px(14.))
        .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
        .flex()
        .flex_col()
        .child(header)
        .when(sess.params_expanded, |card| {
            let on_font_dec = on_update.clone();
            let on_font_inc = on_update.clone();
            let on_line_dec = on_update.clone();
            let on_line_inc = on_update.clone();
            let on_color = on_update.clone();
            let on_light_color = on_update.clone();
            let on_vert = on_update.clone();
            let on_horz = on_update.clone();
            let on_mask = on_update.clone();
            let on_reset = on_update.clone();

            card.child(
                div()
                    .w_full()
                    .px(px(12.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(render_param_stepper_row(
                        "sight-param-font-size",
                        rust_i18n::t!("manage.sight_detail.param_font_size").into_owned(),
                        format!("{:.1}x", draft.font_size_mult),
                        disabled || draft.font_size_mult <= 0.35,
                        disabled || draft.font_size_mult >= 2.95,
                        move |window, cx| {
                            if let Some(cb) = &on_font_dec {
                                let mut next = draft;
                                next.font_size_mult = ((next.font_size_mult - 0.1) * 10.0)
                                    .round()
                                    .clamp(3.0, 30.0)
                                    / 10.0;
                                cb(next, window, cx);
                            }
                        },
                        move |window, cx| {
                            if let Some(cb) = &on_font_inc {
                                let mut next = draft;
                                next.font_size_mult = ((next.font_size_mult + 0.1) * 10.0)
                                    .round()
                                    .clamp(3.0, 30.0)
                                    / 10.0;
                                cb(next, window, cx);
                            }
                        },
                    ))
                    .child(render_param_stepper_row(
                        "sight-param-line-size",
                        rust_i18n::t!("manage.sight_detail.param_line_size").into_owned(),
                        format!("{:.1}x", draft.line_size_mult),
                        disabled || draft.line_size_mult <= 0.35,
                        disabled || draft.line_size_mult >= 3.95,
                        move |window, cx| {
                            if let Some(cb) = &on_line_dec {
                                let mut next = draft;
                                next.line_size_mult = ((next.line_size_mult - 0.1) * 10.0)
                                    .round()
                                    .clamp(3.0, 40.0)
                                    / 10.0;
                                cb(next, window, cx);
                            }
                        },
                        move |window, cx| {
                            if let Some(cb) = &on_line_inc {
                                let mut next = draft;
                                next.line_size_mult = ((next.line_size_mult + 0.1) * 10.0)
                                    .round()
                                    .clamp(3.0, 40.0)
                                    / 10.0;
                                cb(next, window, cx);
                            }
                        },
                    ))
                    .child(render_param_color_row(
                        "sight-param-color",
                        rust_i18n::t!("manage.sight_detail.param_color").into_owned(),
                        draft.crosshair_color,
                        disabled,
                        move |color, window, cx| {
                            if let Some(cb) = &on_color {
                                let mut next = draft;
                                next.crosshair_color = color;
                                cb(next, window, cx);
                            }
                        },
                        window,
                        cx,
                    ))
                    .child(render_param_color_row(
                        "sight-param-light-color",
                        rust_i18n::t!("manage.sight_detail.param_light_color").into_owned(),
                        draft.crosshair_light_color,
                        disabled,
                        move |color, window, cx| {
                            if let Some(cb) = &on_light_color {
                                let mut next = draft;
                                next.crosshair_light_color = color;
                                cb(next, window, cx);
                            }
                        },
                        window,
                        cx,
                    ))
                    .child(render_param_switch_row(
                        "sight-param-central-vert",
                        rust_i18n::t!("manage.sight_detail.param_central_vert").into_owned(),
                        draft.draw_central_line_vert,
                        disabled,
                        move |checked, window, cx| {
                            if let Some(cb) = &on_vert {
                                let mut next = draft;
                                next.draw_central_line_vert = checked;
                                cb(next, window, cx);
                            }
                        },
                    ))
                    .child(render_param_switch_row(
                        "sight-param-central-horz",
                        rust_i18n::t!("manage.sight_detail.param_central_horz").into_owned(),
                        draft.draw_central_line_horz,
                        disabled,
                        move |checked, window, cx| {
                            if let Some(cb) = &on_horz {
                                let mut next = draft;
                                next.draw_central_line_horz = checked;
                                cb(next, window, cx);
                            }
                        },
                    ))
                    .child(render_param_switch_row(
                        "sight-param-sight-mask",
                        rust_i18n::t!("manage.sight_detail.param_sight_mask").into_owned(),
                        draft.draw_sight_mask,
                        disabled,
                        move |checked, window, cx| {
                            if let Some(cb) = &on_mask {
                                let mut next = draft;
                                next.draw_sight_mask = checked;
                                cb(next, window, cx);
                            }
                        },
                    ))
                    .child(
                        div()
                            .w_full()
                            .pt(px(4.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .when_some(geometry_baseline.zip(on_reset), |row, (base, cb)| {
                                row.child(
                                    Button::text(
                                        "sight-param-reset",
                                        rust_i18n::t!("manage.sight_detail.params_reset_btn")
                                            .into_owned(),
                                    )
                                    .size(ControlSize::ExtraSmall)
                                    .disabled(disabled || draft == base)
                                    .on_activate(move |window, cx| cb(base, window, cx)),
                                )
                            })
                            .when_some(on_apply, |row, cb| {
                                let patch = draft.to_patch();
                                row.child(
                                    Button::tonal(
                                        "sight-param-apply",
                                        rust_i18n::t!("manage.sight_detail.params_apply_btn")
                                            .into_owned(),
                                    )
                                    .size(ControlSize::Small)
                                    .disabled(disabled)
                                    .loading(sess.saving)
                                    .on_activate(
                                        move |window, cx| {
                                            cb(blk_rel_owned.clone(), patch.clone(), window, cx);
                                        },
                                    ),
                                )
                            }),
                    ),
            )
        })
}

fn render_param_stepper_row(
    id_prefix: &'static str,
    label: String,
    value_text: String,
    dec_disabled: bool,
    inc_disabled: bool,
    on_dec: impl Fn(&mut Window, &mut App) + 'static,
    on_inc: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(Text::body_medium(label).color(ColorRole::OnSurface))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    Button::tonal(SharedString::from(format!("{id_prefix}-dec")), "-")
                        .size(ControlSize::ExtraSmall)
                        .disabled(dec_disabled)
                        .on_activate(on_dec),
                )
                .child(
                    div().w(px(44.)).flex().justify_center().child(
                        Text::label_medium(value_text)
                            .monospace(true)
                            .color(ColorRole::OnSurface),
                    ),
                )
                .child(
                    Button::tonal(SharedString::from(format!("{id_prefix}-inc")), "+")
                        .size(ControlSize::ExtraSmall)
                        .disabled(inc_disabled)
                        .on_activate(on_inc),
                ),
        )
}

fn render_param_color_row(
    id_prefix: &'static str,
    label: String,
    active_rgba: [u8; 4],
    disabled: bool,
    on_pick: impl Fn([u8; 4], &mut Window, &mut App) + 'static,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let on_pick = Rc::new(on_pick);
    let outline = role_color(ColorRole::Outline, window, cx);
    let primary = role_color(ColorRole::Primary, window, cx);

    let mut swatches = div().flex().items_center().gap(px(6.));
    for (idx, preset) in SIGHT_COLOR_PRESETS.iter().copied().enumerate() {
        let selected = preset[0] == active_rgba[0]
            && preset[1] == active_rgba[1]
            && preset[2] == active_rgba[2];
        let hex = ((preset[0] as u32) << 24)
            | ((preset[1] as u32) << 16)
            | ((preset[2] as u32) << 8)
            | (preset[3] as u32);
        let fill_color: gpui::Hsla = rgba(hex).into();
        let cb = Rc::clone(&on_pick);

        swatches = swatches.child(
            gpui_base::Button::new(SharedString::from(format!("{id_prefix}-swatch-{idx}")))
                .role(Role::Button)
                .accessibility_label(format!(
                    "RGBA {}, {}, {}, {}",
                    preset[0], preset[1], preset[2], preset[3]
                ))
                .disabled(disabled)
                .size(px(20.))
                .rounded_full()
                .bg(fill_color)
                .border_2()
                .border_color(if selected { primary } else { outline })
                .when(!disabled, |b| {
                    b.cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| cb(preset, window, cx))
                }),
        );
    }

    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(Text::body_medium(label).color(ColorRole::OnSurface))
        .child(swatches)
}

fn render_param_switch_row(
    id: &'static str,
    label: String,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(Text::body_medium(label.clone()).color(ColorRole::OnSurface))
        .child(
            Switch::new(id, label, checked)
                .show_label(false)
                .disabled(disabled)
                .on_change(move |next, window, cx| {
                    if !disabled {
                        on_change(next, window, cx);
                    }
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sight_param_draft_round_trips_from_geometry_to_patch() {
        let geom = SightGeometry {
            font_size_mult: 1.3,
            line_size_mult: 1.5,
            draw_central_line_vert: false,
            draw_central_line_horz: true,
            draw_sight_mask: true,
            crosshair_color: Some(wingman_core::SightColor {
                r: 40,
                g: 220,
                b: 110,
                a: 255,
            }),
            crosshair_light_color: Some(wingman_core::SightColor {
                r: 255,
                g: 64,
                b: 48,
                a: 255,
            }),
            ..SightGeometry::default()
        };
        let draft = SightParamDraft::from_geometry(&geom);
        let patch = draft.to_patch();
        assert_eq!(patch.font_size_mult, Some(1.3));
        assert_eq!(patch.line_size_mult, Some(1.5));
        assert_eq!(patch.crosshair_color, Some([40, 220, 110, 255]));
        assert_eq!(patch.crosshair_light_color, Some([255, 64, 48, 255]));
        assert_eq!(patch.draw_central_line_vert, Some(false));
        assert_eq!(patch.draw_central_line_horz, Some(true));
        assert_eq!(patch.draw_sight_mask, Some(true));
    }

    #[test]
    fn conflict_summary_only_triggers_for_involved_sights() {
        let conflicts = vec![SightConflict {
            target_dir: "all_tanks".to_owned(),
            blk_name: "custom.blk".to_owned(),
            winner_mod_id: "sight-a".to_owned(),
            winner_display_name: "Sight A".to_owned(),
            overridden_mod_ids: vec!["sight-b".to_owned()],
        }];
        assert!(format_sight_conflict_summary("sight-c", &conflicts).is_none());
        assert!(format_sight_conflict_summary("sight-a", &conflicts).is_some());
        assert!(format_sight_conflict_summary("sight-b", &conflicts).is_some());
    }
}
