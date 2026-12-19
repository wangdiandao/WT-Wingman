//! Application window shell with minimal `TitleBar`, collapsible 3-item sidebar
//! (`Home`, `Manage`, `Settings`), feature outlet, and `SnackbarHost`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AccessibleAction, App, AppContext, Bounds, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, WindowBounds, WindowOptions, div, px, size,
};
use gpui_material::foundation::{animate, current_material_theme, set_material_theme};
use gpui_material::theme::{ColorRole, MotionKind, MotionSpeed};
use gpui_material::window_chrome::{
    CaptionButtonLabels, TitleBar, TitleBarColors, title_bar_window_options_with_height,
};
use gpui_material::{ControlSize, IconButton, Snackbar, SnackbarHost, Text, Tooltip};
use gpui_material_symbols::Symbol;

use crate::features::home::HomeView;
use crate::features::manage::ManageView;
use crate::features::settings::SettingsView;
use crate::icons::{symbol_icon, symbol_icon_filled};
use crate::mock::{ManageCategory, MockStore, SidebarRoute};
use crate::theme::{build_theme, role_color};

const TITLE_BAR_HEIGHT_PX: f32 = 44.0;
const DEFAULT_WIDTH_PX: f32 = 1120.0;
const DEFAULT_HEIGHT_PX: f32 = 720.0;
const MIN_WIDTH_PX: f32 = 820.0;
const MIN_HEIGHT_PX: f32 = 520.0;
const SIDEBAR_EXPANDED_PX: f32 = 196.0;
const SIDEBAR_COLLAPSED_PX: f32 = 68.0;

/// Returns default desktop [`WindowOptions`] configured for WT-Wingman's custom title bar.
pub fn main_window_options(cx: &App) -> WindowOptions {
    let base = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(DEFAULT_WIDTH_PX), px(DEFAULT_HEIGHT_PX)),
            cx,
        ))),
        window_min_size: Some(size(px(MIN_WIDTH_PX), px(MIN_HEIGHT_PX))),
        app_id: Some("io.github.wangdiandao.wt-wingman".into()),
        ..Default::default()
    };
    let mut options = title_bar_window_options_with_height(base, px(TITLE_BAR_HEIGHT_PX));
    if let Some(ref mut titlebar) = options.titlebar {
        titlebar.title = Some("WT-Wingman".into());
    }
    options
}

/// Root desktop shell owning navigation state, sidebar expansion, shared mock store,
/// child feature entities, and the overlay [`SnackbarHost`].
pub struct AppShell {
    _store: Entity<MockStore>,
    route: SidebarRoute,
    sidebar_expanded: bool,
    home: Entity<HomeView>,
    manage: Entity<ManageView>,
    settings: Entity<SettingsView>,
    snackbar: Entity<SnackbarHost>,
    _subscriptions: Vec<Subscription>,
}

impl AppShell {
    /// Constructs the desktop shell and its vertical feature views.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.new(|_| MockStore::seeded());
        let snackbar = cx.new(|_| SnackbarHost::default());

        let toast_host = snackbar.clone();
        let make_toast = move || {
            let host = toast_host.clone();
            move |message: SharedString, window: &mut Window, cx: &mut App| {
                host.update(cx, |s, cx| {
                    s.replace(Snackbar::new(message), window, cx);
                });
            }
        };

        let weak_shell = cx.entity().downgrade();
        let home = cx.new({
            let store = store.clone();
            let toast = make_toast();
            move |_| {
                HomeView::new(
                    store,
                    move |category, _, cx| {
                        let _ = weak_shell.update(cx, |shell, cx| {
                            shell.navigate_to_manage(category, cx);
                        });
                    },
                    toast,
                )
            }
        });

        let manage = cx.new({
            let store = store.clone();
            let toast = make_toast();
            move |_| ManageView::new(store, ManageCategory::Skins, toast)
        });

        let settings = cx.new({
            let store = store.clone();
            let toast = make_toast();
            move |cx| SettingsView::new(store, toast, cx)
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe(&store, |this, _, cx| {
            this.home.update(cx, |_, cx| cx.notify());
            this.manage.update(cx, |_, cx| cx.notify());
            this.settings.update(cx, |_, cx| cx.notify());
            cx.notify();
        }));
        subscriptions.push(cx.observe_window_appearance(window, |_, window, cx| {
            set_material_theme(build_theme(window.appearance()), cx);
        }));

        Self {
            _store: store,
            route: SidebarRoute::Home,
            sidebar_expanded: true,
            home,
            manage,
            settings,
            snackbar,
            _subscriptions: subscriptions,
        }
    }

    fn navigate_to_manage(&mut self, category: Option<ManageCategory>, cx: &mut Context<Self>) {
        self.route = SidebarRoute::Manage;
        if let Some(cat) = category {
            self.manage
                .update(cx, |view, cx| view.set_category(cat, cx));
        }
        cx.notify();
    }

    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_toggle = cx.entity().downgrade();
        let toggle_label = if self.sidebar_expanded {
            rust_i18n::t!("nav.collapse").into_owned()
        } else {
            rust_i18n::t!("nav.expand").into_owned()
        };
        let toggle_symbol = if self.sidebar_expanded {
            Symbol::MENU_OPEN
        } else {
            Symbol::MENU
        };

