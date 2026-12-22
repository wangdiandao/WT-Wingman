//! Floating Material 3 Sound Detail & Effective `sound/mod/` Map `SideSheet`s
//! (`SheetEdge::End`, `SheetMode::Modal`, `SheetPlacement::Docked`) scoped to
//! [`crate::features::manage::ManageView`].
//!
//! - **Sound Detail `SideSheet`**: Shared navigation/favorite/enable bar, adaptive cover preview,
//!   rename, FMOD major-version staleness check + mark-compatible action, `.bank` files grouped by
//!   real [`SoundDomainTag`] with per-domain toggle-all switches and per-`.bank` switches with live
//!   conflict attribution, plus custom tags & optional source URL.
//! - **Effective `sound/mod/` Map `SideSheet`**: Read-only consolidated list of every `.bank`
//!   deployed by the viewed playset and which sound pack currently wins it.

use std::collections::{BTreeMap, HashMap};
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
use wingman_core::{
    BankPairMismatchKind, SoundDomainTag, SoundViewItem, SoundsSlice, classify_bank_domain,
};

use crate::components::detail_meta::{
    DetailMetaCallbacks, DetailMetaState, localized_sound_domain_name, render_detail_footer,
    render_detail_header_bar, render_detail_preview_pane, render_detail_tags_and_source,
};
use crate::components::{DETAIL_RENAME_ROW_HEIGHT_PX, tonal_pill};
use crate::icons::symbol_icon;
use crate::store::format_bytes;
use crate::theme::role_color;

/// Active Sound Detail session owned locally by `ManageView`.
#[derive(Debug, Clone)]
pub struct SoundDetailSession {
    /// Library ID of the inspected sound mod.
    pub sound_id: String,
    /// `true` while a rename mutation is in flight.
    pub renaming: bool,
    /// `true` while a mark-verified mutation is in flight.
    pub saving: bool,
    /// Optimistic per-`.bank` disabled overrides (`bank_lower -> (disabled, op_gen)`) applied
    /// immediately on click so `.bank` and domain switches animate smoothly without flickering or
    /// greying out while the background playset mutation completes.
    pub pending_bank_disabled: HashMap<String, (bool, u64)>,
    /// Monotonic counter tagging each optimistic `.bank`/domain toggle so stale background
    /// completions never overwrite a newer click on the same `.bank`.
    pub bank_op_gen: u64,
}

/// Action callback taking no payload.
pub type SoundDetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback toggling a single `.bank` file (`bank_name`, `next_disabled`).
pub type SoundToggleBankFn = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;
/// Callback toggling an entire [`SoundDomainTag`] group (`domain`, `next_disabled`).
pub type SoundToggleDomainFn = Rc<dyn Fn(SoundDomainTag, bool, &mut Window, &mut App)>;
/// Callback invoked when a sound sheet closes.
pub type SoundDetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callbacks wired from `ManageView` into the Sound Detail `SideSheet`.
#[derive(Clone)]
pub struct SoundDetailCallbacks {
    /// Shared metadata, navigation, preview, tags, and source URL callbacks.
    pub meta: DetailMetaCallbacks,
    /// Persists the edited display name.
    pub on_rename: SoundDetailActionFn,
    /// Toggles a single `.bank` file's disabled state in the viewed playset.
    pub on_toggle_bank: SoundToggleBankFn,
    /// Batch toggles all `.bank` files belonging to a [`SoundDomainTag`] in the viewed playset.
    pub on_toggle_domain: SoundToggleDomainFn,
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
    meta: Option<&DetailMetaState>,
    sounds: &SoundsSlice,
    current_game_version: Option<&str>,
    is_read_only: bool,
    is_rename_locked: bool,
    rename_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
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

