//! Floating Material 3 Skin Detail `SideSheet` (`SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Detached`) scoped to [`crate::features::manage::ManageView`].
//!
//! Displays real on-disk skin metadata without cluttering the main grid cards:
//! - Optional cover preview image + custom cover image picker
//! - Universal display name editor (automatically updates the human-readable `UserSkins/` folder)
//! - Vehicle IDs paired with dynamic local `lang/units.csv` localized names
//! - Pure-Rust DDS header specs (`width×height · format · size`)
//! - Missing texture warnings & lossless one-click `.tga` ↔ `.dds` extension mismatch repair

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, StyledImage as _, Window, div, img, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ControlSize, DialogCloseReason, DialogState, Divider, Scrollbar, SemanticTone,
    Sheet, SheetEdge, SheetMode, SheetPlacement, Text, TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{SkinDetails, SkinViewItem};

use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::format_bytes;
use crate::theme::role_color;

const MAX_VISIBLE_TEXTURES: usize = 40;
const MAX_VISIBLE_MISSING: usize = 30;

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
    /// Authoritative on-disk inspection details (DDS headers, cover, mismatches, missing textures).
    pub details: SkinDetails,
    /// `true` while a rename, cover update, or `.blk` extension repair is in flight.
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
            saving: false,
        }
    }
}

/// Action callback taking no payload.
pub type SkinDetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback invoked when the skin detail sheet closes.
pub type SkinDetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callbacks wired from `ManageView` into the Skin Detail `SideSheet`.
#[derive(Clone)]
pub struct SkinDetailCallbacks {
    /// Commits the edited display name (and updates the `UserSkins/` deploy folder name).
    pub on_rename: SkinDetailActionFn,
    /// Opens an image file picker to set a custom cover preview image.
    pub on_pick_cover: SkinDetailActionFn,
    /// Runs lossless one-click `.tga` ↔ `.dds` extension repair on the skin's `.blk` manifest(s).
    pub on_fix_extensions: SkinDetailActionFn,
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
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SkinDetailCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    let body = if let Some(sess) = session {
        render_body(
            sess,
            is_locked,
            rename_input,
            scroll,
            &callbacks,
            window,
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };

    let saving = session.is_some_and(|s| s.saving);
    let on_reveal = Rc::clone(&callbacks.on_reveal);
    let on_close = Rc::clone(&callbacks.on_close);
    let on_closed = Rc::clone(&callbacks.on_closed);

    let footer = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .child(
            Button::text(
                "skin-detail-reveal",
                rust_i18n::t!("manage.reveal_action").into_owned(),
            )
            .size(ControlSize::Small)
            .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
            .on_activate(move |window, cx| on_reveal(window, cx)),
        )
        .child(
            Button::text(
                "skin-detail-close",
                rust_i18n::t!("material.close").into_owned(),
            )
            .size(ControlSize::Small)
            .disabled(saving)
            .on_activate(move |window, cx| on_close(window, cx)),
        );

    Sheet::new(
        "wingman-skin-detail-sheet",
        sheet_state,
        rust_i18n::t!("manage.skin_detail.title").into_owned(),
        body,
    )
    .edge(SheetEdge::End)
    .mode(SheetMode::Modal)
    .placement(SheetPlacement::Detached)
    .extent(px(450.))
    .max_width(px(480.))
    .show_close(true)
    .footer(footer)
    .on_closed(move |reason, window, cx| on_closed(reason, window, cx))
}

#[allow(clippy::too_many_arguments)]
fn render_body(
    sess: &SkinDetailSession,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &SkinDetailCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let draft_name = rename_input.read(cx).value().trim().to_owned();
    let can_rename =
        !is_locked && !sess.saving && !draft_name.is_empty() && draft_name != sess.display_name;

    let on_rename = Rc::clone(&callbacks.on_rename);
    let on_pick_cover = Rc::clone(&callbacks.on_pick_cover);

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .px(px(20.))
        .py(px(12.));

    // Cover preview card (when present) + Change Cover button
    let mut cover_row = div().w_full().flex().flex_col().gap(px(8.));
    if let Some(preview_path) = &sess.details.preview_image {
        cover_row = cover_row.child(
            div()
                .w_full()
                .h(px(164.))
                .rounded(px(14.))
                .overflow_hidden()
                .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                .child(
                    img(preview_path.clone())
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Cover),
                ),
        );
    }
    cover_row = cover_row.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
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
                Button::tonal(
                    "skin-detail-change-cover",
                    rust_i18n::t!("manage.skin_detail.change_cover_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::IMAGE))
                .disabled(sess.saving)
                .on_activate(move |window, cx| on_pick_cover(window, cx)),
            ),
    );
    content = content.child(cover_row);

