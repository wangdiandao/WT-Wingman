//! Application window shell with minimal `TitleBar`, pixel-aligned collapsible 3-item sidebar
//! (`Home`, `Manage`, `Settings`) using native Material 3 `Button` ripple/morph motion,
//! feature outlet, and `SnackbarHost`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, Bounds, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, WindowBounds, WindowOptions, div, px, size,
};
use gpui_material::foundation::{animate, current_material_theme, set_material_theme};
use gpui_material::theme::{ColorRole, LogicalEdges, MotionKind, MotionSpeed};
use gpui_material::window_chrome::{
    CaptionButtonLabels, TitleBar, TitleBarColors, title_bar_window_options_with_height,
};
use gpui_material::{
    Button, ButtonColors, ButtonVariant, ControlSize, IconButton, Snackbar, SnackbarHost, Text,
    Tooltip,
};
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
/// Expanded sidebar outer width (includes 10px horizontal padding on each side and 1px right border).
const SIDEBAR_EXPANDED_PX: f32 = 196.0;
/// Collapsed sidebar outer width: 10px left + 58px Material Button min-width + 10px right + 1px border = 79px,
/// centering every icon on x = 39px to match the TitleBar toggle button (8px TitleBar inset + 7px pl + 24px).
const SIDEBAR_COLLAPSED_PX: f32 = 79.0;
const SIDEBAR_PAD_X_PX: f32 = 10.0;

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

        // TitleBar adds 8px leading inset on Windows and IconButton::Small has a 48px
        // interactive target width (40px visual circle centered inside 48px). Adding 7px here
        // puts the target at x = [15, 63] (center x = 39px), matching the sidebar icon axis.
        let leading = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(7.))
            .child(
                IconButton::standard(
                    "sidebar-toggle-btn",
                    toggle_label,
                    symbol_icon(toggle_symbol),
                )
                .size(ControlSize::Small)
                .on_activate(move |_, cx| {
                    let _ = weak_toggle.update(cx, |shell, cx| {
                        shell.sidebar_expanded = !shell.sidebar_expanded;
                        cx.notify();
                    });
                }),
            )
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
        let weak = cx.entity().downgrade();

        let (variant, fg_role, colors) = if active {
            (
                ButtonVariant::FilledTonal,
                ColorRole::OnSecondaryContainer,
                ButtonColors {
                    container: Some(role_color(ColorRole::SecondaryContainer, window, cx)),
                    content: Some(role_color(ColorRole::OnSecondaryContainer, window, cx)),
                    ..ButtonColors::default()
                },
            )
        } else {
            (
                ButtonVariant::Text,
                ColorRole::OnSurfaceVariant,
                ButtonColors {
                    content: Some(role_color(ColorRole::OnSurfaceVariant, window, cx)),
                    ..ButtonColors::default()
                },
            )
        };
        let fg_color = role_color(fg_role, window, cx);
        let icon = if active {
            symbol_icon_filled(symbol)
        } else {
            symbol_icon(symbol)
        };

        // 19px start inset + 20px icon puts the icon center at 10 + 19 + 10 = 39px in both
        // expanded (175px button) and collapsed (58px capsule button) states.
        let body = div()
            .w_full()
            .flex()
            .items_center()
            .pl(px(19.))
            .gap(px(12.))
            .child(
                div()
                    .size(px(20.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon.size(px(20.)).color_override(fg_color)),
            )
            .when(expanded, |d| {
                d.child(
                    div().flex_1().min_w_0().child(
                        Text::label_large(label.clone())
                            .color(fg_role)
                            .truncate_to_container(),
                    ),
                )
            });

        let button = Button::new(
            SharedString::from(format!("sidebar-item-{}", route.as_id())),
            label.clone(),
        )
        .variant(variant)
        .size(ControlSize::Small)
        .height(px(40.))
        .full_width(true)
        .content_padding(LogicalEdges::ZERO)
        .colors(colors)
        .content(body)
        .on_activate(move |_, cx| {
            let _ = weak.update(cx, |shell, cx| {
                if shell.route != route {
                    shell.route = route;
                    cx.notify();
                }
            });
        });

        if expanded {
            button.into_any_element()
        } else {
            Tooltip::plain(
                SharedString::from(format!("sidebar-tip-{}", route.as_id())),
                button,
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
            .px(px(SIDEBAR_PAD_X_PX))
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
