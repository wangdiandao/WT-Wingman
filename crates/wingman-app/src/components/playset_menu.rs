//! Shared Material 3 Playset Dropdown Menu (`Menu` + `MenuItem`) used on both Home and Manage.
//!
//! Layout:
//! - Top item: **纯净模式 / Vanilla** (checked when active, NO delete button)
//! - Middle items: User playsets (name on left, clickable delete trash icon button on right)
//! - Divider
//! - Bottom item: **"新增播放集" / "New Playset"** (`+` icon)

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AccessibleAction, Anchor, App, InteractiveElement, MouseButton, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::foundation::current_material_theme;
use gpui_material::theme::{Appearance, ColorRole, LogicalEdges};
use gpui_material::{
    Button, ButtonColors, ButtonVariant, ControlSize, IconButton, Menu, MenuItem, Text,
};
use gpui_material_symbols::Symbol;
use wingman_core::OverviewSlice;

use crate::icons::symbol_icon;
use crate::theme::{
    HERO_DISABLED_TRIGGER_BG_DARK_ARGB, HERO_DISABLED_TRIGGER_BG_LIGHT_ARGB,
    HERO_DISABLED_TRIGGER_FG_ARGB, argb_hsla, role_color,
};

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

/// Presentation and running-lock options for [`render_playset_menu`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PlaysetMenuOptions<'a> {
    /// Currently selected playset ID displayed in the trigger and marked selected in the menu
    /// (`None` = Vanilla).
    pub selected_playset_id: Option<&'a str>,
    /// Renders trigger styling tuned for the Home Hero Card surface.
    pub on_hero_surface: bool,
    /// Disables the trigger pill (greyed out, non-interactive) and prevents opening the dropdown.
    pub disabled: bool,
    /// Shows a subtle lock icon (`Symbol::LOCK`) on the trigger pill (Manage viewing the running
    /// locked playset).
    pub trigger_locked: bool,
    /// Marks the currently deployed active playset row as locked (lock icon + disabled delete
    /// button) while keeping all other playsets editable & deletable.
    pub lock_active_playset: bool,
}

