//! Shared Material 3 Expressive detail sheet sub-blocks reused across all 5 resource detail
//! `SideSheet`s (Skins, Sounds, Sights, Hangars, Missions):
//! - Compact header action bar: Prev/Next item cycling + position counter, favorite star toggle,
//!   and inline enable/disable toggle (`Switch`, or radio indicator for Hangars).
//! - Adaptive preview pane wrapper (`render_detail_preview_pane`).
//! - Custom tags & optional source URL section (strictly zero fake data).
//! - Shared detail sheet footer with Reveal in Explorer, optional Open source URL, and Close.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::theme::ColorRole;
use gpui_material::{
    Button, ControlSize, Divider, IconButton, Switch, Text, TextField, TextFieldState, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::SoundDomainTag;

use crate::components::preview_pane::{
    PreviewPaneCallbacks, PreviewPaneLabels, PreviewPaneProps, PreviewSource, render_preview_pane,
};
use crate::components::sight_canvas::SightCanvasLabels;
use crate::components::tonal_pill;
use crate::icons::{symbol_icon, symbol_icon_filled};
use crate::theme::{role_color, warning_dot_color};

/// Compact height (`36px`) shared by inline tag and source URL inputs inside detail sheets.
const DETAIL_INLINE_INPUT_HEIGHT_PX: f32 = 36.0;

/// Action callback taking no payload.
pub type DetailMetaActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Action callback taking a boolean payload (e.g. inline enable toggle).
pub type DetailMetaBoolFn = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Action callback taking a string payload (e.g. tag name or URL).
pub type DetailMetaStringFn = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Builds localized labels for [`render_preview_pane`] and [`crate::components::preview_pane::render_preview_lightbox`].
pub fn localized_preview_labels() -> PreviewPaneLabels {
    PreviewPaneLabels {
        add_cover: rust_i18n::t!("detail_ux.preview_add_cover")
            .into_owned()
            .into(),
        replace_cover: rust_i18n::t!("detail_ux.preview_replace_cover")
            .into_owned()
            .into(),
        paste_cover: rust_i18n::t!("detail_ux.preview_paste_cover")
            .into_owned()
            .into(),
        paste_tooltip: rust_i18n::t!("detail_ux.preview_paste_tooltip")
            .into_owned()
            .into(),
        generate_dds: rust_i18n::t!("detail_ux.preview_generate_dds")
            .into_owned()
            .into(),
        clear_cover: rust_i18n::t!("detail_ux.preview_clear_cover")
            .into_owned()
            .into(),
        open_lightbox: rust_i18n::t!("detail_ux.preview_open_lightbox")
            .into_owned()
            .into(),
        close_lightbox: rust_i18n::t!("detail_ux.preview_close_lightbox")
            .into_owned()
            .into(),
        busy: rust_i18n::t!("detail_ux.preview_busy").into_owned().into(),
    }
}

/// Builds localized labels for [`crate::components::sight_canvas::render_sight_canvas`] and
/// [`crate::components::sight_canvas::render_sight_lightbox`].
pub fn localized_sight_canvas_labels() -> SightCanvasLabels {
    SightCanvasLabels {
        switch_to_night: rust_i18n::t!("detail_ux.sight_canvas_night")
            .into_owned()
            .into(),
        switch_to_day: rust_i18n::t!("detail_ux.sight_canvas_day")
            .into_owned()
            .into(),
        toggle_illumination: rust_i18n::t!("detail_ux.sight_canvas_illum")
            .into_owned()
            .into(),
        prev_blk: rust_i18n::t!("detail_ux.sight_canvas_prev_blk")
            .into_owned()
            .into(),
        next_blk: rust_i18n::t!("detail_ux.sight_canvas_next_blk")
            .into_owned()
            .into(),
        open_lightbox: rust_i18n::t!("detail_ux.sight_canvas_open_lightbox")
            .into_owned()
            .into(),
        close_lightbox: rust_i18n::t!("detail_ux.sight_canvas_close_lightbox")
            .into_owned()
            .into(),
        loading: rust_i18n::t!("detail_ux.sight_canvas_loading")
            .into_owned()
            .into(),
    }
}

/// Returns the localized display label for a [`SoundDomainTag`].
pub fn localized_sound_domain_name(domain: &SoundDomainTag) -> String {
    match domain {
        SoundDomainTag::Crew => rust_i18n::t!("detail_ux.sound_domain_crew").into_owned(),
        SoundDomainTag::Radio => rust_i18n::t!("detail_ux.sound_domain_radio").into_owned(),
        SoundDomainTag::Vws => rust_i18n::t!("detail_ux.sound_domain_vws").into_owned(),
        SoundDomainTag::Weapons => rust_i18n::t!("detail_ux.sound_domain_weapons").into_owned(),
        SoundDomainTag::Engines => rust_i18n::t!("detail_ux.sound_domain_engines").into_owned(),
        SoundDomainTag::Effects => rust_i18n::t!("detail_ux.sound_domain_effects").into_owned(),
        SoundDomainTag::Ui => rust_i18n::t!("detail_ux.sound_domain_ui").into_owned(),
        SoundDomainTag::Music => rust_i18n::t!("detail_ux.sound_domain_music").into_owned(),
        SoundDomainTag::Ambient => rust_i18n::t!("detail_ux.sound_domain_ambient").into_owned(),
        SoundDomainTag::Other(label) => {
            let trimmed = label.trim();
            if trimmed.is_empty() {
                rust_i18n::t!("detail_ux.sound_domain_other").into_owned()
            } else {
                trimmed.to_owned()
            }
        }
    }
}

/// Shared metadata and navigation projection passed into all 5 resource detail `SideSheet`s.
#[derive(Debug, Clone)]
pub struct DetailMetaState {
    /// 0-based position of this item inside the currently filtered list (`None` if not in list).
    pub position: Option<(usize, usize)>,
    /// Whether this mod is enabled in the currently viewed playset.
    pub enabled: bool,
    /// `true` for mutually exclusive Hangars (renders radio indicator instead of `Switch`).
    pub is_hangar: bool,
    /// User-toggled favorite star state.
    pub favorite: bool,
    /// User-defined custom tags.
    pub tags: Vec<String>,
    /// Optional external source URL (`http://` or `https://`).
    pub source_url: Option<String>,
    /// `true` while the inline source URL editor is open.
    pub source_url_editing: bool,
    /// Absolute path to the main preview image on disk under `<data_root>/previews/`, if present.
    pub preview_path: Option<PathBuf>,
    /// Optional `[width, height]` dimensions of the preview image.
    pub preview_dimensions: Option<[u32; 2]>,
    /// `true` while a preview mutation is running in the background.
    pub preview_busy: bool,
    /// `true` while a favorite / tags / source URL mutation is running in the background.
    pub meta_busy: bool,
    /// `true` when viewing Vanilla or a running active playset (disables enable/disable toggle).
    pub is_read_only: bool,
    /// `true` when metadata / preview editing is locked.
    pub is_locked: bool,
}

/// Callbacks wired from `ManageView` into the shared detail metadata blocks.
#[derive(Clone)]
pub struct DetailMetaCallbacks {
    /// Steps to the previous item in the filtered list.
    pub on_prev: DetailMetaActionFn,
    /// Steps to the next item in the filtered list.
    pub on_next: DetailMetaActionFn,
    /// Toggles the item's favorite star.
    pub on_toggle_favorite: DetailMetaActionFn,
    /// Toggles the item's enabled state in the viewed playset.
    pub on_toggle_enabled: DetailMetaBoolFn,
    /// Adds the tag currently typed in the inline tag input.
    pub on_add_tag: DetailMetaActionFn,
    /// Removes an existing tag by value.
    pub on_remove_tag: DetailMetaStringFn,
    /// Opens the inline source URL editor prefilled with the current URL.
    pub on_start_edit_url: DetailMetaActionFn,
    /// Cancels editing the inline source URL.
    pub on_cancel_edit_url: DetailMetaActionFn,
    /// Saves the inline source URL input.
    pub on_save_url: DetailMetaActionFn,
    /// Clears the saved source URL.
    pub on_clear_url: DetailMetaActionFn,
    /// Opens the source URL in the OS browser.
    pub on_open_url: DetailMetaStringFn,
    /// Preview pane interaction callbacks (pick file, paste, drop, DDS fallback, clear, lightbox).
    pub preview: PreviewPaneCallbacks,
}

/// Renders the compact top header action bar shared across all 5 resource detail `SideSheet`s:
/// Prev/Next item cycling with `X / Y` position counter, favorite star toggle, and inline
/// enable/disable toggle (`Switch` or Hangar radio indicator).
pub fn render_detail_header_bar(
    id_prefix: &str,
    meta: &DetailMetaState,
    callbacks: &DetailMetaCallbacks,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let (has_prev, has_next, counter_text) = match meta.position {
        Some((idx, total)) if total > 0 => (
            idx > 0,
            idx + 1 < total,
            Some(format!("{} / {total}", idx + 1)),
        ),
        _ => (false, false, None),
    };

    let on_prev = Rc::clone(&callbacks.on_prev);
    let on_next = Rc::clone(&callbacks.on_next);
    let on_fav = Rc::clone(&callbacks.on_toggle_favorite);
    let on_toggle_enabled = Rc::clone(&callbacks.on_toggle_enabled);

    let prev_tip = rust_i18n::t!("detail_ux.prev_item").into_owned();
    let next_tip = rust_i18n::t!("detail_ux.next_item").into_owned();
    let fav_tip = if meta.favorite {
        rust_i18n::t!("detail_ux.favorite_remove").into_owned()
    } else {
        rust_i18n::t!("detail_ux.favorite_add").into_owned()
    };

    let star_color = warning_dot_color(window, cx);
    let star_icon = if meta.favorite {
        symbol_icon_filled(Symbol::STAR).color_override(star_color)
    } else {
        symbol_icon(Symbol::STAR)
    };

    let toggle_disabled = meta.is_read_only;
    let enabled = meta.enabled;
    let toggle_control: AnyElement = if meta.is_hangar {
        let primary = role_color(ColorRole::Primary, window, cx);
        let outline = role_color(ColorRole::Outline, window, cx);
        let ring_color = if enabled { primary } else { outline };
        gpui_base::Button::new(SharedString::from(format!("{id_prefix}-enable-toggle")))
            .role(Role::Button)
            .accessibility_label(rust_i18n::t!("detail_ux.toggle_enable").into_owned())
            .aria_selected(enabled)
            .disabled(toggle_disabled)
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(!toggle_disabled, |btn| btn.cursor_pointer())
            .when(toggle_disabled, |btn| btn.opacity(0.38))
            .on_click(move |_, window, cx| {
                if !toggle_disabled {
                    on_toggle_enabled(!enabled, window, cx);
                }
            })
            .child(
                div()
                    .size(px(20.))
                    .rounded_full()
                    .border_2()
                    .border_color(ring_color)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(enabled, |ring| {
                        ring.child(div().size(px(10.)).rounded_full().bg(primary))
                    }),
            )
            .into_any_element()
    } else {
        Switch::new(
            SharedString::from(format!("{id_prefix}-enable-toggle")),
            rust_i18n::t!("detail_ux.toggle_enable").into_owned(),
            enabled,
        )
        .show_label(false)
        .disabled(toggle_disabled)
        .on_change(move |checked, window, cx| {
            if !toggle_disabled {
                on_toggle_enabled(checked, window, cx);
            }
        })
        .into_any_element()
    };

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
                .gap(px(4.))
                .child(Tooltip::plain(
                    SharedString::from(format!("{id_prefix}-prev-tip")),
                    IconButton::standard(
                        SharedString::from(format!("{id_prefix}-prev")),
                        prev_tip.clone(),
                        symbol_icon(Symbol::CHEVRON_LEFT),
                    )
                    .size(ControlSize::ExtraSmall)
                    .disabled(!has_prev)
                    .on_activate(move |window, cx| on_prev(window, cx)),
                    prev_tip,
                ))
                .when_some(counter_text, |row, text| {
                    row.child(
                        div().px(px(4.)).child(
                            Text::label_medium(text)
                                .id(SharedString::from(format!("{id_prefix}-nav-counter")))
                                .monospace(true)
                                .color(ColorRole::OnSurfaceVariant),
                        ),
                    )
                })
                .child(Tooltip::plain(
                    SharedString::from(format!("{id_prefix}-next-tip")),
                    IconButton::standard(
                        SharedString::from(format!("{id_prefix}-next")),
                        next_tip.clone(),
                        symbol_icon(Symbol::CHEVRON_RIGHT),
                    )
                    .size(ControlSize::ExtraSmall)
                    .disabled(!has_next)
                    .on_activate(move |window, cx| on_next(window, cx)),
                    next_tip,
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(Tooltip::plain(
                    SharedString::from(format!("{id_prefix}-fav-tip")),
                    IconButton::standard(
                        SharedString::from(format!("{id_prefix}-fav")),
                        fav_tip.clone(),
                        star_icon,
                    )
                    .size(ControlSize::ExtraSmall)
                    .disabled(meta.meta_busy)
                    .on_activate(move |window, cx| on_fav(window, cx)),
                    fav_tip,
                ))
                .child(toggle_control),
        )
        .into_any_element()
}

/// Renders the adaptive preview image pane wired to `meta` and `callbacks.preview`.
pub fn render_detail_preview_pane(
    id_prefix: &str,
    meta: &DetailMetaState,
    show_dds_fallback_action: bool,
    callbacks: &DetailMetaCallbacks,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let mut props = PreviewPaneProps::new(
        id_prefix.to_owned(),
        meta.preview_path.clone().map(PreviewSource::Path),
    );
    props.dimensions = meta.preview_dimensions;
    props.is_locked = meta.is_locked;
    props.busy = meta.preview_busy;
    props.show_dds_fallback_action = show_dds_fallback_action;
    props.allow_edit = true;
    props.labels = localized_preview_labels();

    render_preview_pane(&props, callbacks.preview.clone(), window, cx)
}

/// Renders the custom tags & optional source URL section at the bottom of detail `SideSheet`s.
///
/// Strictly zero fake data: when no tags or source URL exist, keeps the footprint minimal (a compact
/// tag input row and an unobtrusive `+ Source URL` toggle when unlocked).
pub fn render_detail_tags_and_source(
    id_prefix: &str,
    meta: &DetailMetaState,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    callbacks: &DetailMetaCallbacks,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let draft_tag = tag_input.read(cx).value().trim().to_owned();
    let can_add_tag = !meta.is_locked && !meta.meta_busy && !draft_tag.is_empty();
    let on_add_tag = Rc::clone(&callbacks.on_add_tag);

    let pill_bg = role_color(ColorRole::SecondaryContainer, window, cx);
    let pill_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
    let pill_hover_bg = role_color(ColorRole::ErrorContainer, window, cx);
    let pill_hover_fg = role_color(ColorRole::OnErrorContainer, window, cx);

    let mut section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(Divider::horizontal());

    // Tags block
    if !meta.tags.is_empty() || !meta.is_locked {
        let mut tags_block = div().w_full().flex().flex_col().gap(px(8.)).child(
            Text::title_small(rust_i18n::t!("detail_ux.tags_title").into_owned())
                .color(ColorRole::OnSurface),
        );

        if !meta.tags.is_empty() {
            let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
            for (idx, tag) in meta.tags.iter().enumerate() {
                if meta.is_locked {
                    pills = pills.child(tonal_pill(
                        tag,
                        ColorRole::SecondaryContainer,
                        ColorRole::OnSecondaryContainer,
                        false,
                        window,
                        cx,
                    ));
                } else {
                    let on_remove = Rc::clone(&callbacks.on_remove_tag);
                    let tag_val = tag.clone();
                    let a11y = rust_i18n::t!("detail_ux.tag_remove_label", tag = tag.as_str())
                        .into_owned();
                    let disabled = meta.meta_busy;
                    pills = pills.child(
                        gpui_base::Button::new(SharedString::from(format!(
                            "{id_prefix}-tag-pill-{idx}"
                        )))
                        .role(Role::Button)
                        .accessibility_label(a11y)
                        .disabled(disabled)
                        .px(px(10.))
                        .py(px(4.))
                        .rounded_full()
                        .bg(pill_bg)
                        .text_color(pill_fg)
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .flex_shrink_0()
                        .when(!disabled, |b| {
                            b.cursor_pointer()
                                .hover(move |s| s.bg(pill_hover_bg).text_color(pill_hover_fg))
                                .on_click(move |_, window, cx| {
                                    on_remove(tag_val.clone(), window, cx);
                                })
                        })
                        .child(Text::label_medium(tag.clone()).color_override(pill_fg))
                        .child(
                            symbol_icon(Symbol::CLOSE)
                                .size(px(14.))
                                .color_override(pill_fg),
                        ),
                    );
                }
            }
            tags_block = tags_block.child(pills);
        }

        if !meta.is_locked {
            tags_block = tags_block.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            TextField::outlined(
                                SharedString::from(format!("{id_prefix}-tag-input")),
                                rust_i18n::t!("detail_ux.tags_title").into_owned(),
                                tag_input,
                            )
                            .show_label(false)
                            .placeholder(rust_i18n::t!("detail_ux.tag_placeholder").into_owned())
                            .min_height(px(DETAIL_INLINE_INPUT_HEIGHT_PX))
                            .clearable(false),
                        ),
                    )
                    .child(
                        Button::tonal(
                            SharedString::from(format!("{id_prefix}-tag-add")),
                            rust_i18n::t!("detail_ux.tag_add_btn").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .height(px(DETAIL_INLINE_INPUT_HEIGHT_PX))
                        .disabled(!can_add_tag)
                        .on_activate(move |window, cx| on_add_tag(window, cx)),
                    ),
            );
        }

        section = section.child(tags_block);
    }

    // Optional Source URL row
    if meta.source_url_editing && !meta.is_locked {
        let on_save = Rc::clone(&callbacks.on_save_url);
        let on_cancel = Rc::clone(&callbacks.on_cancel_edit_url);
        let cancel_tip = rust_i18n::t!("material.cancel").into_owned();
        section = section.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div().flex_1().min_w_0().child(
                        TextField::outlined(
                            SharedString::from(format!("{id_prefix}-url-input")),
                            rust_i18n::t!("detail_ux.source_url_add").into_owned(),
                            url_input,
                        )
                        .show_label(false)
                        .placeholder(rust_i18n::t!("detail_ux.source_url_placeholder").into_owned())
                        .min_height(px(DETAIL_INLINE_INPUT_HEIGHT_PX))
                        .clearable(false),
                    ),
                )
                .child(
                    Button::tonal(
                        SharedString::from(format!("{id_prefix}-url-save")),
                        rust_i18n::t!("detail_ux.source_url_save").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .height(px(DETAIL_INLINE_INPUT_HEIGHT_PX))
                    .disabled(meta.meta_busy)
                    .on_activate(move |window, cx| on_save(window, cx)),
                )
                .child(Tooltip::plain(
                    SharedString::from(format!("{id_prefix}-url-cancel-tip")),
                    IconButton::standard(
                        SharedString::from(format!("{id_prefix}-url-cancel")),
                        cancel_tip.clone(),
                        symbol_icon(Symbol::CLOSE),
                    )
                    .size(ControlSize::ExtraSmall)
                    .on_activate(move |window, cx| on_cancel(window, cx)),
                    cancel_tip,
                )),
        );
    } else if let Some(url) = meta.source_url.as_ref() {
        let on_open = Rc::clone(&callbacks.on_open_url);
        let on_edit = Rc::clone(&callbacks.on_start_edit_url);
        let on_clear = Rc::clone(&callbacks.on_clear_url);
        let url_for_open = url.clone();
        let display_url = compact_url_display(url);
        let edit_tip = rust_i18n::t!("detail_ux.source_url_edit").into_owned();
        let clear_tip = rust_i18n::t!("detail_ux.source_url_clear").into_owned();
        let open_tip = rust_i18n::t!("detail_ux.source_url_open").into_owned();
        let primary_fg = role_color(ColorRole::Primary, window, cx);

        section = section.child(
            div()
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(10.))
                .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    gpui_base::Button::new(SharedString::from(format!("{id_prefix}-url-link")))
                        .role(Role::Link)
                        .accessibility_label(open_tip)
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .on_click(move |_, window, cx| on_open(url_for_open.clone(), window, cx))
                        .child(
                            symbol_icon(Symbol::LINK)
                                .size(px(16.))
                                .color_override(primary_fg),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Text::label_medium(display_url)
                                    .color(ColorRole::Primary)
                                    .truncate_to_container(),
                            ),
                        ),
                )
                .when(!meta.is_locked, |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .flex_shrink_0()
                            .child(Tooltip::plain(
                                SharedString::from(format!("{id_prefix}-url-edit-tip")),
                                IconButton::standard(
                                    SharedString::from(format!("{id_prefix}-url-edit")),
                                    edit_tip.clone(),
                                    symbol_icon(Symbol::EDIT),
                                )
                                .size(ControlSize::ExtraSmall)
                                .disabled(meta.meta_busy)
                                .on_activate(move |window, cx| on_edit(window, cx)),
                                edit_tip,
                            ))
                            .child(Tooltip::plain(
                                SharedString::from(format!("{id_prefix}-url-clear-tip")),
                                IconButton::standard(
                                    SharedString::from(format!("{id_prefix}-url-clear")),
                                    clear_tip.clone(),
                                    symbol_icon(Symbol::DELETE),
                                )
                                .size(ControlSize::ExtraSmall)
                                .disabled(meta.meta_busy)
                                .on_activate(move |window, cx| on_clear(window, cx)),
                                clear_tip,
                            )),
                    )
                }),
        );
    } else if !meta.is_locked {
        let on_edit = Rc::clone(&callbacks.on_start_edit_url);
        section = section.child(
            div().w_full().flex().items_center().child(
                Button::text(
                    SharedString::from(format!("{id_prefix}-url-add-toggle")),
                    rust_i18n::t!("detail_ux.source_url_add").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .leading_icon(symbol_icon(Symbol::LINK))
                .disabled(meta.meta_busy)
                .on_activate(move |window, cx| on_edit(window, cx)),
            ),
        );
    }

    section.into_any_element()
}

