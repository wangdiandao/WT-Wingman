//! Floating Material 3 Sound Detail & Effective `sound/mod/` Map `SideSheet`s
//! (`SheetEdge::End`, `SheetMode::Modal`, `SheetPlacement::Detached`) scoped to
//! [`crate::features::manage::ManageView`].
//!
//! - **Sound Detail `SideSheet`**: Rename, FMOD major-version staleness check + mark-compatible
//!   action, and per-`.bank` enable/disable toggles with live conflict attribution.
//! - **Effective `sound/mod/` Map `SideSheet`**: Read-only consolidated list of every `.bank`
//!   deployed by the viewed playset and which sound pack currently wins it.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ControlSize, DialogCloseReason, DialogState, Divider, EmptyView, Scrollbar,
    SemanticTone, Sheet, SheetEdge, SheetMode, SheetPlacement, Switch, Text, TextField,
    TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{SoundViewItem, SoundsSlice};

use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::format_bytes;
use crate::theme::role_color;

/// Active Sound Detail session owned locally by `ManageView`.
#[derive(Debug, Clone)]
pub struct SoundDetailSession {
    /// Library ID of the inspected sound mod.
    pub sound_id: String,
    /// `true` while a rename, bank toggle, or mark-verified mutation is in flight.
    pub saving: bool,
}

/// Action callback taking no payload.
pub type SoundDetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback toggling a single `.bank` file (`bank_name`, `next_disabled`).
pub type SoundToggleBankFn = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;
/// Callback invoked when a sound sheet closes.
pub type SoundDetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callbacks wired from `ManageView` into the Sound Detail `SideSheet`.
#[derive(Clone)]
pub struct SoundDetailCallbacks {
    /// Persists the edited display name.
    pub on_rename: SoundDetailActionFn,
    /// Toggles a single `.bank` file's disabled state in the viewed playset.
    pub on_toggle_bank: SoundToggleBankFn,
    /// Marks the sound mod as verified compatible with the current War Thunder client version.
    pub on_mark_verified: SoundDetailActionFn,
    /// Reveals the managed sound folder in the OS file explorer.
    pub on_reveal: SoundDetailActionFn,
    /// Closes the sheet explicitly.
    pub on_close: SoundDetailActionFn,
    /// Invoked after the sheet finishes closing by any reason.
    pub on_closed: SoundDetailClosedFn,
}

