//! Floating Material 3 Hangar & Mission Detail `SideSheet` (`SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Docked`) scoped to [`crate::features::manage::ManageView`].
//!
//! Displays shared navigation/favorite/enable bar, adaptive cover preview, concise metadata
//! (`entry_blk`, `mission_blk`, `level`, `localized_title`, `mission_type`, `player_unit_class`,
//! `usr_*.csv`, `content/` assets), universal rename, `content/` / `UserMissions/` path overlap
//! warnings, missing asset warnings, compact Hangar `dof`/`env`/`weather` quick-tweaks + `.blk`
//! `CodeEditor`, Mission player vehicle replacement picker, and custom tags & optional source URL.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ControlSize, DialogCloseReason, DialogState, Scrollbar, SemanticTone, Sheet,
    SheetEdge, SheetMode, SheetPlacement, Text, TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{ContentOverlap, HangarDetails, MissionDetails, ModKind};
use wingman_editor::{CodeEditor, EditorState, editor_is_dirty};

use crate::components::detail_meta::{
    DetailMetaCallbacks, DetailMetaState, render_detail_footer, render_detail_header_bar,
    render_detail_preview_pane, render_detail_tags_and_source,
};
use crate::components::{
    DETAIL_RENAME_ROW_HEIGHT_PX, TOOLBAR_CONTROL_HEIGHT_PX, render_toolbar_search_field, tonal_pill,
};
use crate::icons::symbol_icon;
use crate::store::{format_bytes, localized_vehicle_name};
use crate::theme::role_color;

const MAX_VISIBLE_OVERLAPS: usize = 20;
const MAX_VEHICLE_DROPDOWN_RESULTS: usize = 10;

/// Inspected payload kind for [`ResourceDetailSession`].
#[derive(Debug, Clone)]
pub enum ResourceDetailKind {
    /// Custom hangar inspection details.
    Hangar(HangarDetails),
    /// Custom user mission inspection details.
    Mission(MissionDetails),
}

/// Active Hangar / Mission detail session owned locally by `ManageView`.
#[derive(Debug, Clone)]
pub struct ResourceDetailSession {
    /// Library ID of the inspected hangar or mission.
    pub mod_id: String,
    /// Current display name.
    pub display_name: String,
    /// Total on-disk byte size.
    pub byte_size: u64,
    /// Category-specific real inspection details.
    pub kind: ResourceDetailKind,
    /// `true` while a rename, hangar param patch, or vehicle replacement mutation is in flight.
    pub saving: bool,
    /// `true` when the Hangar `.blk` `CodeEditor` panel is open.
    pub blk_editor_open: bool,
    /// `true` while reading the Hangar `.blk` text from disk.
    pub blk_editor_loading: bool,
    /// `true` while saving the edited Hangar `.blk` text to disk.
    pub blk_editor_saving: bool,
    /// Last loaded/saved `.blk` text used for O(1) dirty detection.
    pub blk_editor_baseline: String,
    /// Optional concise read/parse/save error shown above the `.blk` editor.
    pub blk_editor_error: Option<SharedString>,
    /// `true` when the compact Mission "Replace player vehicle" picker is expanded.
    pub vehicle_picker_open: bool,
}

impl ResourceDetailSession {
    /// Returns the corresponding backend [`ModKind`].
    pub const fn mod_kind(&self) -> ModKind {
        match self.kind {
            ResourceDetailKind::Hangar(_) => ModKind::Hangar,
            ResourceDetailKind::Mission(_) => ModKind::Mission,
        }
    }

    fn overlaps(&self) -> &[ContentOverlap] {
        match &self.kind {
            ResourceDetailKind::Hangar(h) => &h.content_overlaps,
            ResourceDetailKind::Mission(m) => &m.content_overlaps,
        }
    }

    fn missing_assets(&self) -> &[String] {
        match &self.kind {
            ResourceDetailKind::Hangar(h) => &h.missing_assets,
            ResourceDetailKind::Mission(m) => &m.missing_assets,
        }
    }
}

