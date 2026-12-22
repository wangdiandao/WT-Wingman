//! Reusable Material 3 Expressive UI components shared across feature views and shell.

pub mod adopt_sheet;
pub mod detail_meta;
pub mod import_sheet;
pub mod playset_menu;
pub mod preview_pane;
pub mod resource_detail_sheet;
pub mod sight_canvas;
pub mod sight_detail_sheet;
pub mod skin_detail_sheet;
pub mod sound_detail_sheet;
pub mod update_dialog;

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, ElementId, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Role,
    Styled, Window, div, px,
};
use gpui_material::theme::{ColorRole, CornerRole, LogicalEdges, TypeRole};
use gpui_material::{Text, TextField, TextFieldColorOverrides, TextFieldColors, TextFieldState};
use gpui_material_symbols::Symbol;

use crate::icons::symbol_icon;
use crate::theme::role_color;

/// Unified compact visual height (`32px`) shared by all toolbar controls across Manage sub-pages so
/// filter toggles, search boxes, dropdown triggers, icon buttons, and split buttons align flush
/// top-to-bottom without height jumps.
pub const TOOLBAR_CONTROL_HEIGHT_PX: f32 = 32.0;

/// Unified height (`44px`) shared by inline rename inputs and their paired Save buttons inside
/// resource detail `SideSheet`s.
pub const DETAIL_RENAME_ROW_HEIGHT_PX: f32 = 44.0;

/// Callback invoked after the toolbar search field's inline clear button resets the query.
pub type SearchClearFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Renders a borderless Material 3 pill search input locked to `height_px` (`36px` in toolbars)
/// with a compact `24×24` inline clear button that never stretches the field when text is entered.
#[allow(clippy::too_many_arguments)]
pub fn render_toolbar_search_field(
    id: impl Into<ElementId>,
    clear_id: impl Into<ElementId>,
    label: String,
    placeholder: String,
    state: &Entity<TextFieldState>,
    height_px: f32,
    on_cleared: Option<SearchClearFn>,
    window: &Window,
    cx: &App,
) -> TextField {
    let search_colors = TextFieldColors {
        unfocused: TextFieldColorOverrides {
            container: Some(role_color(ColorRole::SurfaceContainerHigh, window, cx)),
            indicator: Some(gpui::transparent_black()),
            ..Default::default()
        },
        focused: TextFieldColorOverrides {
            container: Some(role_color(ColorRole::SurfaceContainerHighest, window, cx)),
            indicator: Some(gpui::transparent_black()),
            ..Default::default()
        },
        invalid: TextFieldColorOverrides::default(),
        disabled: TextFieldColorOverrides::default(),
        hovered_indicator: Some(gpui::transparent_black()),
    };

    let has_text = !state.read(cx).value().is_empty();
    let clear_fg = role_color(ColorRole::OnSurfaceVariant, window, cx);
    let clear_hover_bg = role_color(ColorRole::OnSurface, window, cx).opacity(0.08);
    let state_for_clear = state.clone();

    let field = TextField::filled(id, label, state)
        .show_label(false)
        .shape(CornerRole::Small.shape())
        .indicator_width(px(0.), px(0.))
        .colors(search_colors)
        .content_padding(LogicalEdges::new(0., 8., 0., 10.))
        .min_height(px(height_px))
        .placeholder(placeholder)
        .clearable(false)
        .leading(symbol_icon(Symbol::SEARCH).size(px(16.)));

    field.when(has_text, |f| {
        f.trailing(
            gpui_base::Button::new(clear_id)
                .role(Role::Button)
                .accessibility_label(rust_i18n::t!("material.clear").into_owned())
                .size(px(24.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(clear_hover_bg))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    state_for_clear.update(cx, |i, cx| i.set_value("", window, cx));
                    if let Some(cb) = &on_cleared {
                        cb(window, cx);
                    }
                })
                .child(
                    symbol_icon(Symbol::CLOSE)
                        .size(px(16.))
                        .color_override(clear_fg),
                ),
        )
    })
}

/// Renders a rounded pill badge with minimum 12px typography (`LabelMedium`).
pub fn tonal_pill(
    label: &str,
    bg_role: ColorRole,
    fg_role: ColorRole,
    monospace: bool,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    tonal_pill_inner(None, label, bg_role, fg_role, monospace, window, cx)
}

/// Renders a rounded pill badge with an explicit [`gpui::ElementId`] on its text node so
/// assistive technologies and UI integration tests can query its rendered label directly.
pub fn tonal_pill_with_id(
    id: impl Into<gpui::ElementId>,
    label: &str,
    bg_role: ColorRole,
    fg_role: ColorRole,
    monospace: bool,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    tonal_pill_inner(
        Some(id.into()),
        label,
        bg_role,
        fg_role,
        monospace,
        window,
        cx,
    )
}

fn tonal_pill_inner(
    id: Option<gpui::ElementId>,
    label: &str,
    bg_role: ColorRole,
    fg_role: ColorRole,
    monospace: bool,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let mut text = Text::new(label.to_owned())
        .role(TypeRole::LabelMedium)
        .monospace(monospace)
        .color(fg_role);
    if let Some(el_id) = id {
        text = text.id(el_id);
    }
    div()
        .px(px(10.))
        .py(px(3.))
        .rounded_full()
        .bg(role_color(bg_role, window, cx))
        .flex_shrink_0()
        .child(text)
}