    let body = if let (Some(sess), Some(item), Some(meta_state)) = (session, item, meta) {
        render_sound_detail_body(
            sess,
            item,
            meta_state,
            sounds,
            current_game_version,
            is_read_only,
            is_rename_locked,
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
        "sound-detail",
        meta.and_then(|m| m.source_url.as_deref()),
        saving,
        on_reveal,
        on_open_url,
        on_close,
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
    .extent(px(432.))
    .max_width(px(448.))
    .show_close(true)
    .footer(footer)
    .on_closed(move |reason, window, cx| on_closed(reason, window, cx))
}

#[allow(clippy::too_many_arguments)]
fn render_sound_detail_body(
    sess: &SoundDetailSession,
    item: &SoundViewItem,
    meta: &DetailMetaState,
    sounds: &SoundsSlice,
    current_game_version: Option<&str>,
    is_read_only: bool,
    is_rename_locked: bool,
    rename_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &SoundDetailCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let rec = &item.record;
    let draft_name = rename_input.read(cx).value().trim().to_owned();
    let can_rename = !is_rename_locked
        && !sess.renaming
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
        .py(px(8.))
        .child(render_detail_header_bar(
            "sound-detail",
            meta,
            &callbacks.meta,
            window,
            cx,
        ))
        .child(render_detail_preview_pane(
            "sound-detail-preview",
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
                                    "sound-detail-rename-input",
                                    rust_i18n::t!("manage.rename_label").into_owned(),
                                    rename_input,
                                )
                                .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                                .clearable(false),
                            ),
                        )
                        .child(
                            Button::tonal(
                                "sound-detail-rename-save",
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
                            &format_bytes(rec.byte_size),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        ))
                        .children(item.locales.iter().map(|loc| {
                            tonal_pill(
                                &loc.to_ascii_uppercase(),
                                ColorRole::SecondaryContainer,
                                ColorRole::OnSecondaryContainer,
                                true,
                                window,
                                cx,
                            )
                        })),
                ),
        );

    // FMOD binary format incompatibility warning (only when incompatible with game masterbank)
    if item.fmod_incompatible {
        let mod_ver = item
            .fmod_format_version
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| "—".to_owned());
        let game_ver = sounds
            .game_fmod_version
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| "—".to_owned());
        content = content.child(
            Banner::new(
                "sound-detail-fmod-incompat-banner",
                rust_i18n::t!(
                    "manage.sound_detail.fmod_incompatible_banner",
                    mod_ver = mod_ver,
                    game_ver = game_ver
                )
                .into_owned(),
            )
            .tone(SemanticTone::Danger)
            .icon(symbol_icon(Symbol::ERROR)),
        );
    }

    // High-risk masterbank replacement warning
    if item.has_masterbank {
        content = content.child(
            Banner::new(
                "sound-detail-masterbank-banner",
                rust_i18n::t!("manage.sound_detail.masterbank_banner").into_owned(),
            )
            .tone(SemanticTone::Warning)
            .icon(symbol_icon(Symbol::WARNING)),
        );
    }

    // `.bank` / `.assets.bank` pair mismatch warnings affecting this sound mod
    let affecting_mismatches: Vec<_> = sounds
        .pair_mismatches
        .iter()
        .filter(|m| {
            m.bank_mod_id.as_deref() == Some(rec.id.as_str())
                || m.assets_mod_id.as_deref() == Some(rec.id.as_str())
        })
        .collect();
    if !affecting_mismatches.is_empty() {
        let mut mismatch_list = div().w_full().flex().flex_col().gap(px(6.));
        for m in &affecting_mismatches {
            let detail = match m.kind {
                BankPairMismatchKind::SplitAcrossMods => {
                    let other_name = if m.bank_mod_id.as_deref() == Some(rec.id.as_str()) {
                        m.assets_mod_id
                            .as_deref()
                            .and_then(|id| mod_names.get(id).copied())
                            .or(m.assets_mod_display_name.as_deref())
                            .unwrap_or("—")
                    } else {
                        m.bank_mod_id
                            .as_deref()
                            .and_then(|id| mod_names.get(id).copied())
                            .or(m.bank_mod_display_name.as_deref())
                            .unwrap_or("—")
                    };
                    rust_i18n::t!(
                        "manage.sound_detail.pair_mismatch_split",
                        other = other_name
                    )
                    .into_owned()
                }
                BankPairMismatchKind::PartnerDisabledInSameMod => {
                    rust_i18n::t!("manage.sound_detail.pair_mismatch_disabled").into_owned()
                }
            };
            mismatch_list = mismatch_list.child(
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
                        Text::label_medium(format!("{} / {}", m.bank_name, m.assets_bank_name))
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(Text::label_medium(detail).color(ColorRole::Error)),
            );
        }
        content = content
            .child(
                Banner::new(
                    "sound-detail-pair-mismatch-banner",
                    rust_i18n::t!(
                        "manage.sound_detail.pair_mismatch_banner",
                        count = affecting_mismatches.len()
                    )
                    .into_owned(),
                )
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::WARNING)),
            )
            .child(mismatch_list);
    }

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

    // `.bank` files grouped by real SoundDomainTag with per-domain toggle-all switches
    let mut grouped: BTreeMap<SoundDomainTag, Vec<&String>> = BTreeMap::new();
    for bank in &rec.bank_files {
        let domain = classify_bank_domain(bank);
        grouped.entry(domain).or_default().push(bank);
    }

    let mut banks_col = div().w_full().flex().flex_col().gap(px(10.)).child(
        Text::title_small(rust_i18n::t!("manage.sound_detail.banks_title").into_owned())
            .color(ColorRole::OnSurface),
    );

    let switch_disabled = is_read_only;
    let effective_bank_disabled = |bank: &str| -> bool {
        if let Some(&(pending, _)) = sess.pending_bank_disabled.get(&bank.to_ascii_lowercase()) {
            pending
        } else {
            item.disabled_banks
                .iter()
                .any(|b| b.eq_ignore_ascii_case(bank))
        }
    };

    for (group_idx, (domain, banks)) in grouped.into_iter().enumerate() {
        let domain_label = localized_sound_domain_name(&domain);
        let all_disabled = banks.iter().all(|bank| effective_bank_disabled(bank));
        let domain_enabled = !all_disabled;
        let on_toggle_domain = Rc::clone(&callbacks.on_toggle_domain);
        let domain_for_cb = domain.clone();

        let mut group_container = div().w_full().flex().flex_col().gap(px(6.)).child(
            div()
                .w_full()
                .px(px(12.))
                .py(px(7.))
                .rounded(px(10.))
                .bg(role_color(ColorRole::SurfaceContainer, window, cx))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .min_w_0()
                        .child(Text::label_large(domain_label.clone()).color(ColorRole::OnSurface))
                        .child(tonal_pill(
                            &banks.len().to_string(),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        )),
                )
                .child(
                    Switch::new(
                        SharedString::from(format!("sound-domain-switch-{group_idx}")),
                        domain_label,
                        domain_enabled,
                    )
                    .show_label(false)
                    .disabled(switch_disabled)
                    .on_change(move |checked, window, cx| {
                        if !switch_disabled {
                            on_toggle_domain(domain_for_cb.clone(), !checked, window, cx);
                        }
                    }),
                ),
        );

        for bank in banks {
            let is_disabled = effective_bank_disabled(bank);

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
                // Disabled sound packs do not participate in the active conflict graph and must
                // never claim to be overridden by an enabled pack.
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

            group_container = group_container.child(
                div()
                    .w_full()
                    .pl(px(14.))
                    .pr(px(12.))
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

        banks_col = banks_col.child(group_container);
    }

    content =
        content
            .child(Divider::horizontal())
            .child(banks_col)
            .child(render_detail_tags_and_source(
                "sound-detail",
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

        let mut col = div().w_full().flex().flex_col().gap(px(8.)).py(px(8.));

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
    .extent(px(432.))
    .max_width(px(448.))
    .show_close(true)
    .footer(footer)
}