/// Action callback taking no payload.
pub type ResourceDetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Action callback taking a string payload (e.g. replacement vehicle `unit_class`).
pub type ResourceDetailStringFn = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback invoked when the resource detail sheet closes.
pub type ResourceDetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Input state entities owned by `ManageView` and bound into the Hangar / Mission Detail sheet.
pub struct ResourceDetailInputs<'a> {
    /// Display name rename field.
    pub rename: &'a Entity<TextFieldState>,
    /// Custom tag input field.
    pub tag: &'a Entity<TextFieldState>,
    /// Source URL input field.
    pub url: &'a Entity<TextFieldState>,
    /// Hangar `dof_near_amount` input field.
    pub hangar_dof_near: &'a Entity<TextFieldState>,
    /// Hangar `dof_far_amount` input field.
    pub hangar_dof_far: &'a Entity<TextFieldState>,
    /// Hangar `env` input field.
    pub hangar_env: &'a Entity<TextFieldState>,
    /// Hangar `weather` input field.
    pub hangar_weather: &'a Entity<TextFieldState>,
    /// Optional active `.blk` [`EditorState`] when the Hangar `.blk` editor is open.
    pub blk_editor: Option<&'a Entity<EditorState>>,
    /// Mission replacement vehicle search input field.
    pub mission_vehicle_search: &'a Entity<TextFieldState>,
}

/// Callbacks wired from `ManageView` into the Hangar / Mission Detail `SideSheet`.
#[derive(Clone)]
pub struct ResourceDetailCallbacks {
    /// Shared metadata, navigation, preview, tags, and source URL callbacks.
    pub meta: DetailMetaCallbacks,
    /// Commits the edited display name.
    pub on_rename: ResourceDetailActionFn,
    /// Applies the edited Hangar `dof`/`env`/`weather` parameters via `patch_hangar_params`.
    pub on_patch_hangar_params: ResourceDetailActionFn,
    /// Opens or closes the Hangar `.blk` `CodeEditor` panel (loading via `read_mod_blk_text`).
    pub on_toggle_blk_editor: ResourceDetailActionFn,
    /// Saves the edited Hangar `.blk` text via `save_mod_blk_text`.
    pub on_save_blk: ResourceDetailActionFn,
    /// Toggles the compact Mission "Replace player vehicle" picker.
    pub on_toggle_vehicle_picker: ResourceDetailActionFn,
    /// Replaces the Mission player vehicle `unit_class` via `replace_mission_player_vehicle`.
    pub on_replace_player_vehicle: ResourceDetailStringFn,
    /// Reveals the managed resource directory in the OS file explorer.
    pub on_reveal: ResourceDetailActionFn,
    /// Closes the sheet explicitly.
    pub on_close: ResourceDetailActionFn,
    /// Invoked after the sheet finishes closing by any reason.
    pub on_closed: ResourceDetailClosedFn,
}

/// Renders the floating detached Hangar / Mission Detail `SideSheet`.
#[allow(clippy::too_many_arguments)]
pub fn render_resource_detail_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&ResourceDetailSession>,
    meta: Option<&DetailMetaState>,
    vehicle_names: &BTreeMap<String, String>,
    is_locked: bool,
    inputs: ResourceDetailInputs<'_>,
    scroll: &ScrollHandle,
    callbacks: ResourceDetailCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    let title = match session.map(|s| &s.kind) {
        Some(ResourceDetailKind::Mission(_)) => {
            rust_i18n::t!("manage.resource_detail.mission_title").into_owned()
        }
        _ => rust_i18n::t!("manage.resource_detail.hangar_title").into_owned(),
    };

    let body = if let (Some(sess), Some(meta_state)) = (session, meta) {
        render_body(
            sess,
            meta_state,
            vehicle_names,
            is_locked,
            &inputs,
            scroll,
            &callbacks,
            window,
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };

    let saving = session.is_some_and(|s| s.saving || s.blk_editor_saving)
        || meta.is_some_and(|m| m.preview_busy || m.meta_busy);
    let on_reveal = Rc::clone(&callbacks.on_reveal);
    let on_open_url = Rc::clone(&callbacks.meta.on_open_url);
    let on_close = Rc::clone(&callbacks.on_close);
    let on_closed = Rc::clone(&callbacks.on_closed);

    let footer = render_detail_footer(
        "resource-detail",
        meta.and_then(|m| m.source_url.as_deref()),
        saving,
        on_reveal,
        on_open_url,
        on_close,
    );

    let (extent_px, max_width_px) = if session.is_some_and(|s| s.blk_editor_open) {
        (560., 620.)
    } else {
        (432., 448.)
    };

    Sheet::new("wingman-resource-detail-sheet", sheet_state, title, body)
        .edge(SheetEdge::End)
        .mode(SheetMode::Modal)
        .placement(SheetPlacement::Docked)
        .extent(px(extent_px))
        .max_width(px(max_width_px))
        .show_close(true)
        .footer(footer)
        .on_closed(move |reason, window, cx| on_closed(reason, window, cx))
}

