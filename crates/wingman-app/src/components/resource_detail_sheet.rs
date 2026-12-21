//! Floating Material 3 Hangar & Mission Detail `SideSheet` (`SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Detached`) scoped to [`crate::features::manage::ManageView`].
//!
//! Displays real on-disk metadata (`entry_blk`, `mission_blk`, `mission_blks`, `usr_*.csv`,
//! `content/` assets, bounded file list), universal rename, and `content/` / `UserMissions/`
//! file overlap warnings across enabled hangars and missions in the viewed playset.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ControlSize, DialogCloseReason, DialogState, Divider, Scrollbar, SemanticTone,
    Sheet, SheetEdge, SheetMode, SheetPlacement, Text, TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{ContentOverlap, HangarDetails, MissionDetails, ModKind};

use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::format_bytes;
use crate::theme::role_color;

const MAX_VISIBLE_FILES: usize = 40;
const MAX_VISIBLE_OVERLAPS: usize = 20;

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
    /// `true` while a rename mutation is in flight.
    pub saving: bool,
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

    fn files(&self) -> &[String] {
        match &self.kind {
            ResourceDetailKind::Hangar(h) => &h.files,
            ResourceDetailKind::Mission(m) => &m.files,
        }
    }
}

/// Action callback taking no payload.
pub type ResourceDetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback invoked when the resource detail sheet closes.
pub type ResourceDetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callbacks wired from `ManageView` into the Hangar / Mission Detail `SideSheet`.
#[derive(Clone)]
pub struct ResourceDetailCallbacks {
    /// Commits the edited display name.
    pub on_rename: ResourceDetailActionFn,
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
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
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
                "resource-detail-reveal",
                rust_i18n::t!("manage.reveal_action").into_owned(),
            )
            .size(ControlSize::Small)
            .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
            .on_activate(move |window, cx| on_reveal(window, cx)),
        )
        .child(
            Button::text(
                "resource-detail-close",
                rust_i18n::t!("material.close").into_owned(),
            )
            .size(ControlSize::Small)
            .disabled(saving)
            .on_activate(move |window, cx| on_close(window, cx)),
        );

    Sheet::new("wingman-resource-detail-sheet", sheet_state, title, body)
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
    sess: &ResourceDetailSession,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &ResourceDetailCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let draft_name = rename_input.read(cx).value().trim().to_owned();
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
        .px(px(20.))
        .py(px(12.))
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
                        .items_end()
                        .gap(px(8.))
                        .child(
                            div().flex_1().min_w_0().child(
                                TextField::outlined(
                                    "resource-detail-rename-input",
                                    rust_i18n::t!("manage.rename_label").into_owned(),
                                    rename_input,
                                )
                                .clearable(false),
                            ),
                        )
                        .child(
                            Button::tonal(
                                "resource-detail-rename-save",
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
                        .child(tonal_pill(
                            &rust_i18n::t!("import.files_count", count = sess.files().len()),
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

    // Category-specific metadata
    match &sess.kind {
        ResourceDetailKind::Hangar(h) => {
            let mut meta = div()
                .w_full()
                .p(px(12.))
                .rounded(px(12.))
                .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            Text::label_medium(
                                rust_i18n::t!("manage.resource_detail.entry_blk_label")
                                    .into_owned(),
                            )
                            .color(ColorRole::OnSurfaceVariant),
                        )
                        .child(
                            Text::label_medium(h.entry_blk.clone())
                                .monospace(true)
                                .color(ColorRole::OnSurface),
                        ),
                );
            if let Some(mblk) = &h.mission_blk {
                meta = meta.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            Text::label_medium(
                                rust_i18n::t!("manage.resource_detail.mission_blk_label")
                                    .into_owned(),
                            )
                            .color(ColorRole::OnSurfaceVariant),
                        )
                        .child(
                            Text::label_medium(mblk.clone())
                                .monospace(true)
                                .color(ColorRole::OnSurface),
                        ),
                );
            }
            content = content.child(meta);
        }
        ResourceDetailKind::Mission(m) if !m.mission_blks.is_empty() => {
            let mut blks_col = div().w_full().flex().flex_col().gap(px(6.)).child(
                Text::title_small(
                    rust_i18n::t!("manage.resource_detail.mission_blks_title").into_owned(),
                )
                .color(ColorRole::OnSurface),
            );
            for blk in &m.mission_blks {
                blks_col = blks_col.child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                        .child(
                            Text::label_medium(blk.clone())
                                .monospace(true)
                                .color(ColorRole::OnSurface)
                                .truncate_to_container(),
                        ),
                );
            }
            content = content.child(blks_col);
        }
        ResourceDetailKind::Mission(_) => {}
    }

    // Bounded included files list
    let files = sess.files();
    if !files.is_empty() {
        let mut files_col = div().w_full().flex().flex_col().gap(px(6.)).child(
            Text::title_small(rust_i18n::t!("manage.resource_detail.files_title").into_owned())
                .color(ColorRole::OnSurface),
        );
        for file in files.iter().take(MAX_VISIBLE_FILES) {
            files_col = files_col.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .child(
                        Text::label_medium(file.clone())
                            .monospace(true)
                            .color(ColorRole::OnSurfaceVariant)
                            .truncate_to_container(),
                    ),
            );
        }
        if files.len() > MAX_VISIBLE_FILES {
            let extra = files.len() - MAX_VISIBLE_FILES;
            files_col = files_col.child(tonal_pill(
                &format!("+{extra}"),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));
        }
        content = content.child(Divider::horizontal()).child(files_col);
    }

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
