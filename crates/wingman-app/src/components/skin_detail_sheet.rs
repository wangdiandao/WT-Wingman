//! Floating Material 3 Skin Detail `SideSheet` (`SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Docked`) scoped to [`crate::features::manage::ManageView`].
//!
//! Displays concise on-disk skin controls without file list clutter:
//! - Shared prev/next item cycling, favorite star, inline enable toggle, and adaptive preview pane
//!   (with one-click DDS texture fallback generation)
//! - Universal display name editor (automatically updates the human-readable `UserSkins/` folder)
//! - Real DDS resolution & format summary pill (e.g. `8K · BC7`), byte size, and `.tga` count
//! - Clickable localized vehicle pills resolved from local `lang/units.csv` (clicking filters the
//!   Skins list to that vehicle)
//! - Missing texture notice & lossless one-click `.tga` ↔ `.dds` extension mismatch repair
//! - Custom tags & optional source URL metadata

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
use wingman_core::{SkinDetails, SkinViewItem};

use crate::components::detail_meta::{
    DetailMetaCallbacks, DetailMetaState, render_detail_footer, render_detail_header_bar,
    render_detail_preview_pane, render_detail_tags_and_source,
};
use crate::components::{DETAIL_RENAME_ROW_HEIGHT_PX, tonal_pill};
use crate::icons::symbol_icon;
use crate::store::format_bytes;
use crate::theme::role_color;

/// Active Skin Detail inspection/edit session owned locally by `ManageView`.
#[derive(Debug, Clone)]
pub struct SkinDetailSession {
    /// Library ID of the inspected skin.
    pub skin_id: String,
    /// Current display name of the skin.
    pub display_name: String,
    /// On-disk byte size of the managed skin directory.
    pub byte_size: u64,
    /// Localized vehicle names resolved dynamically from `<WT_ROOT>/lang/units.csv`.
    pub vehicle_display_names: Vec<String>,
    /// Authoritative on-disk inspection details (DDS headers, mismatches, missing textures).
    pub details: SkinDetails,
    /// `true` while a display-name rename is in flight.
    pub renaming: bool,
    /// `true` while a `.blk` extension repair is in flight.
    pub saving: bool,
}

impl SkinDetailSession {
    /// Builds a detail session from a [`SkinViewItem`] and freshly inspected [`SkinDetails`].
    pub fn from_item(item: &SkinViewItem, details: SkinDetails) -> Self {
        Self {
            skin_id: item.record.id.clone(),
            display_name: item.record.display_name.clone(),
            byte_size: item.record.byte_size,
            vehicle_display_names: item.vehicle_display_names.clone(),
            details,
            renaming: false,
            saving: false,
        }
    }
}

/// Action callback taking no payload.
pub type SkinDetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback invoked when the user clicks a localized vehicle pill to filter the Skins list.
pub type SkinFilterVehicleFn = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback invoked when the skin detail sheet closes.
pub type SkinDetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callbacks wired from `ManageView` into the Skin Detail `SideSheet`.
#[derive(Clone)]
pub struct SkinDetailCallbacks {
    /// Shared metadata, navigation, preview, tags, and source URL callbacks.
    pub meta: DetailMetaCallbacks,
    /// Commits the edited display name (and updates the `UserSkins/` deploy folder name).
    pub on_rename: SkinDetailActionFn,
    /// Runs lossless one-click `.tga` ↔ `.dds` extension repair on the skin's `.blk` manifest(s).
    pub on_fix_extensions: SkinDetailActionFn,
    /// Closes the sheet and filters the Skins list to the clicked vehicle label.
    pub on_filter_vehicle: SkinFilterVehicleFn,
    /// Reveals the managed skin directory in the OS file explorer.
    pub on_reveal: SkinDetailActionFn,
    /// Closes the detail sheet explicitly.
    pub on_close: SkinDetailActionFn,
    /// Invoked after the sheet finishes closing by any reason.
    pub on_closed: SkinDetailClosedFn,
}

/// Renders the floating detached Skin Detail `SideSheet`.
#[allow(clippy::too_many_arguments)]
pub fn render_skin_detail_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&SkinDetailSession>,
    meta: Option<&DetailMetaState>,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SkinDetailCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    let body = if let (Some(sess), Some(meta_state)) = (session, meta) {
        render_body(
            sess,
            meta_state,
            is_locked,
            rename_input,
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
        "skin-detail",
        meta.and_then(|m| m.source_url.as_deref()),
        saving,
        on_reveal,
        on_open_url,
        on_close,
    );

    Sheet::new(
        "wingman-skin-detail-sheet",
        sheet_state,
        rust_i18n::t!("manage.skin_detail.title").into_owned(),
        body,
    )
    .edge(SheetEdge::End)
    .mode(SheetMode::Modal)
    .placement(SheetPlacement::Docked)
    .extent(px(450.))
    .max_width(px(480.))
    .show_close(true)
    .footer(footer)
    .on_closed(move |reason, window, cx| on_closed(reason, window, cx))
}

