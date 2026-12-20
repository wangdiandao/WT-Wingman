//! Reusable Material 3 Expressive UI components shared across feature views and shell.

pub mod import_sheet;
pub mod playset_menu;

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
    div()
        .px(px(10.))
        .py(px(3.))
        .rounded_full()
        .bg(role_color(bg_role, window, cx))
        .flex_shrink_0()
        .child(
            Text::new(label.to_owned())
                .role(TypeRole::LabelMedium)
                .monospace(monospace)
                .color(fg_role),
        )
}
