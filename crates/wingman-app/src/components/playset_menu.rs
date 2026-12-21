//! Shared Material 3 Playset Dropdown Menu (`Menu` + `MenuItem`) used on both Home and Manage.
//!
//! Layout:
//! - Top item: **纯净模式 / Vanilla** (checked when active, NO delete button)
//! - Middle items: User playsets (name on left, clickable delete trash icon button on right)
//! - Divider
//! - Bottom item: **"新增播放集" / "New Playset"** (`+` icon)

use std::rc::Rc;

use gpui::{
    Anchor, App, InteractiveElement, MouseButton, ParentElement, Role, SharedString, Styled,
    Window, div, px,
};
use gpui_material::foundation::current_material_theme;
use gpui_material::theme::{Appearance, ColorRole, LogicalEdges};
use gpui_material::{
    Button, ButtonColors, ButtonVariant, ControlSize, Menu, MenuItem, MenuItemStyle,
    MenuSurfaceStyle, Text, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::OverviewSlice;

use crate::icons::symbol_icon;
use crate::theme::{
    HERO_DISABLED_TRIGGER_BG_DARK_ARGB, HERO_DISABLED_TRIGGER_BG_LIGHT_ARGB,
    HERO_DISABLED_TRIGGER_FG_ARGB, HERO_DISABLED_TRIGGER_FG_DARK_ARGB, argb_hsla, role_color,
};

/// Fixed logical width shared by both the Playset pill trigger and its dropdown popup menu
/// so their left and right edges align flush on both Home and Manage.
pub const PLAYSET_MENU_WIDTH_PX: f32 = 196.0;

// Menu rows use Material default 12dp horizontal padding (24px total) and 12px gap;
// user playset rows add a 28px trailing delete button (+12px gap = 40px), or a pair of
// duplicate + delete 28px buttons with 2px gap (+12px gap = 70px).
const MENU_ROW_PAD_X_TOTAL_PX: f32 = 24.0;
const MENU_ROW_TRAILING_SINGLE_RESERVE_PX: f32 = 40.0;
const MENU_ROW_TRAILING_PAIR_RESERVE_PX: f32 = 70.0;
const MENU_SIMPLE_ROW_MAX_LABEL_PX: f32 = PLAYSET_MENU_WIDTH_PX - MENU_ROW_PAD_X_TOTAL_PX;
const MENU_PLAYSET_ROW_MAX_LABEL_SINGLE_PX: f32 =
    PLAYSET_MENU_WIDTH_PX - MENU_ROW_PAD_X_TOTAL_PX - MENU_ROW_TRAILING_SINGLE_RESERVE_PX;
const MENU_PLAYSET_ROW_MAX_LABEL_PAIR_PX: f32 =
    PLAYSET_MENU_WIDTH_PX - MENU_ROW_PAD_X_TOTAL_PX - MENU_ROW_TRAILING_PAIR_RESERVE_PX;

/// Callback to select a playset (`None` = Vanilla, `Some(id)` = named playset).
pub type SelectPlaysetFn = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;
/// Callback to open the create-playset dialog.
pub type CreatePlaysetFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback to request deletion of a playset (`id`, `name`).
pub type DeletePlaysetFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;
/// Callback to open the rename-playset dialog (`id`, `name`).
pub type RenamePlaysetFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;
/// Callback to clone a playset (`id`, `name`).
pub type ClonePlaysetFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;
/// Callback to duplicate a playset (`id`, `name`) from its per-row trailing button.
pub type DuplicatePlaysetFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;

/// Callbacks wired into the shared playset dropdown menu.
#[derive(Clone)]
pub struct PlaysetMenuActions {
    /// Select a playset (`None` = Vanilla, `Some(id)` = user playset).
    pub on_select: SelectPlaysetFn,
    /// Open the create-playset modal dialog.
    pub on_create: CreatePlaysetFn,
    /// Open the rename-playset modal dialog (`id`, `name`).
    pub on_rename: RenamePlaysetFn,
    /// Clone an existing playset (`id`, `name`).
    pub on_clone: ClonePlaysetFn,
    /// Optional per-row duplicate action (`id`, `name`) shown next to the trailing delete button.
    pub on_duplicate: Option<DuplicatePlaysetFn>,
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
    /// Disables the trailing delete button on the currently deployed active playset row while
    /// keeping all other playsets editable & deletable (used in Manage while War Thunder runs).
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
        argb_hsla(if is_dark {
            HERO_DISABLED_TRIGGER_FG_DARK_ARGB
        } else {
            HERO_DISABLED_TRIGGER_FG_ARGB
        })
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
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().flex_none().child(
                        symbol_icon(trigger_icon)
                            .size(px(18.))
                            .color_override(effective_fg),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Text::label_large(selected_label.clone())
                            .id(SharedString::from(format!("{menu_id}-trigger-label")))
                            .color_override(effective_fg)
                            .truncate_to_container(),
                    ),
                ),
        )
        .child(
            div().flex_none().child(
                symbol_icon(Symbol::ARROW_DROP_DOWN)
                    .size(px(18.))
                    .color_override(effective_fg),
            ),
        );

    let trigger_button = Button::new(
        SharedString::from(format!("{menu_id}-trigger")),
        selected_label,
    )
    .variant(ButtonVariant::FilledTonal)
    .size(ControlSize::Small)
    .height(px(40.))
    .full_width(true)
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

    let trigger = div()
        .w(px(PLAYSET_MENU_WIDTH_PX))
        .flex_none()
        .child(trigger_button);

    let selected_item_style = MenuItemStyle {
        container: Some(ColorRole::SecondaryContainer),
        content: Some(ColorRole::OnSecondaryContainer),
        ..MenuItemStyle::default()
    };

    let mut items: Vec<MenuItem> = Vec::with_capacity(overview.playsets.len() + 3);

    // 1. Top item: Vanilla / 纯净模式 (no leading icon, no delete button; highlight via M3 style)
    let select_vanilla = Rc::clone(&actions.on_select);
    let vanilla_label: SharedString = rust_i18n::t!("playset.vanilla").into_owned().into();
    let vanilla_label_for_content = vanilla_label.clone();
    let mut vanilla_item = MenuItem::new(
        SharedString::from(format!("{menu_id}-vanilla")),
        vanilla_label,
    )
    .content(move || {
        div()
            .max_w(px(MENU_SIMPLE_ROW_MAX_LABEL_PX))
            .overflow_hidden()
            .truncate()
            .child(vanilla_label_for_content.clone())
    })
    .on_activate(move |window, cx| {
        select_vanilla(None, window, cx);
    });
    if selected_is_vanilla {
        vanilla_item = vanilla_item.appearance(selected_item_style);
    }
    items.push(vanilla_item);

    // 2. User playsets: name on left (no leading icon), compact trailing duplicate & delete buttons
    let trash_color = role_color(ColorRole::OnSurfaceVariant, window, cx);
    let disabled_trash_color = role_color(ColorRole::OnSurface, window, cx).opacity(0.38);
    let dup_hover_bg = role_color(ColorRole::SecondaryContainer, window, cx);
    let dup_hover_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
    let trash_hover_bg = role_color(ColorRole::ErrorContainer, window, cx);
    let trash_hover_fg = role_color(ColorRole::OnErrorContainer, window, cx);
    let dup_tooltip: SharedString = rust_i18n::t!("import_playset.duplicate_tooltip")
        .into_owned()
        .into();
    let row_max_label_px = if actions.on_duplicate.is_some() {
        MENU_PLAYSET_ROW_MAX_LABEL_PAIR_PX
    } else {
        MENU_PLAYSET_ROW_MAX_LABEL_SINGLE_PX
    };

    for ps in &overview.playsets {
        let ps_id_select = ps.id.clone();
        let ps_id_dup = ps.id.clone();
        let ps_name_dup = ps.name.clone();
        let ps_id_delete = ps.id.clone();
        let ps_name_delete = ps.name.clone();
        let ps_name_for_content: SharedString = ps.name.clone().into();
        let dup_a11y =
            rust_i18n::t!("import_playset.duplicate_btn_label", name = ps.name).into_owned();
        let delete_a11y = rust_i18n::t!("playset.delete_btn_label", name = ps.name).into_owned();
        let select_cb = Rc::clone(&actions.on_select);
        let duplicate_cb = actions.on_duplicate.clone();
        let delete_cb = Rc::clone(&actions.on_delete);
        let close_cb = Rc::clone(&close_for_delete);
        let dup_btn_id = SharedString::from(format!("{menu_id}-dup-{}", ps.id));
        let dup_tip_id = SharedString::from(format!("{menu_id}-dup-tip-{}", ps.id));
        let dup_tip_text = dup_tooltip.clone();
        let delete_btn_id = SharedString::from(format!("{menu_id}-del-{}", ps.id));
        let is_selected = options.selected_playset_id == Some(ps.id.as_str());
        let is_locked_row = options.lock_active_playset && ps.is_active;

        let mut item = MenuItem::new(
            SharedString::from(format!("{menu_id}-ps-{}", ps.id)),
            ps.name.clone(),
        )
        .content(move || {
            div()
                .max_w(px(row_max_label_px))
                .overflow_hidden()
                .truncate()
                .child(ps_name_for_content.clone())
        })
        .on_activate(move |window, cx| {
            select_cb(Some(ps_id_select.clone()), window, cx);
        });
        if is_selected {
            item = item.appearance(selected_item_style);
        }

        let item = item.trailing(move || {
            let mut trailing = div().flex().items_center().gap(px(2.)).flex_none();

            if let Some(dup_cb) = duplicate_cb.clone() {
                let id_for_dup = ps_id_dup.clone();
                let name_for_dup = ps_name_dup.clone();
                let close_cb_dup = Rc::clone(&close_cb);

                let dup_btn = gpui_base::Button::new(dup_btn_id.clone())
                    .role(Role::Button)
                    .accessibility_label(dup_a11y.clone())
                    .w(px(28.))
                    .h(px(28.))
                    .flex_none()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(trash_color)
                    .hover(move |s| s.bg(dup_hover_bg).text_color(dup_hover_fg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        close_cb_dup(false, window, cx);
                        dup_cb(id_for_dup.clone(), name_for_dup.clone(), window, cx);
                    })
                    .child(symbol_icon(Symbol::CONTENT_COPY).size(px(15.)));

                trailing = trailing.child(Tooltip::plain(
                    dup_tip_id.clone(),
                    dup_btn,
                    dup_tip_text.clone(),
                ));
            }

            let base_delete = gpui_base::Button::new(delete_btn_id.clone())
                .role(Role::Button)
                .accessibility_label(delete_a11y.clone())
                .disabled(is_locked_row)
                .w(px(28.))
                .h(px(28.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                });

            let delete_btn = if is_locked_row {
                base_delete.cursor_default().child(
                    symbol_icon(Symbol::DELETE)
                        .size(px(16.))
                        .color_override(disabled_trash_color),
                )
            } else {
                let id_for_click = ps_id_delete.clone();
                let name_for_click = ps_name_delete.clone();
                let delete_cb_click = Rc::clone(&delete_cb);
                let close_cb_click = Rc::clone(&close_cb);

                base_delete
                    .cursor_pointer()
                    .text_color(trash_color)
                    .hover(move |s| s.bg(trash_hover_bg).text_color(trash_hover_fg))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        close_cb_click(false, window, cx);
                        delete_cb_click(id_for_click.clone(), name_for_click.clone(), window, cx);
                    })
                    .child(symbol_icon(Symbol::DELETE).size(px(16.)))
            };

            trailing.child(delete_btn)
        });

        items.push(item);
    }

    // 3. Divider + contextual Rename/Clone for selected user playset + New Playset action
    //    (inline icons via `.content()` so playset rows never allocate a blank leading gutter).
    items.push(MenuItem::divider(SharedString::from(format!(
        "{menu_id}-divider"
    ))));

    if let Some(selected_ps) = options
        .selected_playset_id
        .and_then(|id| overview.playsets.iter().find(|p| p.id == id))
    {
        let rename_id = selected_ps.id.clone();
        let rename_name = selected_ps.name.clone();
        let rename_cb = Rc::clone(&actions.on_rename);
        let rename_label: SharedString = rust_i18n::t!("playset.rename_action").into_owned().into();
        let rename_label_for_content = rename_label.clone();
        items.push(
            MenuItem::new(
                SharedString::from(format!("{menu_id}-rename")),
                rename_label,
            )
            .content(move || {
                div()
                    .max_w(px(MENU_SIMPLE_ROW_MAX_LABEL_PX))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .child(symbol_icon(Symbol::EDIT).size(px(16.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(rename_label_for_content.clone()),
                    )
            })
            .on_activate(move |window, cx| {
                rename_cb(rename_id.clone(), rename_name.clone(), window, cx);
            }),
        );

        let clone_id = selected_ps.id.clone();
        let clone_name = selected_ps.name.clone();
        let clone_cb = Rc::clone(&actions.on_clone);
        let clone_label: SharedString = rust_i18n::t!("playset.clone_action").into_owned().into();
        let clone_label_for_content = clone_label.clone();
        items.push(
            MenuItem::new(SharedString::from(format!("{menu_id}-clone")), clone_label)
                .content(move || {
                    div()
                        .max_w(px(MENU_SIMPLE_ROW_MAX_LABEL_PX))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_none()
                                .child(symbol_icon(Symbol::CONTENT_COPY).size(px(16.))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(clone_label_for_content.clone()),
                        )
                })
                .on_activate(move |window, cx| {
                    clone_cb(clone_id.clone(), clone_name.clone(), window, cx);
                }),
        );
    }

    let create_cb = Rc::clone(&actions.on_create);
    let new_label: SharedString = rust_i18n::t!("playset.new_action").into_owned().into();
    let new_label_for_content = new_label.clone();
    items.push(
        MenuItem::new(SharedString::from(format!("{menu_id}-new")), new_label)
            .content(move || {
                div()
                    .max_w(px(MENU_SIMPLE_ROW_MAX_LABEL_PX))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .child(symbol_icon(Symbol::ADD).size(px(16.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(new_label_for_content.clone()),
                    )
            })
            .on_activate(move |window, cx| {
                create_cb(window, cx);
            }),
    );

    let disabled = options.disabled;
    Menu::new(menu_id, trigger, items)
        .anchor(Anchor::TopRight)
        .appearance(MenuSurfaceStyle::expressive())
        // Zero-height fixed-width rail inside the menu surface guarantees the popup width is
        // always exactly PLAYSET_MENU_WIDTH_PX (aligned flush with both edges of the trigger).
        .content(|| div().w(px(PLAYSET_MENU_WIDTH_PX)).h(px(0.)))
        .disabled(disabled)
        .open(open && !disabled)
        .accessible_label(rust_i18n::t!("playset.switcher_label").into_owned())
        .on_open_change(move |next, window, cx| {
            if !disabled {
                on_open_for_menu(next, window, cx);
            }
        })
}