#[allow(clippy::too_many_arguments)]
fn render_body(
    sess: &ResourceDetailSession,
    meta: &DetailMetaState,
    vehicle_names: &BTreeMap<String, String>,
    is_locked: bool,
    inputs: &ResourceDetailInputs<'_>,
    scroll: &ScrollHandle,
    callbacks: &ResourceDetailCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let draft_name = inputs.rename.read(cx).value().trim().to_owned();
    let can_rename =
        !is_locked && !sess.saving && !draft_name.is_empty() && draft_name != sess.display_name;
    let on_rename = Rc::clone(&callbacks.on_rename);

    let (has_custom_content, has_loc_csv) = match &sess.kind {
        ResourceDetailKind::Hangar(h) => (h.has_custom_content, false),
        ResourceDetailKind::Mission(m) => (m.has_custom_content, m.has_loc_csv),
    };

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .py(px(8.))
        .child(render_detail_header_bar(
            "resource-detail",
            meta,
            &callbacks.meta,
            window,
            cx,
        ))
        .child(render_detail_preview_pane(
            "resource-detail-preview",
            meta,
            false,
            &callbacks.meta,
            window,
            cx,
        ))
        .child(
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
                                    "resource-detail-rename-input",
                                    rust_i18n::t!("manage.rename_label").into_owned(),
                                    inputs.rename,
                                )
                                .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                                .clearable(false),
                            ),
                        )
                        .child(
                            Button::tonal(
                                "resource-detail-rename-save",
                                rust_i18n::t!("manage.rename_save_btn").into_owned(),
                            )
                            .size(ControlSize::Small)
                            .height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                            .disabled(!can_rename)
                            .loading(sess.saving)
                            .on_activate(move |window, cx| on_rename(window, cx)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(tonal_pill(
                            &format_bytes(sess.byte_size),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        ))
                        .when(has_custom_content, |row| {
                            row.child(tonal_pill(
                                &rust_i18n::t!("manage.resource_detail.custom_content_badge"),
                                ColorRole::SecondaryContainer,
                                ColorRole::OnSecondaryContainer,
                                false,
                                window,
                                cx,
                            ))
                        })
                        .when(has_loc_csv, |row| {
                            row.child(tonal_pill(
                                &rust_i18n::t!("manage.resource_detail.loc_csv_badge"),
                                ColorRole::PrimaryContainer,
                                ColorRole::OnPrimaryContainer,
                                false,
                                window,
                                cx,
                            ))
                        }),
                ),
        );

    // Missing referenced assets warning banner (shown only when missing assets exist)
    let missing = sess.missing_assets();
    if !missing.is_empty() {
        let mut missing_list = div().w_full().flex().flex_col().gap(px(4.));
        for asset in missing.iter().take(MAX_VISIBLE_OVERLAPS) {
            missing_list = missing_list.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .child(
                        Text::label_medium(asset.clone())
                            .monospace(true)
                            .color(ColorRole::Error)
                            .truncate_to_container(),
                    ),
            );
        }
        content = content
            .child(
                Banner::new(
                    "resource-detail-missing-assets-banner",
                    rust_i18n::t!(
                        "manage.resource_detail.missing_assets_banner",
                        count = missing.len()
                    )
                    .into_owned(),
                )
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::WARNING)),
            )
            .child(missing_list);
    }

    // Content / UserMissions path overlap warning banner
    let overlaps = sess.overlaps();
    if !overlaps.is_empty() {
        let mut overlap_list = div().w_full().flex().flex_col().gap(px(6.));
        for ov in overlaps.iter().take(MAX_VISIBLE_OVERLAPS) {
            overlap_list = overlap_list.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        Text::label_medium(ov.relative_path.clone())
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        Text::label_medium(
                            rust_i18n::t!(
                                "manage.resource_detail.overlap_with",
                                name = ov.other_display_name
                            )
                            .into_owned(),
                        )
                        .color(ColorRole::Error),
                    ),
            );
        }
        content = content
            .child(
                Banner::new(
                    "resource-detail-overlap-banner",
                    rust_i18n::t!(
                        "manage.resource_detail.overlap_banner",
                        count = overlaps.len()
                    )
                    .into_owned(),
                )
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::WARNING)),
            )
            .child(overlap_list);
    }

    // Category-specific metadata, quick-tweaks, and editors
    match &sess.kind {
        ResourceDetailKind::Hangar(h) => {
            content = render_hangar_sections(
                content, sess, h, is_locked, inputs, callbacks, window, cx,
            );
        }
        ResourceDetailKind::Mission(m) => {
            content = render_mission_sections(
                content,
                sess,
                m,
                vehicle_names,
                is_locked,
                inputs,
                callbacks,
                window,
                cx,
            );
        }
    }

    // Shared custom tags & optional source URL section
    content = content.child(render_detail_tags_and_source(
        "resource-detail",
        meta,
        inputs.tag,
        inputs.url,
        &callbacks.meta,
        window,
        cx,
    ));

    div()
        .relative()
        .size_full()
        .child(
            div()
                .id("resource-detail-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical(
            "resource-detail-sheet-scrollbar",
            scroll,
        ))
}