        let leading = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .child(Tooltip::plain(
                "sidebar-toggle-tip",
                IconButton::standard(
                    "sidebar-toggle-btn",
                    toggle_label.clone(),
                    symbol_icon(toggle_symbol),
                )
                .size(ControlSize::Small)
                .on_activate(move |_, cx| {
                    let _ = weak_toggle.update(cx, |shell, cx| {
                        shell.sidebar_expanded = !shell.sidebar_expanded;
                        cx.notify();
                    });
                }),
                toggle_label,
            ))
            .child(
                div()
                    .size(px(24.))
                    .rounded(px(7.))
                    .bg(role_color(ColorRole::Primary, window, cx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        symbol_icon_filled(Symbol::SHIELD)
                            .size(px(14.))
                            .color_override(role_color(ColorRole::OnPrimary, window, cx)),
                    ),
            )
            .child(
                Text::title_small(rust_i18n::t!("app.name").into_owned())
                    .color(ColorRole::OnSurface),
            );

        let labels = CaptionButtonLabels {
            minimize: rust_i18n::t!("app.window.minimize").into_owned().into(),
            maximize: rust_i18n::t!("app.window.maximize").into_owned().into(),
            restore: rust_i18n::t!("app.window.restore").into_owned().into(),
            close: rust_i18n::t!("app.window.close").into_owned().into(),
        };

        TitleBar::new("wingman-title-bar")
            .height(px(TITLE_BAR_HEIGHT_PX))
            .show_title(false)
            .leading(leading)
            .caption_labels(labels)
            .colors(TitleBarColors {
                background: Some(role_color(ColorRole::SurfaceContainerLow, window, cx)),
                border: Some(role_color(ColorRole::OutlineVariant, window, cx).opacity(0.45)),
                ..TitleBarColors::default()
            })
    }

    fn render_sidebar_item(
        &self,
        route: SidebarRoute,
        label: String,
        symbol: Symbol,
        expanded: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.route == route;
        let weak_click = cx.entity().downgrade();
        let weak_a11y = cx.entity().downgrade();

        let bg = if active {
            role_color(ColorRole::SecondaryContainer, window, cx)
        } else {
            gpui::transparent_black()
        };
        let hover_bg = if active {
            role_color(ColorRole::SecondaryContainer, window, cx)
        } else {
            role_color(ColorRole::OnSurface, window, cx).opacity(0.08)
        };
        let fg_role = if active {
            ColorRole::OnSecondaryContainer
        } else {
            ColorRole::OnSurfaceVariant
        };
        let fg_color = role_color(fg_role, window, cx);
        let icon = if active {
            symbol_icon_filled(symbol)
        } else {
            symbol_icon(symbol)
        };

        let item = div()
            .id(SharedString::from(format!(
                "sidebar-item-{}",
                route.as_id()
            )))
            .role(Role::Button)
            .aria_label(label.clone())
            .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                let _ = weak_a11y.update(cx, |shell, cx| {
                    if shell.route != route {
                        shell.route = route;
                        cx.notify();
                    }
                });
            })
            .on_click(move |_, _, cx| {
                let _ = weak_click.update(cx, |shell, cx| {
                    if shell.route != route {
                        shell.route = route;
                        cx.notify();
                    }
                });
            })
            .w_full()
            .h(px(44.))
            .px(if expanded { px(14.) } else { px(0.) })
            .rounded_full()
            .bg(bg)
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .flex()
            .items_center()
            .when(!expanded, |d| d.justify_center())
            .gap(px(12.))
            .child(icon.size(px(20.)).color_override(fg_color))
            .when(expanded, |d| {
                d.child(
                    Text::label_large(label.clone())
                        .color(fg_role)
                        .truncate_to_container(),
                )
            });

        if expanded {
            item.into_any_element()
        } else {
            Tooltip::plain(
                SharedString::from(format!("sidebar-tip-{}", route.as_id())),
                item,
                label,
            )
            .into_any_element()
        }
    }

    fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = current_material_theme(window, cx);
        let motion = theme.motion.spec(
            MotionKind::Spatial,
            MotionSpeed::Default,
            cx.reduce_motion(),
        );
        let target_width = if self.sidebar_expanded {
            SIDEBAR_EXPANDED_PX
        } else {
            SIDEBAR_COLLAPSED_PX
        };
        let width = animate("wingman-sidebar-width", target_width, motion, window, cx);
        let show_labels = self.sidebar_expanded && width > 120.0;

        div()
            .id("wingman-sidebar")
            .w(px(width))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
            .border_r_1()
            .border_color(role_color(ColorRole::OutlineVariant, window, cx).opacity(0.45))
            .px(px(10.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(self.render_sidebar_item(
                SidebarRoute::Home,
                rust_i18n::t!("nav.home").into_owned(),
                Symbol::HOME,
                show_labels,
                window,
                cx,
            ))
            .child(self.render_sidebar_item(
                SidebarRoute::Manage,
                rust_i18n::t!("nav.manage").into_owned(),
                Symbol::INVENTORY_2,
                show_labels,
                window,
                cx,
            ))
            .child(self.render_sidebar_item(
                SidebarRoute::Settings,
                rust_i18n::t!("nav.settings").into_owned(),
                Symbol::SETTINGS,
                show_labels,
                window,
                cx,
            ))
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outlet = match self.route {
            SidebarRoute::Home => self.home.clone().into_any_element(),
            SidebarRoute::Manage => self.manage.clone().into_any_element(),
            SidebarRoute::Settings => self.settings.clone().into_any_element(),
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(role_color(ColorRole::Surface, window, cx))
            .child(self.render_title_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.render_sidebar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .bg(role_color(ColorRole::Surface, window, cx))
                            .child(outlet),
                    ),
            )
            .child(self.snackbar.clone())
    }
}
