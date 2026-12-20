//! Shared Material 3 Playset Dropdown Menu (`Menu` + `MenuItem`) used on both Home and Manage.
//!
//! Layout:
//! - Top item: **纯净模式 / Vanilla** (checked when active, NO delete button)
//! - Middle items: User playsets (name on left, clickable delete trash icon button on right)
//! - Divider
//! - Bottom item: **"新增播放集" / "New Playset"** (`+` icon)

use std::rc::Rc;

use gpui::{
    AccessibleAction, Anchor, App, InteractiveElement, MouseButton, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::theme::{ColorRole, LogicalEdges};
use gpui_material::{Button, ButtonColors, ButtonVariant, ControlSize, Menu, MenuItem, Text};
use gpui_material_symbols::Symbol;
use wingman_core::OverviewSlice;

use crate::icons::symbol_icon;
use crate::theme::role_color;

/// Callback to select a playset (`None` = Vanilla, `Some(id)` = named playset).
pub type SelectPlaysetFn = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;
/// Callback to open the create-playset dialog.
pub type CreatePlaysetFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback to request deletion of a playset (`id`, `name`).
pub type DeletePlaysetFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;

/// Callbacks wired into the shared playset dropdown menu.
#[derive(Clone)]
pub struct PlaysetMenuActions {
    /// Select a playset (`None` = Vanilla, `Some(id)` = user playset).
    pub on_select: SelectPlaysetFn,
    /// Open the create-playset modal dialog.
    pub on_create: CreatePlaysetFn,
    /// Open the delete-playset confirmation dialog (`id`, `name`).
    pub on_delete: DeletePlaysetFn,
}

/// Renders the controlled Playset Dropdown Menu with a crisp Material 3 pill trigger.
#[allow(clippy::too_many_arguments)]
pub fn render_playset_menu(
    menu_id: &'static str,
    overview: &OverviewSlice,
    open: bool,
    on_open_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    actions: PlaysetMenuActions,
    on_hero_surface: bool,
    window: &Window,
    cx: &App,
) -> Menu {
    let close_for_delete = Rc::new(on_open_change);
    let on_open_for_menu = Rc::clone(&close_for_delete);

    let active_label = overview
        .active_playset_name
        .clone()
        .unwrap_or_else(|| rust_i18n::t!("playset.vanilla").into_owned());

    let trigger_bg = if on_hero_surface {
        role_color(ColorRole::Surface, window, cx).opacity(0.86)
    } else if overview.is_vanilla {
        role_color(ColorRole::SurfaceContainerHigh, window, cx)
    } else {
        role_color(ColorRole::SecondaryContainer, window, cx)
    };
    let trigger_fg_role = if on_hero_surface || overview.is_vanilla {
        ColorRole::OnSurface
    } else {
        ColorRole::OnSecondaryContainer
    };
    let trigger_fg = role_color(trigger_fg_role, window, cx);
    let trigger_icon = if overview.is_vanilla {
        Symbol::SHIELD
    } else {
        Symbol::LAYERS
    };

    let trigger_body = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            symbol_icon(trigger_icon)
                .size(px(18.))
                .color_override(trigger_fg),
        )
        .child(
            Text::label_large(active_label.clone())
                .id(SharedString::from(format!("{menu_id}-trigger-label")))
                .color(trigger_fg_role)
                .truncate(px(180.)),
        )
        .child(
            symbol_icon(Symbol::ARROW_DROP_DOWN)
                .size(px(18.))
                .color_override(trigger_fg),
        );

    let trigger = Button::new(
        SharedString::from(format!("{menu_id}-trigger")),
        active_label,
    )
    .variant(ButtonVariant::FilledTonal)
    .size(ControlSize::Small)
    .height(px(40.))
    .content_padding(LogicalEdges::symmetric(14., 0.))
    .colors(ButtonColors {
        container: Some(trigger_bg),
        content: Some(trigger_fg),
        ..ButtonColors::default()
    })
    .content(trigger_body);

    let mut items: Vec<MenuItem> = Vec::with_capacity(overview.playsets.len() + 3);

    // 1. Top item: Vanilla / 纯净模式 (no delete button)
    let select_vanilla = Rc::clone(&actions.on_select);
    items.push(
        MenuItem::new(
            SharedString::from(format!("{menu_id}-vanilla")),
            rust_i18n::t!("playset.vanilla").into_owned(),
        )
        .selected(overview.is_vanilla)
        .leading(|| symbol_icon(Symbol::SHIELD).size(px(18.)))
        .on_activate(move |window, cx| {
            select_vanilla(None, window, cx);
        }),
    );

    // 2. User playsets: name on left, delete trash button on right
    let trash_color = role_color(ColorRole::OnSurfaceVariant, window, cx);
    let trash_hover_bg = role_color(ColorRole::ErrorContainer, window, cx);
    let trash_hover_fg = role_color(ColorRole::OnErrorContainer, window, cx);

    for ps in &overview.playsets {
        let ps_id_select = ps.id.clone();
        let ps_id_delete = ps.id.clone();
        let ps_name_delete = ps.name.clone();
        let delete_a11y = rust_i18n::t!("playset.delete_btn_label", name = ps.name).into_owned();
        let select_cb = Rc::clone(&actions.on_select);
        let delete_cb = Rc::clone(&actions.on_delete);
        let close_cb = Rc::clone(&close_for_delete);
        let delete_btn_id = SharedString::from(format!("{menu_id}-del-{}", ps.id));

        items.push(
            MenuItem::new(
                SharedString::from(format!("{menu_id}-ps-{}", ps.id)),
                ps.name.clone(),
            )
            .selected(ps.is_active)
            .leading(|| symbol_icon(Symbol::LAYERS).size(px(18.)))
            .trailing(move || {
                let id_for_click = ps_id_delete.clone();
                let name_for_click = ps_name_delete.clone();
                let delete_cb_click = Rc::clone(&delete_cb);
                let close_cb_click = Rc::clone(&close_cb);

                let id_for_a11y = ps_id_delete.clone();
                let name_for_a11y = ps_name_delete.clone();
                let delete_cb_a11y = Rc::clone(&delete_cb);
                let close_cb_a11y = Rc::clone(&close_cb);

                div()
                    .id(delete_btn_id.clone())
                    .test_support()
                    .role(Role::Button)
                    .aria_label(delete_a11y.clone())
                    .size(px(28.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(trash_color)
                    .hover(move |s| s.bg(trash_hover_bg).text_color(trash_hover_fg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        close_cb_click(false, window, cx);
                        delete_cb_click(id_for_click.clone(), name_for_click.clone(), window, cx);
                    })
                    .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                        cx.stop_propagation();
                        close_cb_a11y(false, window, cx);
                        delete_cb_a11y(id_for_a11y.clone(), name_for_a11y.clone(), window, cx);
                    })
                    .child(symbol_icon(Symbol::DELETE).size(px(16.)))
            })
            .on_activate(move |window, cx| {
                select_cb(Some(ps_id_select.clone()), window, cx);
            }),
        );
    }

    // 3. Divider + New Playset button at bottom
    items.push(MenuItem::divider(SharedString::from(format!(
        "{menu_id}-divider"
    ))));
    let create_cb = Rc::clone(&actions.on_create);
    items.push(
        MenuItem::new(
            SharedString::from(format!("{menu_id}-new")),
            rust_i18n::t!("playset.new_action").into_owned(),
        )
        .leading(|| symbol_icon(Symbol::ADD).size(px(18.)))
        .on_activate(move |window, cx| {
            create_cb(window, cx);
        }),
    );

    Menu::new(menu_id, trigger, items)
        .anchor(Anchor::TopRight)
        .open(open)
        .accessible_label(rust_i18n::t!("playset.switcher_label").into_owned())
        .on_open_change(move |next, window, cx| {
            on_open_for_menu(next, window, cx);
        })
}
