//! Floating Material 3 Sight Detail `SideSheet` (`SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Detached`) scoped to [`crate::features::manage::ManageView`].
//!
//! - Structured `UserSights/<target>/` packs render their real target directories (with live
//!   filtering for large multi-vehicle packs) and `.blk` file list read-only.
//! - Bare `.blk` sights allow switching between `all_tanks` and specific vehicle IDs, plus
//!   one-click lossless `matchExpClass` patching when missing.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, Checkbox, CheckboxState, Chip, ControlSize, DialogCloseReason, DialogState,
    Divider, Scrollbar, SemanticTone, Sheet, SheetEdge, SheetMode, SheetPlacement, Text, TextField,
    TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{SightDetails, SightRecord, SightScope};

use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::format_bytes;
use crate::theme::role_color;

/// Maximum target directory pills rendered at once inside the detail drawer so multi-thousand-file
/// packs remain instant.
const MAX_VISIBLE_TARGETS: usize = 60;
/// Maximum `.blk` filenames rendered at once inside the detail drawer.
const MAX_VISIBLE_BLK_FILES: usize = 40;

/// Active Sight Detail inspection/edit session owned locally by `ManageView`.
#[derive(Debug, Clone)]
pub struct SightDetailSession {
    /// Library ID of the inspected sight.
    pub sight_id: String,
    /// Display name of the inspected sight.
    pub display_name: String,
    /// Current on-disk byte size of the managed sight directory.
    pub byte_size: u64,
    /// Authoritative on-disk layout, targets, and `.blk` files.
    pub details: SightDetails,
    /// Bare-sight scope editor state (`true` = `all_tanks`, `false` = custom vehicle IDs).
    pub edit_all_tanks: bool,
    /// Initial comma-separated vehicle IDs string for the bare-sight text input.
    pub initial_vehicles: String,
    /// Whether switching/saving to `all_tanks` should auto-patch missing `matchExpClass`.
    pub auto_add_match_exp_class: bool,
    /// `true` while a scope update or `matchExpClass` patch is running in the background.
    pub saving: bool,
}

impl SightDetailSession {
    /// Builds a detail session from a [`SightRecord`] and its freshly inspected [`SightDetails`].
    pub fn from_record(record: &SightRecord, details: SightDetails) -> Self {
        let (edit_all_tanks, initial_vehicles) = match &record.scope {
            SightScope::AllTanks => (true, String::new()),
            SightScope::Vehicles(vs) if vs.is_empty() => (true, String::new()),
            SightScope::Vehicles(vs) => (false, vs.join(", ")),
        };
        let auto_add_match_exp_class = details.missing_match_exp_class_count > 0;

        Self {
            sight_id: record.id.clone(),
            display_name: record.display_name.clone(),
            byte_size: record.byte_size,
            details,
            edit_all_tanks,
            initial_vehicles,
            auto_add_match_exp_class,
            saving: false,
        }
    }