fn render_meta_row(label: String, value: String, monospace: bool) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .min_w_0()
        .child(
            div()
                .flex_shrink_0()
                .child(Text::label_medium(label).color(ColorRole::OnSurfaceVariant)),
        )
        .child(
            div().flex_1().min_w_0().flex().justify_end().child(
                Text::label_medium(value)
                    .monospace(monospace)
                    .color(ColorRole::OnSurface)
                    .truncate_to_container(),
            ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_hangar_sections(
    mut content: gpui::Div,
    sess: &ResourceDetailSession,
    h: &HangarDetails,
    is_locked: bool,
    inputs: &ResourceDetailInputs<'_>,
    callbacks: &ResourceDetailCallbacks,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let on_toggle_blk = Rc::clone(&callbacks.on_toggle_blk_editor);
    let blk_btn_label = if sess.blk_editor_open {
        rust_i18n::t!("manage.resource_detail.close_blk_btn").into_owned()
    } else {
        rust_i18n::t!("manage.resource_detail.edit_blk_btn").into_owned()
    };

    let mut meta_box = div()
        .w_full()
        .p(px(12.))
        .rounded(px(12.))
        .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(render_meta_row(
            rust_i18n::t!("manage.resource_detail.entry_blk_label").into_owned(),
            h.entry_blk.clone(),
            true,
        ));
    if let Some(mblk) = &h.mission_blk {
        meta_box = meta_box.child(render_meta_row(
            rust_i18n::t!("manage.resource_detail.mission_blk_label").into_owned(),
            mblk.clone(),
            true,
        ));
    }
    if let Some(level) = &h.level {
        meta_box = meta_box.child(render_meta_row(
            rust_i18n::t!("manage.resource_detail.level_label").into_owned(),
            level.clone(),
            true,
        ));
    }
    meta_box = meta_box.child(
        div().w_full().pt(px(4.)).flex().justify_end().child(
            Button::tonal("resource-detail-edit-blk-btn", blk_btn_label)
                .size(ControlSize::ExtraSmall)
                .leading_icon(symbol_icon(Symbol::CODE).size(px(16.)))
                .loading(sess.blk_editor_loading)
                .disabled(sess.blk_editor_loading || sess.blk_editor_saving)
                .on_activate(move |window, cx| on_toggle_blk(window, cx)),
        ),
    );
    content = content.child(meta_box);

    // Inline `.blk` CodeEditor panel (opened via "Edit .blk")
    if sess.blk_editor_open {
        let on_save_blk = Rc::clone(&callbacks.on_save_blk);
        let on_close_blk = Rc::clone(&callbacks.on_toggle_blk_editor);
        let is_dirty = inputs
            .blk_editor
            .is_some_and(|ed| editor_is_dirty(ed, &sess.blk_editor_baseline, cx));
        let outline = role_color(ColorRole::OutlineVariant, window, cx);

        let mut editor_box = div()
            .w_full()
            .p(px(10.))
            .rounded(px(12.))
            .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
            .flex()
            .flex_col()
            .gap(px(8.));

        if let Some(err) = &sess.blk_editor_error {
            editor_box = editor_box.child(
                Banner::new("resource-detail-blk-error", err.clone())
                    .tone(SemanticTone::Danger)
                    .icon(symbol_icon(Symbol::ERROR)),
            );
        }

        if let Some(editor) = inputs.blk_editor {
            editor_box = editor_box.child(
                div()
                    .w_full()
                    .h(px(300.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(outline)
                    .overflow_hidden()
                    .child(
                        CodeEditor::new("resource-detail-blk-editor", editor)
                            .readonly(is_locked)
                            .show_gutter(true),
                    ),
            );
        }

        editor_box = editor_box.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .child(
                    Button::text(
                        "resource-detail-blk-cancel",
                        rust_i18n::t!("material.close").into_owned(),
                    )
                    .size(ControlSize::ExtraSmall)
                    .disabled(sess.blk_editor_saving)
                    .on_activate(move |window, cx| on_close_blk(window, cx)),
                )
                .when(!is_locked, |row| {
                    row.child(
                        Button::filled(
                            "resource-detail-blk-save",
                            rust_i18n::t!("manage.resource_detail.save_blk_btn").into_owned(),
                        )
                        .size(ControlSize::ExtraSmall)
                        .disabled(!is_dirty || sess.blk_editor_saving)
                        .loading(sess.blk_editor_saving)
                        .on_activate(move |window, cx| on_save_blk(window, cx)),
                    )
                }),
        );

        content = content.child(editor_box);
    }

    // Compact `dof` / `env` / `weather` quick-tweak section (only when editable)
    if !is_locked {
        let dof_near_raw = inputs.hangar_dof_near.read(cx).value().trim().to_owned();
        let dof_far_raw = inputs.hangar_dof_far.read(cx).value().trim().to_owned();
        let env_raw = inputs.hangar_env.read(cx).value().trim().to_owned();
        let weather_raw = inputs.hangar_weather.read(cx).value().trim().to_owned();

        let near_valid = dof_near_raw.is_empty() || dof_near_raw.parse::<f32>().is_ok();
        let far_valid = dof_far_raw.is_empty() || dof_far_raw.parse::<f32>().is_ok();
        let has_any = !dof_near_raw.is_empty()
            || !dof_far_raw.is_empty()
            || !env_raw.is_empty()
            || !weather_raw.is_empty();
        let can_apply = has_any && near_valid && far_valid && !sess.saving;
        let on_patch = Rc::clone(&callbacks.on_patch_hangar_params);

        content = content.child(
            div()
                .w_full()
                .p(px(12.))
                .rounded(px(12.))
                .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            Text::title_small(
                                rust_i18n::t!("manage.resource_detail.hangar_tweaks_title")
                                    .into_owned(),
                            )
                            .color(ColorRole::OnSurface),
                        )
                        .child(
                            Button::tonal(
                                "resource-detail-hangar-tweak-apply",
                                rust_i18n::t!("manage.resource_detail.hangar_tweaks_apply")
                                    .into_owned(),
                            )
                            .size(ControlSize::ExtraSmall)
                            .disabled(!can_apply)
                            .loading(sess.saving)
                            .on_activate(move |window, cx| on_patch(window, cx)),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().flex_1().min_w_0().child(
                                TextField::outlined(
                                    "resource-detail-dof-near",
                                    rust_i18n::t!("manage.resource_detail.dof_near_label")
                                        .into_owned(),
                                    inputs.hangar_dof_near,
                                )
                                .placeholder("0.0")
                                .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                                .clearable(false),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                TextField::outlined(
                                    "resource-detail-dof-far",
                                    rust_i18n::t!("manage.resource_detail.dof_far_label")
                                        .into_owned(),
                                    inputs.hangar_dof_far,
                                )
                                .placeholder("0.0")
                                .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                                .clearable(false),
                            ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().flex_1().min_w_0().child(
                                TextField::outlined(
                                    "resource-detail-env",
                                    rust_i18n::t!("manage.resource_detail.env_label").into_owned(),
                                    inputs.hangar_env,
                                )
                                .placeholder("Day")
                                .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                                .clearable(false),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                TextField::outlined(
                                    "resource-detail-weather",
                                    rust_i18n::t!("manage.resource_detail.weather_label")
                                        .into_owned(),
                                    inputs.hangar_weather,
                                )
                                .placeholder("clear")
                                .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                                .clearable(false),
                            ),
                        ),
                ),
        );
    }

    content
}

#[allow(clippy::too_many_arguments)]
fn render_mission_sections(
    mut content: gpui::Div,
    sess: &ResourceDetailSession,
    m: &MissionDetails,
    vehicle_names: &BTreeMap<String, String>,
    is_locked: bool,
    inputs: &ResourceDetailInputs<'_>,
    callbacks: &ResourceDetailCallbacks,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let has_meta = m.localized_title.is_some()
        || m.mission_type.is_some()
        || m.level.is_some()
        || m.player_unit_class.is_some();

    if has_meta {
        let mut meta_box = div()
            .w_full()
            .p(px(12.))
            .rounded(px(12.))
            .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
            .flex()
            .flex_col()
            .gap(px(6.));

        if let Some(loc_title) = &m.localized_title {
            meta_box = meta_box.child(render_meta_row(
                rust_i18n::t!("manage.resource_detail.mission_localized_title_label").into_owned(),
                loc_title.clone(),
                false,
            ));
        }
        if let Some(mtype) = &m.mission_type {
            meta_box = meta_box.child(render_meta_row(
                rust_i18n::t!("manage.resource_detail.mission_type_label").into_owned(),
                mtype.clone(),
                false,
            ));
        }
        if let Some(level) = &m.level {
            meta_box = meta_box.child(render_meta_row(
                rust_i18n::t!("manage.resource_detail.level_label").into_owned(),
                level.clone(),
                true,
            ));
        }

        if let Some(unit_class) = &m.player_unit_class {
            let vehicle_label = localized_vehicle_name(vehicle_names, unit_class);
            let can_replace = !is_locked && !m.mission_blks.is_empty();
            let on_toggle_picker = Rc::clone(&callbacks.on_toggle_vehicle_picker);

            meta_box = meta_box.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .min_w_0()
                    .child(
                        div().flex_shrink_0().child(
                            Text::label_medium(
                                rust_i18n::t!("manage.resource_detail.player_vehicle_label")
                                    .into_owned(),
                            )
                            .color(ColorRole::OnSurfaceVariant),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(6.))
                            .child(
                                Text::label_medium(vehicle_label)
                                    .color(ColorRole::OnSurface)
                                    .truncate_to_container(),
                            )
                            .when(can_replace, |row| {
                                row.child(
                                    Button::text(
                                        "resource-detail-replace-vehicle-btn",
                                        rust_i18n::t!(
                                            "manage.resource_detail.replace_vehicle_btn"
                                        )
                                        .into_owned(),
                                    )
                                    .size(ControlSize::ExtraSmall)
                                    .disabled(sess.saving)
                                    .on_activate(move |window, cx| on_toggle_picker(window, cx)),
                                )
                            }),
                    ),
            );

            if sess.vehicle_picker_open && can_replace {
                let query = inputs
                    .mission_vehicle_search
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                meta_box = meta_box.child(
                    div().w_full().pt(px(4.)).child(render_toolbar_search_field(
                        "resource-detail-vehicle-search",
                        "resource-detail-vehicle-search-clear",
                        rust_i18n::t!("manage.resource_detail.replace_vehicle_btn").into_owned(),
                        rust_i18n::t!("manage.resource_detail.replace_vehicle_placeholder")
                            .into_owned(),
                        inputs.mission_vehicle_search,
                        TOOLBAR_CONTROL_HEIGHT_PX,
                        None,
                        window,
                        cx,
                    )),
                );

                if !query.is_empty() {
                    let candidates = search_replacement_vehicles(vehicle_names, unit_class, &query);
                    let dropdown_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);
                    let dropdown_border = role_color(ColorRole::OutlineVariant, window, cx);
                    let hover_bg = role_color(ColorRole::SecondaryContainer, window, cx);
                    let hover_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
                    let fg = role_color(ColorRole::OnSurface, window, cx);
                    let muted = role_color(ColorRole::OnSurfaceVariant, window, cx);

                    let mut dropdown = div()
                        .id("resource-detail-vehicle-dropdown")
                        .w_full()
                        .p(px(6.))
                        .rounded(px(10.))
                        .bg(dropdown_bg)
                        .border_1()
                        .border_color(dropdown_border)
                        .shadow_md()
                        .flex()
                        .flex_col()
                        .gap(px(2.));

                    for (veh_id, display_name) in candidates {
                        let on_replace = Rc::clone(&callbacks.on_replace_player_vehicle);
                        let vid_click = veh_id.clone();
                        let row_id =
                            SharedString::from(format!("mission-vehicle-option-{veh_id}"));
                        dropdown = dropdown.child(
                            gpui_base::Button::new(row_id)
                                .role(Role::Button)
                                .accessibility_label(display_name.clone())
                                .disabled(sess.saving)
                                .w_full()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .text_color(fg)
                                .when(!sess.saving, |b| {
                                    b.cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                                        .on_click(move |_, window, cx| {
                                            on_replace(vid_click.clone(), window, cx);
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
                                    div().flex_shrink_0().child(
                                        Text::label_small(veh_id)
                                            .monospace(true)
                                            .color_override(muted),
                                    ),
                                ),
                        );
                    }

                    meta_box = meta_box.child(dropdown);
                }
            }
        }

        content = content.child(meta_box);
    }

    content
}

fn search_replacement_vehicles(
    vehicle_names: &BTreeMap<String, String>,
    current_unit_class: &str,
    query: &str,
) -> Vec<(String, String)> {
    let q = query.to_ascii_lowercase();
    let mut results = Vec::new();
    let mut exact_seen = false;

    for (vid, name) in vehicle_names {
        if vid.eq_ignore_ascii_case(current_unit_class) {
            continue;
        }
        if vid.to_ascii_lowercase().contains(&q) || name.to_lowercase().contains(&q) {
            if vid.eq_ignore_ascii_case(query) {
                exact_seen = true;
            }
            results.push((vid.clone(), name.clone()));
            if results.len() >= MAX_VEHICLE_DROPDOWN_RESULTS {
                break;
            }
        }
    }

    if !exact_seen && !query.eq_ignore_ascii_case(current_unit_class) && !query.contains(' ') {
        results.push((query.to_owned(), query.to_owned()));
    }

    results
}