#[allow(clippy::too_many_arguments)]
fn render_body(
    sess: &SkinDetailSession,
    meta: &DetailMetaState,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &SkinDetailCallbacks,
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
    let dds_summary = sess.details.resolution_format_summary();

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .px(px(20.))
        .py(px(12.))
        .child(render_detail_header_bar(
            "skin-detail",
            meta,
            &callbacks.meta,
            window,
            cx,
        ))
        .child(render_detail_preview_pane(
            "skin-detail-preview",
            meta,
            true,
            &callbacks.meta,
            window,
            cx,
        ));

    // Inline display-name rename row, size/DDS/TGA pills & read-only deployed UserSkins folder name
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
                                "skin-detail-rename-input",
                                rust_i18n::t!("manage.rename_label").into_owned(),
                                rename_input,
                            )
                            .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                            .clearable(false),
                        ),
                    )
                    .child(
                        Button::tonal(
                            "skin-detail-rename-save",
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
                    .gap(px(6.))
                    .child(tonal_pill(
                        &format_bytes(sess.byte_size),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                        true,
                        window,
                        cx,
                    ))
                    .when_some(dds_summary, |row, summary| {
                        row.child(tonal_pill(
                            &summary,
                            ColorRole::SecondaryContainer,
                            ColorRole::OnSecondaryContainer,
                            true,
                            window,
                            cx,
                        ))
                    })
                    .when(sess.details.tga_texture_count > 0, |row| {
                        row.child(tonal_pill(
                            &rust_i18n::t!(
                                "manage.skin_detail.tga_count",
                                count = sess.details.tga_texture_count
                            ),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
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
                    .gap(px(2.))
                    .child(
                        Text::label_medium(
                            rust_i18n::t!("manage.skin_detail.deploy_folder_label").into_owned(),
                        )
                        .color(ColorRole::OnSurfaceVariant),
                    )
                    .child(
                        div().w_full().min_w_0().child(
                            Text::label_medium(format!(
                                "UserSkins/{}",
                                sess.details.deploy_folder_name
                            ))
                            .id("skin-detail-deploy-folder")
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                        ),
                    ),
            ),
    );

    // `.tga` <-> `.dds` extension mismatch detector & lossless one-click repair
    if !sess.details.extension_mismatches.is_empty() {
        let on_fix = Rc::clone(&callbacks.on_fix_extensions);
        content = content
            .child(
                Banner::new(
                    "skin-detail-mismatch-banner",
                    rust_i18n::t!(
                        "manage.skin_detail.mismatch_banner",
                        count = sess.details.extension_mismatches.len()
                    )
                    .into_owned(),
                )
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::BUILD)),
            )
            .child(
                Button::filled(
                    "skin-detail-fix-ext",
                    rust_i18n::t!("manage.skin_detail.fix_mismatch_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .disabled(is_locked || sess.saving)
                .loading(sess.saving)
                .on_activate(move |window, cx| on_fix(window, cx)),
            );
    }

    // Missing textures warning banner (without file list clutter)
    if !sess.details.missing_textures.is_empty() {
        content = content.child(
            Banner::new(
                "skin-detail-missing-banner",
                rust_i18n::t!(
                    "manage.skin_detail.missing_banner",
                    count = sess.details.missing_textures.len()
                )
                .into_owned(),
            )
            .tone(SemanticTone::Warning)
            .icon(symbol_icon(Symbol::WARNING)),
        );
    }

    // Clickable vehicle pills: clicking closes the sheet and filters the Skins list to that vehicle
    let vehicle_labels: Vec<String> = if !sess.vehicle_display_names.is_empty() {
        sess.vehicle_display_names.clone()
    } else {
        sess.details.vehicle_ids.clone()
    };
    if !vehicle_labels.is_empty() {
        let pill_bg = role_color(ColorRole::PrimaryContainer, window, cx);
        let pill_fg = role_color(ColorRole::OnPrimaryContainer, window, cx);
        let pill_hover_bg = role_color(ColorRole::Primary, window, cx).opacity(0.22);

        let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
        for (idx, display) in vehicle_labels.iter().enumerate() {
            let on_filter = Rc::clone(&callbacks.on_filter_vehicle);
            let label = display.clone();
            pills = pills.child(
                gpui_base::Button::new(SharedString::from(format!("skin-detail-vehicle-{idx}")))
                    .role(Role::Button)
                    .accessibility_label(label.clone())
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .bg(pill_bg)
                    .text_color(pill_fg)
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(move |s| s.bg(pill_hover_bg))
                    .on_click(move |_, window, cx| on_filter(label.clone(), window, cx))
                    .child(Text::label_medium(display.clone()).color_override(pill_fg)),
            );
        }
        content = content.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    Text::title_small(
                        rust_i18n::t!("manage.skin_detail.vehicles_title").into_owned(),
                    )
                    .color(ColorRole::OnSurface),
                )
                .child(pills),
        );
    }

    // Shared custom tags & optional source URL section
    content = content.child(render_detail_tags_and_source(
        "skin-detail",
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
                .id("skin-detail-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical("skin-detail-sheet-scrollbar", scroll))
}