    /// Resolves the edited [`SightScope`] for a bare sight from the UI controls.
    pub fn resolve_scope(&self, custom_vehicles_raw: &str) -> Option<SightScope> {
        if self.details.has_subdir_layout {
            return None;
        }
        if self.edit_all_tanks {
            Some(SightScope::AllTanks)
        } else {
            let vehicles: Vec<String> = custom_vehicles_raw
                .split([',', ';', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if vehicles.is_empty() {
                None
            } else {
                Some(SightScope::Vehicles(vehicles))
            }
        }
    }
}

/// Action callback taking no payload.
pub type DetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback taking a boolean state change.
pub type DetailBoolFn = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Callback invoked when the detail sheet closes.
pub type DetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callbacks wired from `ManageView` into the Sight Detail `SideSheet`.
#[derive(Clone)]
pub struct SightDetailCallbacks {
    /// Commits the edited display name for the sight.
    pub on_rename: DetailActionFn,
    /// Switches bare-sight scope mode (`true` = `all_tanks`, `false` = custom vehicle IDs).
    pub on_set_all_tanks: DetailBoolFn,
    /// Toggles automatic `matchExpClass` patching when saving to `all_tanks`.
    pub on_toggle_auto_match: DetailBoolFn,
    /// Immediately patches missing `matchExpClass` entries on disk.
    pub on_patch_match_now: DetailActionFn,
    /// Persists the edited bare-sight scope and reconciles if active.
    pub on_save_scope: DetailActionFn,
    /// Reveals the sight's managed library folder in the OS file explorer.
    pub on_reveal: DetailActionFn,
    /// Closes the detail sheet explicitly.
    pub on_close: DetailActionFn,
    /// Invoked after the sheet finishes closing by any reason.
    pub on_closed: DetailClosedFn,
}

/// Renders the floating detached Sight Detail `SideSheet`.
#[allow(clippy::too_many_arguments)]
pub fn render_sight_detail_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&SightDetailSession>,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    search_input: &Entity<TextFieldState>,
    vehicles_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SightDetailCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    let body = if let Some(sess) = session {
        render_body(
            sess,
            is_locked,
            rename_input,
            search_input,
            vehicles_input,
            scroll,
            &callbacks,
            window,
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };

    let is_structured = session.is_some_and(|s| s.details.has_subdir_layout);
    let saving = session.is_some_and(|s| s.saving);
    let can_save = session.is_some_and(|s| {
        !s.details.has_subdir_layout
            && !is_locked
            && !s.saving
            && s.resolve_scope(&vehicles_input.read(cx).value()).is_some()
    });

    let on_reveal = Rc::clone(&callbacks.on_reveal);
    let on_close = Rc::clone(&callbacks.on_close);
    let on_save = Rc::clone(&callbacks.on_save_scope);

    let footer = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .child(
            Button::text(
                "sight-detail-reveal",
                rust_i18n::t!("manage.reveal_action").into_owned(),
            )
            .size(ControlSize::Small)
            .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
            .on_activate(move |window, cx| on_reveal(window, cx)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::text(
                        "sight-detail-close",
                        rust_i18n::t!("material.close").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .disabled(saving)
                    .on_activate(move |window, cx| on_close(window, cx)),
                )
                .when(!is_structured, |row| {
                    row.child(
                        Button::filled(
                            "sight-detail-save",
                            rust_i18n::t!("manage.sight_detail.save_btn").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .disabled(!can_save)
                        .loading(saving)
                        .on_activate(move |window, cx| on_save(window, cx)),
                    )
                }),
        );

    let on_closed = Rc::clone(&callbacks.on_closed);
    Sheet::new(
        "wingman-sight-detail-sheet",
        sheet_state,
        rust_i18n::t!("manage.sight_detail.title").into_owned(),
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
    sess: &SightDetailSession,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    search_input: &Entity<TextFieldState>,
    vehicles_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &SightDetailCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let layout_pill = if sess.details.has_subdir_layout {
        rust_i18n::t!("manage.sight_detail.preserved_badge").into_owned()
    } else if sess.edit_all_tanks {
        rust_i18n::t!("import.sight_scope_all").into_owned()
    } else {
        rust_i18n::t!("import.sight_scope_custom").into_owned()
    };

    let draft_name = rename_input.read(cx).value().trim().to_owned();
    let can_rename =
        !is_locked && !sess.saving && !draft_name.is_empty() && draft_name != sess.display_name;
    let on_rename = Rc::clone(&callbacks.on_rename);

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .px(px(20.))
        .py(px(12.))
        // Header summary + inline rename card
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
                                    "sight-detail-rename-input",
                                    rust_i18n::t!("manage.rename_label").into_owned(),
                                    rename_input,
                                )
                                .clearable(false),
                            ),
                        )
                        .child(
                            Button::tonal(
                                "sight-detail-rename-save",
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
                        .gap(px(8.))
                        .child(tonal_pill(
                            &layout_pill,
                            ColorRole::PrimaryContainer,
                            ColorRole::OnPrimaryContainer,
                            false,
                            window,
                            cx,
                        ))
                        .child(tonal_pill(
                            &rust_i18n::t!(
                                "import.files_count",
                                count = sess.details.blk_files.len()
                            ),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        ))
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

    if sess.details.has_subdir_layout {
        let query = search_input.read(cx).value().trim().to_ascii_lowercase();
        let filtered_targets: Vec<&String> = sess
            .details
            .target_dirs
            .iter()
            .filter(|t| query.is_empty() || t.to_ascii_lowercase().contains(&query))
            .collect();

        let mut target_section = div().w_full().flex().flex_col().gap(px(10.)).child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    Text::title_small(
                        rust_i18n::t!("manage.sight_detail.targets_title").into_owned(),
                    )
                    .color(ColorRole::OnSurface),
                )
                .child(tonal_pill(
                    &sess.details.target_dirs.len().to_string(),
                    ColorRole::SurfaceContainerHigh,
                    ColorRole::OnSurfaceVariant,
                    true,
                    window,
                    cx,
                )),
        );

        if sess.details.target_dirs.len() > 8 {
            target_section = target_section.child(
                TextField::outlined(
                    "sight-detail-target-search",
                    rust_i18n::t!("manage.sight_detail.targets_title").into_owned(),
                    search_input,
                )
                .placeholder(
                    rust_i18n::t!("manage.sight_detail.targets_search_placeholder").into_owned(),
                )
                .clearable(true),
            );
        }

        if filtered_targets.is_empty() {
            target_section = target_section.child(
                Text::body_medium(rust_i18n::t!("manage.sight_detail.targets_empty").into_owned())
                    .color(ColorRole::OnSurfaceVariant),
            );
        } else {
            let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
            for target in filtered_targets.iter().take(MAX_VISIBLE_TARGETS) {
                pills = pills.child(tonal_pill(
                    target,
                    ColorRole::SecondaryContainer,
                    ColorRole::OnSecondaryContainer,
                    true,
                    window,
                    cx,
                ));
            }
            if filtered_targets.len() > MAX_VISIBLE_TARGETS {
                let extra = filtered_targets.len() - MAX_VISIBLE_TARGETS;
                pills = pills.child(tonal_pill(
                    &format!("+{extra}"),
                    ColorRole::SurfaceContainerHigh,
                    ColorRole::OnSurfaceVariant,
                    true,
                    window,
                    cx,
                ));
            }
            target_section = target_section.child(pills);
        }

        content = content.child(target_section);
    } else {
        // Bare `.blk` sight: optional missing `matchExpClass` warning + scope controls
        if sess.details.missing_match_exp_class_count > 0 {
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

        let on_all = Rc::clone(&callbacks.on_set_all_tanks);
        let on_custom = Rc::clone(&callbacks.on_set_all_tanks);
        let on_auto = Rc::clone(&callbacks.on_toggle_auto_match);

        content = content.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    Text::title_small(rust_i18n::t!("import.sight_scope_label").into_owned())
                        .color(ColorRole::OnSurface),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            Chip::filter(
                                "sight-detail-scope-all",
                                rust_i18n::t!("import.sight_scope_all").into_owned(),
                            )
                            .tonal(true)
                            .selected(sess.edit_all_tanks)
                            .disabled(is_locked || sess.saving)
                            .on_change(move |_, window, cx| on_all(true, window, cx)),
                        )
                        .child(
                            Chip::filter(
                                "sight-detail-scope-custom",
                                rust_i18n::t!("import.sight_scope_custom").into_owned(),
                            )
                            .tonal(true)
                            .selected(!sess.edit_all_tanks)
                            .disabled(is_locked || sess.saving)
                            .on_change(move |_, window, cx| on_custom(false, window, cx)),
                        ),
                )
                .when(
                    sess.edit_all_tanks && sess.details.missing_match_exp_class_count > 0,
                    |col| {
                        col.child(
                            Checkbox::new(
                                "sight-detail-auto-match",
                                rust_i18n::t!("import.sight_auto_add_match").into_owned(),
                                CheckboxState::from(sess.auto_add_match_exp_class),
                            )
                            .disabled(is_locked || sess.saving)
                            .on_change(move |state, window, cx| {
                                on_auto(state.is_checked(), window, cx);
                            }),
                        )
                    },
                )
                .when(!sess.edit_all_tanks, |col| {
                    col.child(
                        TextField::outlined(
                            "sight-detail-vehicles-input",
                            rust_i18n::t!("import.sight_scope_custom").into_owned(),
                            vehicles_input,
                        )
                        .placeholder(rust_i18n::t!("import.sight_scope_placeholder").into_owned())
                        .clearable(true),
                    )
                }),
        );
    }

    // Real `.blk` file list (bounded)
    if !sess.details.blk_files.is_empty() {
        let mut files_col = div().w_full().flex().flex_col().gap(px(6.)).child(
            Text::title_small(rust_i18n::t!("manage.sight_detail.blk_files_title").into_owned())
                .color(ColorRole::OnSurface),
        );
        for blk in sess.details.blk_files.iter().take(MAX_VISIBLE_BLK_FILES) {
            files_col = files_col.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .child(
                        Text::label_medium(blk.clone())
                            .monospace(true)
                            .color(ColorRole::OnSurfaceVariant)
                            .truncate_to_container(),
                    ),
            );
        }
        if sess.details.blk_files.len() > MAX_VISIBLE_BLK_FILES {
            let extra = sess.details.blk_files.len() - MAX_VISIBLE_BLK_FILES;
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
                .id("sight-detail-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical("sight-detail-sheet-scrollbar", scroll))
}