/// Renders the floating detached Sound Detail `SideSheet`.
#[allow(clippy::too_many_arguments)]
pub fn render_sound_detail_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&SoundDetailSession>,
    sounds: &SoundsSlice,
    current_game_version: Option<&str>,
    is_read_only: bool,
    is_rename_locked: bool,
    rename_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SoundDetailCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    let item = session.and_then(|s| {
        sounds
            .items
            .iter()
            .find(|candidate| candidate.record.id == s.sound_id)
    });

    let body = if let (Some(sess), Some(item)) = (session, item) {
        render_sound_detail_body(
            sess,
            item,
            sounds,
            current_game_version,
            is_read_only,
            is_rename_locked,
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
                "sound-detail-reveal",
                rust_i18n::t!("manage.reveal_action").into_owned(),
            )
            .size(ControlSize::Small)
            .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
            .on_activate(move |window, cx| on_reveal(window, cx)),
        )
        .child(
            Button::text(
                "sound-detail-close",
                rust_i18n::t!("material.close").into_owned(),
            )
            .size(ControlSize::Small)
            .disabled(saving)
            .on_activate(move |window, cx| on_close(window, cx)),
        );

    Sheet::new(
        "wingman-sound-detail-sheet",
        sheet_state,
        rust_i18n::t!("manage.sound_detail.title").into_owned(),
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
fn render_sound_detail_body(
    sess: &SoundDetailSession,
    item: &SoundViewItem,
    sounds: &SoundsSlice,
    current_game_version: Option<&str>,
    is_read_only: bool,
    is_rename_locked: bool,
    rename_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &SoundDetailCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let rec = &item.record;
    let draft_name = rename_input.read(cx).value().trim().to_owned();
    let can_rename = !is_rename_locked
        && !sess.saving
        && !draft_name.is_empty()
        && draft_name != rec.display_name;
    let on_rename = Rc::clone(&callbacks.on_rename);

    let mod_names: HashMap<&str, &str> = sounds
        .items
        .iter()
        .map(|it| (it.record.id.as_str(), it.record.display_name.as_str()))
        .collect();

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
                                    "sound-detail-rename-input",
                                    rust_i18n::t!("manage.rename_label").into_owned(),
                                    rename_input,
                                )
                                .clearable(false),
                            ),
                        )
                        .child(
                            Button::tonal(
                                "sound-detail-rename-save",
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
                            &format_bytes(rec.byte_size),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        ))
                        .child(tonal_pill(
                            &rust_i18n::t!("import.files_count", count = rec.bank_files.len()),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        )),
                ),
        );

    // FMOD major-version staleness warning + Mark Compatible button
    if item.is_version_stale {
        let on_verify = Rc::clone(&callbacks.on_mark_verified);
        let verified_ver = rec.verified_game_version.as_deref().unwrap_or("—");
        let current_ver = current_game_version.unwrap_or("—");
        content = content
            .child(
                Banner::new(
                    "sound-detail-stale-banner",
                    rust_i18n::t!(
                        "manage.sound_detail.stale_banner",
                        verified = verified_ver,
                        current = current_ver
                    )
                    .into_owned(),
                )
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::HISTORY)),
            )
            .child(
                Button::tonal(
                    "sound-detail-verify-btn",
                    rust_i18n::t!("manage.sound_detail.mark_verified_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .disabled(sess.saving)
                .loading(sess.saving)
                .on_activate(move |window, cx| on_verify(window, cx)),
            );
    }

    // Per-`.bank` file controls with live conflict attribution
    let mut banks_col = div().w_full().flex().flex_col().gap(px(8.)).child(
        Text::title_small(rust_i18n::t!("manage.sound_detail.banks_title").into_owned())
            .color(ColorRole::OnSurface),
    );

    for bank in &rec.bank_files {
        let is_disabled = item
            .disabled_banks
            .iter()
            .any(|b| b.eq_ignore_ascii_case(bank));

        let winner_entry = sounds
            .effective_banks
            .iter()
            .find(|e| e.bank_name.eq_ignore_ascii_case(bank));

        let (status_label, status_bg, status_fg) = if is_disabled {
            (
                rust_i18n::t!("manage.sound_detail.bank_disabled").into_owned(),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
            )
        } else if !item.enabled {
            // Disabled sound packs do not participate in the active conflict graph and must never
            // claim to be overridden by an enabled pack.
            (
                rust_i18n::t!("manage.filter.disabled").into_owned(),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
            )
        } else if let Some(entry) = winner_entry {
            if entry.winner_mod_id == rec.id {
                (
                    rust_i18n::t!("manage.sound_detail.bank_active").into_owned(),
                    ColorRole::PrimaryContainer,
                    ColorRole::OnPrimaryContainer,
                )
            } else {
                let winner_name = mod_names
                    .get(entry.winner_mod_id.as_str())
                    .copied()
                    .unwrap_or(entry.winner_display_name.as_str());
                (
                    rust_i18n::t!("manage.sound_detail.bank_overridden", winner = winner_name)
                        .into_owned(),
                    ColorRole::TertiaryContainer,
                    ColorRole::OnTertiaryContainer,
                )
            }
        } else {
            (
                rust_i18n::t!("manage.filter.disabled").into_owned(),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
            )
        };

        let on_toggle = Rc::clone(&callbacks.on_toggle_bank);
        let bank_for_cb = bank.clone();
        let switch_disabled = is_read_only || sess.saving;

        banks_col = banks_col.child(
            div()
                .w_full()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(10.))
                .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            Text::label_medium(bank.clone())
                                .monospace(true)
                                .color(ColorRole::OnSurface)
                                .truncate_to_container(),
                        )
                        .child(div().flex().items_center().child(tonal_pill(
                            &status_label,
                            status_bg,
                            status_fg,
                            false,
                            window,
                            cx,
                        ))),
                )
                .child(
                    Switch::new(
                        SharedString::from(format!("sound-bank-switch-{bank}")),
                        bank.clone(),
                        !is_disabled,
                    )
                    .show_label(false)
                    .disabled(switch_disabled)
                    .on_change(move |checked, window, cx| {
                        if !switch_disabled {
                            on_toggle(bank_for_cb.clone(), !checked, window, cx);
                        }
                    }),
                ),
        );
    }

    content = content.child(Divider::horizontal()).child(banks_col);

    div()
        .relative()
        .size_full()
        .child(
            div()
                .id("sound-detail-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical("sound-detail-sheet-scrollbar", scroll))
}

/// Renders the read-only floating Effective `sound/mod/` Map `SideSheet`.
#[allow(clippy::too_many_arguments)]
pub fn render_effective_banks_sheet(
    sheet_state: &Entity<DialogState>,
    sounds: &SoundsSlice,
    scroll: &ScrollHandle,
    on_close: SoundDetailActionFn,
    window: &Window,
    cx: &App,
) -> Sheet {
    let mod_names: HashMap<&str, &str> = sounds
        .items
        .iter()
        .map(|it| (it.record.id.as_str(), it.record.display_name.as_str()))
        .collect();
    let conflict_counts: HashMap<String, usize> = sounds
        .conflicts
        .iter()
        .map(|c| (c.bank_name.to_ascii_lowercase(), c.overridden_mod_ids.len()))
        .collect();

    let body = if sounds.effective_banks.is_empty() {
        div()
            .w_full()
            .py(px(40.))
            .px(px(20.))
            .child(
                EmptyView::new(
                    "sound-effective-map-empty",
                    rust_i18n::t!("manage.sound_detail.effective_map_empty").into_owned(),
                )
                .icon(symbol_icon(Symbol::GRAPHIC_EQ)),
            )
            .into_any_element()
    } else {
        let mut entries: Vec<_> = sounds.effective_banks.iter().collect();
        entries.sort_by(|a, b| {
            a.bank_name
                .to_ascii_lowercase()
                .cmp(&b.bank_name.to_ascii_lowercase())
        });

        let mut col = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(20.))
            .py(px(12.));

        for entry in entries {
            let winner_name = mod_names
                .get(entry.winner_mod_id.as_str())
                .copied()
                .unwrap_or(entry.winner_display_name.as_str());
            let overridden_count = conflict_counts
                .get(&entry.bank_name.to_ascii_lowercase())
                .copied()
                .unwrap_or(0);

            col = col.child(
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        Text::label_medium(entry.bank_name.clone())
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(tonal_pill(
                                winner_name,
                                ColorRole::SecondaryContainer,
                                ColorRole::OnSecondaryContainer,
                                false,
                                window,
                                cx,
                            ))
                            .when(overridden_count > 0, |row| {
                                row.child(tonal_pill(
                                    &rust_i18n::t!(
                                        "manage.sound_detail.effective_map_conflict",
                                        count = overridden_count
                                    ),
                                    ColorRole::TertiaryContainer,
                                    ColorRole::OnTertiaryContainer,
                                    false,
                                    window,
                                    cx,
                                ))
                            }),
                    ),
            );
        }

        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("sound-effective-sheet-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .child(col),
            )
            .child(Scrollbar::vertical(
                "sound-effective-sheet-scrollbar",
                scroll,
            ))
            .into_any_element()
    };

    let footer = div().w_full().flex().justify_end().child(
        Button::text(
            "sound-effective-close",
            rust_i18n::t!("material.close").into_owned(),
        )
        .size(ControlSize::Small)
        .on_activate(move |window, cx| on_close(window, cx)),
    );

    Sheet::new(
        "wingman-sound-effective-sheet",
        sheet_state,
        rust_i18n::t!("manage.sound_detail.effective_map_title").into_owned(),
        body,
    )
    .edge(SheetEdge::End)
    .mode(SheetMode::Modal)
    .placement(SheetPlacement::Docked)
    .extent(px(450.))
    .max_width(px(480.))
    .show_close(true)
    .footer(footer)
}