/// Renders the controlled Playset Dropdown Menu with a crisp Material 3 pill trigger.
#[allow(clippy::too_many_arguments)]
pub fn render_playset_menu(
    menu_id: &'static str,
    overview: &OverviewSlice,
    open: bool,
    on_open_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    actions: PlaysetMenuActions,
    options: PlaysetMenuOptions<'_>,
    window: &Window,
    cx: &App,
) -> Menu {
    let close_for_delete = Rc::new(on_open_change);
    let on_open_for_menu = Rc::clone(&close_for_delete);

    let selected_is_vanilla = options.selected_playset_id.is_none();
    let selected_label = options
        .selected_playset_id
        .and_then(|id| overview.playsets.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .unwrap_or_else(|| rust_i18n::t!("playset.vanilla").into_owned());

    let is_dark = current_material_theme(window, cx).colors.appearance() == Appearance::Dark;
    let trigger_bg = if options.on_hero_surface {
        role_color(ColorRole::Surface, window, cx).opacity(0.86)
    } else if selected_is_vanilla {
        role_color(ColorRole::SurfaceContainerHigh, window, cx)
    } else {
        role_color(ColorRole::SecondaryContainer, window, cx)
    };
    let trigger_fg_role = if options.on_hero_surface || selected_is_vanilla {
        ColorRole::OnSurface
    } else {
        ColorRole::OnSecondaryContainer
    };
    let enabled_fg = role_color(trigger_fg_role, window, cx);
    let disabled_bg = if options.on_hero_surface {
        argb_hsla(if is_dark {
            HERO_DISABLED_TRIGGER_BG_DARK_ARGB
        } else {
            HERO_DISABLED_TRIGGER_BG_LIGHT_ARGB
        })
        .opacity(0.90)
    } else {
        role_color(ColorRole::OnSurface, window, cx).opacity(0.12)
    };
    let disabled_fg = if options.on_hero_surface {
        argb_hsla(HERO_DISABLED_TRIGGER_FG_ARGB)
    } else {
        role_color(ColorRole::OnSurface, window, cx).opacity(0.38)
    };
    let effective_fg = if options.disabled {
        disabled_fg
    } else {
        enabled_fg
    };

    let trigger_icon = if selected_is_vanilla {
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
                .color_override(effective_fg),
        )
        .child(
            Text::label_large(selected_label.clone())
                .id(SharedString::from(format!("{menu_id}-trigger-label")))
                .color_override(effective_fg)
                .truncate(px(180.)),
        )
        .when(options.trigger_locked, |row| {
            row.child(
                div()
                    .id(SharedString::from(format!("{menu_id}-trigger-lock")))
                    .test_support()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        symbol_icon(Symbol::LOCK)
                            .size(px(15.))
                            .color_override(effective_fg),
                    ),
            )
        })
        .child(
            symbol_icon(Symbol::ARROW_DROP_DOWN)
                .size(px(18.))
                .color_override(effective_fg),
        );

    let trigger = Button::new(
        SharedString::from(format!("{menu_id}-trigger")),
        selected_label,
    )
    .variant(ButtonVariant::FilledTonal)
    .size(ControlSize::Small)
    .height(px(40.))
    .content_padding(LogicalEdges::symmetric(14., 0.))
    .disabled(options.disabled)
    .colors(ButtonColors {
        container: Some(trigger_bg),
        content: Some(enabled_fg),
        disabled_container: Some(disabled_bg),
        disabled_content: Some(disabled_fg),
        ..ButtonColors::default()
    })
    .content(trigger_body);

    let mut items: Vec<MenuItem> = Vec::with_capacity(overview.playsets.len() + 3);

    // 1. Top item: Vanilla / 纯净模式 (no delete button; shows subtle lock icon if running Vanilla)
    let lock_color = role_color(ColorRole::OnSurfaceVariant, window, cx);
    let select_vanilla = Rc::clone(&actions.on_select);
    let mut vanilla_item = MenuItem::new(
        SharedString::from(format!("{menu_id}-vanilla")),
        rust_i18n::t!("playset.vanilla").into_owned(),
    )
    .selected(selected_is_vanilla)
    .leading(|| symbol_icon(Symbol::SHIELD).size(px(18.)))
    .on_activate(move |window, cx| {
        select_vanilla(None, window, cx);
    });
    if options.lock_active_playset && overview.is_vanilla {
        let vanilla_lock_id = SharedString::from(format!("{menu_id}-vanilla-lock"));
        vanilla_item = vanilla_item.trailing(move || {
            div()
                .id(vanilla_lock_id.clone())
                .test_support()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    symbol_icon(Symbol::LOCK)
                        .size(px(15.))
                        .color_override(lock_color),
                )
        });
    }
    items.push(vanilla_item);

    // 2. User playsets: name on left, lock/delete controls on right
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
        let lock_icon_id = SharedString::from(format!("{menu_id}-lock-{}", ps.id));
        let is_selected = options.selected_playset_id == Some(ps.id.as_str());
        let is_locked_row = options.lock_active_playset && ps.is_active;

        let item = MenuItem::new(
            SharedString::from(format!("{menu_id}-ps-{}", ps.id)),
            ps.name.clone(),
        )
        .selected(is_selected)
        .leading(|| symbol_icon(Symbol::LAYERS).size(px(18.)))
        .on_activate(move |window, cx| {
            select_cb(Some(ps_id_select.clone()), window, cx);
        });

        let item = if is_locked_row {
            item.trailing(move || {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(lock_icon_id.clone())
                            .test_support()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                symbol_icon(Symbol::LOCK)
                                    .size(px(15.))
                                    .color_override(lock_color),
                            ),
                    )
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                IconButton::standard(
                                    delete_btn_id.clone(),
                                    delete_a11y.clone(),
                                    symbol_icon(Symbol::DELETE),
                                )
                                .size(ControlSize::ExtraSmall)
                                .disabled(true),
                            ),
                    )
            })
        } else {
            item.trailing(move || {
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
        };

        items.push(item);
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

    let disabled = options.disabled;
    Menu::new(menu_id, trigger, items)
        .anchor(Anchor::TopRight)
        .disabled(disabled)
        .open(open && !disabled)
        .accessible_label(rust_i18n::t!("playset.switcher_label").into_owned())
        .on_open_change(move |next, window, cx| {
            if !disabled {
                on_open_for_menu(next, window, cx);
            }
        })
}