    // Inline display-name rename row + read-only deployed UserSkins folder name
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
                    .items_end()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            TextField::outlined(
                                "skin-detail-rename-input",
                                rust_i18n::t!("manage.rename_label").into_owned(),
                                rename_input,
                            )
                            .clearable(false),
                        ),
                    )
                    .child(
                        Button::tonal(
                            "skin-detail-rename-save",
                            rust_i18n::t!("manage.rename_save_btn").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .disabled(!can_rename)
                        .loading(sess.saving)
                        .on_activate(move |window, cx| on_rename(window, cx)),
                    ),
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
        let mut mismatch_list = div().w_full().flex().flex_col().gap(px(4.));
        for m in sess.details.extension_mismatches.iter().take(12) {
            mismatch_list = mismatch_list.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .child(
                        Text::label_medium(format!("{} → {}", m.referenced, m.actual_on_disk))
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    ),
            );
        }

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
            .child(mismatch_list)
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

    // Missing textures warning (truly absent on disk)
    if !sess.details.missing_textures.is_empty() {
        let mut missing_col = div().w_full().flex().flex_col().gap(px(4.));
        for miss in sess
            .details
            .missing_textures
            .iter()
            .take(MAX_VISIBLE_MISSING)
        {
            missing_col = missing_col.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .child(
                        Text::label_medium(miss.clone())
                            .monospace(true)
                            .color(ColorRole::Error)
                            .truncate_to_container(),
                    ),
            );
        }
        content = content
            .child(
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
            )
            .child(missing_col);
    }

    // Vehicles section: localized names from local `units.csv` + raw vehicle IDs
    if !sess.details.vehicle_ids.is_empty() {
        let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
        for display in &sess.vehicle_display_names {
            pills = pills.child(tonal_pill(
                display,
                ColorRole::PrimaryContainer,
                ColorRole::OnPrimaryContainer,
                false,
                window,
                cx,
            ));
        }
        for vid in &sess.details.vehicle_ids {
            pills = pills.child(tonal_pill(
                vid,
                ColorRole::SecondaryContainer,
                ColorRole::OnSecondaryContainer,
                true,
                window,
                cx,
            ));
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

    // Pure-Rust DDS header specs
    if !sess.details.dds_textures.is_empty() {
        let mut dds_col = div().w_full().flex().flex_col().gap(px(6.)).child(
            Text::title_small(rust_i18n::t!("manage.skin_detail.dds_title").into_owned())
                .color(ColorRole::OnSurface),
        );
        for dds in sess.details.dds_textures.iter().take(MAX_VISIBLE_TEXTURES) {
            let spec = format!(
                "{}×{} · {} · {}",
                dds.width,
                dds.height,
                dds.format,
                format_bytes(dds.byte_size)
            );
            dds_col = dds_col.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::label_medium(dds.file_name.clone())
                                .monospace(true)
                                .color(ColorRole::OnSurface)
                                .truncate_to_container(),
                        ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Text::label_medium(spec)
                                .monospace(true)
                                .color(ColorRole::OnSurfaceVariant),
                        ),
                    ),
            );
        }
        if sess.details.dds_textures.len() > MAX_VISIBLE_TEXTURES {
            let extra = sess.details.dds_textures.len() - MAX_VISIBLE_TEXTURES;
            dds_col = dds_col.child(tonal_pill(
                &format!("+{extra}"),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));
        }
        content = content.child(Divider::horizontal()).child(dds_col);
    }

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