/// Renders the shared detail `SideSheet` footer with Reveal in Explorer, optional Open source URL
/// button (when `source_url` is `Some`), and Close.
pub fn render_detail_footer(
    id_prefix: &str,
    source_url: Option<&str>,
    saving: bool,
    on_reveal: DetailMetaActionFn,
    on_open_url: DetailMetaStringFn,
    on_close: DetailMetaActionFn,
) -> AnyElement {
    let url_owned = source_url.map(str::to_owned);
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
                .gap(px(4.))
                .child(
                    Button::text(
                        SharedString::from(format!("{id_prefix}-reveal")),
                        rust_i18n::t!("manage.reveal_action").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
                    .on_activate(move |window, cx| on_reveal(window, cx)),
                )
                .when_some(url_owned, |row, url| {
                    row.child(
                        Button::text(
                            SharedString::from(format!("{id_prefix}-open-source")),
                            rust_i18n::t!("detail_ux.source_url_open").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .leading_icon(symbol_icon(Symbol::OPEN_IN_NEW))
                        .on_activate(move |window, cx| on_open_url(url.clone(), window, cx)),
                    )
                }),
        )
        .child(
            Button::text(
                SharedString::from(format!("{id_prefix}-close")),
                rust_i18n::t!("material.close").into_owned(),
            )
            .size(ControlSize::Small)
            .disabled(saving)
            .on_activate(move |window, cx| on_close(window, cx)),
        )
        .into_any_element()
}

/// Renders a sleek `34px`-tall left-aligned fit-content two-option segmented pill switcher
/// (`h(px(28.))` buttons inside a `p(px(3.))` `SurfaceContainerHigh` track — uniform `3px` padding
/// on all 4 sides with zero wasted vertical touch-target margin).
#[allow(clippy::too_many_arguments)]
pub fn render_compact_mode_switcher(
    group_id: impl Into<SharedString>,
    left_id: impl Into<SharedString>,
    left_label: impl Into<SharedString>,
    right_id: impl Into<SharedString>,
    right_label: impl Into<SharedString>,
    right_selected: bool,
    on_select_left: DetailMetaActionFn,
    on_select_right: DetailMetaActionFn,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let track_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);
    let active_bg = role_color(ColorRole::Primary, window, cx);
    let hover_bg = role_color(ColorRole::OnSurface, window, cx).opacity(0.08);

    let make_tab =
        |id: SharedString, label: SharedString, selected: bool, on_select: DetailMetaActionFn| {
            let mut btn = gpui_base::Button::new(id)
                .role(Role::Tab)
                .aria_selected(selected)
                .accessibility_label(label.clone())
                .h(px(28.))
                .px(px(12.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(move |_, window, cx| on_select(window, cx));
            btn = if selected {
                btn.bg(active_bg)
                    .child(Text::label_medium(label).color(ColorRole::OnPrimary))
            } else {
                btn.hover(move |s| s.bg(hover_bg))
                    .child(Text::label_medium(label).color(ColorRole::OnSurfaceVariant))
            };
            btn
        };

    div()
        .w_full()
        .flex()
        .items_center()
        .justify_start()
        .child(
            div()
                .id(group_id.into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2.))
                .p(px(3.))
                .rounded_full()
                .bg(track_bg)
                .test_support()
                .child(make_tab(
                    left_id.into(),
                    left_label.into(),
                    !right_selected,
                    on_select_left,
                ))
                .child(make_tab(
                    right_id.into(),
                    right_label.into(),
                    right_selected,
                    on_select_right,
                )),
        )
        .into_any_element()
}

fn compact_url_display(url: &str) -> String {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .trim_end_matches('/')
        .to_owned()
}
