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

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ButtonGroup, ButtonGroupItem, ButtonGroupSelection, ButtonGroupWidth,
    ControlSize, DialogCloseReason, DialogState, Scrollbar, SemanticTone, Sheet, SheetEdge,
    SheetMode, SheetPlacement, Text, TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{SightDetails, SightGeometry, SightRecord, SightScope};

use crate::components::detail_meta::{
    DetailMetaCallbacks, DetailMetaState, localized_sight_canvas_labels, render_detail_footer,
    render_detail_header_bar, render_detail_preview_pane, render_detail_tags_and_source,
};
use crate::components::sight_canvas::{
    SIGHT_CANVAS_HEIGHT_PX, SightCanvasContent, SightCanvasProps, SightCanvasState,
    SightCanvasStateChangeFn, render_sight_canvas,
};
use crate::components::{
    DETAIL_RENAME_ROW_HEIGHT_PX, TOOLBAR_CONTROL_HEIGHT_PX, render_toolbar_search_field, tonal_pill,
};
use crate::icons::symbol_icon;
use crate::store::{format_bytes, localized_vehicle_name};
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

impl SightPreviewMode {
    fn as_id(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Reticle => "reticle",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        match id {
            "preview" => Some(Self::Preview),
            "reticle" => Some(Self::Reticle),
            _ => None,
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
    /// `true` while a target update or `matchExpClass` patch is running in the background.
    pub saving: bool,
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
            geometry_error: None,
            details,
            applied_targets,
            show_all_applied_targets: false,
            renaming: false,
            saving: false,
        }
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
    pub fn canvas_content(&self) -> SightCanvasContent<'_> {
        if self.geometry_loading {
            SightCanvasContent::Loading
        } else if let Some(geom) = self.geometry.as_ref() {
            SightCanvasContent::Ready(geom)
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
            window,
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };

    let saving = session.is_some_and(|s| s.saving || s.renaming)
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

    let on_mode_change = Rc::clone(&callbacks.on_preview_mode_change);
    let preview_switcher = ButtonGroup::connected(
        "sight-detail-preview-mode",
        rust_i18n::t!("detail_ux.sight_tab_preview").into_owned(),
        [
            ButtonGroupItem::new(
                SightPreviewMode::Preview.as_id(),
                rust_i18n::t!("detail_ux.sight_tab_preview").into_owned(),
            ),
            ButtonGroupItem::new(
                SightPreviewMode::Reticle.as_id(),
                rust_i18n::t!("detail_ux.sight_tab_reticle").into_owned(),
            ),
        ],
    )
    .size(ControlSize::ExtraSmall)
    .width(ButtonGroupWidth::FitContent)
    .sliding_indicator(true)
    .selection(
        ButtonGroupSelection::SingleRequired,
        [SharedString::from(sess.preview_mode.as_id())],
    )
    .on_change(move |selection, window, cx| {
        if let Some(first) = selection.into_iter().next()
            && let Some(next) = SightPreviewMode::from_id(first.as_ref())
        {
            on_mode_change(next, window, cx);
        }
    });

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
        .child(
            div().w_full().flex().items_center().justify_start().child(
                div()
                    .flex_none()
                    .p(px(3.))
                    .rounded_full()
                    .bg(role_color(ColorRole::SurfaceContainerHigh, window, cx))
                    .child(preview_switcher),
            ),
        )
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
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(tonal_pill(
                        &format_bytes(sess.byte_size),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                        true,
                        window,
                        cx,
                    )),
            ),
    );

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
