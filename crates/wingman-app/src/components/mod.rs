//! Reusable Material 3 Expressive UI components shared across feature views and shell.

pub mod import_sheet;
pub mod playset_menu;
pub mod resource_detail_sheet;
pub mod sight_detail_sheet;
pub mod skin_detail_sheet;
pub mod sound_detail_sheet;

use gpui::{App, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_material::Text;
use gpui_material::theme::{ColorRole, TypeRole};

use crate::theme::role_color;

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
