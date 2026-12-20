//! Home dashboard view displaying live War Thunder environment status, Playset dropdown switcher,
//! 2x2 real category summary cards, and real `config.blk` + library status.

use std::path::Path;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::{ColorRole, CornerRole, LogicalEdges};
use gpui_material::{
    Banner, Button, Card, CardColors, ControlSize, Divider, Scrollbar, SemanticTone, Text,
};
use gpui_material_symbols::Symbol;
use wingman_core::{AppSnapshot, SettingsSlice};

use crate::components::playset_menu::{PlaysetMenuActions, render_playset_menu};
use crate::components::tonal_pill;
use crate::icons::{symbol_icon, symbol_icon_filled};
use crate::store::{AppStore, ManageCategory, format_bytes, format_store_notice};
use crate::theme::role_color;

type OpenManageFn = Rc<dyn Fn(Option<ManageCategory>, &mut Window, &mut App)>;
type OpenSettingsFn = Rc<dyn Fn(&mut Window, &mut App)>;
type AutoDetectFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Home dashboard view wired to [`AppStore`].
pub struct HomeView {
    store: Entity<AppStore>,
    scroll: ScrollHandle,
    playset_menu_open: bool,
    playset_actions: PlaysetMenuActions,
    on_open_manage: OpenManageFn,
    on_open_settings: OpenSettingsFn,
    on_auto_detect: AutoDetectFn,
}

struct CategoryCardSpec {
    id: &'static str,
    category: ManageCategory,
    symbol: Symbol,
    title: String,
    dir_label: &'static str,
    ratio_text: String,
    meta_text: Option<String>,
    has_warning: bool,
}

impl HomeView {
    /// Creates a new Home view bound to `store`.
    pub fn new(
        store: Entity<AppStore>,
        playset_actions: PlaysetMenuActions,
        on_open_manage: impl Fn(Option<ManageCategory>, &mut Window, &mut App) + 'static,
        on_open_settings: impl Fn(&mut Window, &mut App) + 'static,
        on_auto_detect: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            store,
            scroll: ScrollHandle::new(),
            playset_menu_open: false,
            playset_actions,
            on_open_manage: Rc::new(on_open_manage),
            on_open_settings: Rc::new(on_open_settings),
            on_auto_detect: Rc::new(on_auto_detect),
        }
    }

    fn render_category_card(
        &self,
        spec: CategoryCardSpec,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement {
        let on_open = Rc::clone(&self.on_open_manage);
        let accent_bg = if spec.has_warning {
            role_color(ColorRole::ErrorContainer, window, cx)
        } else {
            role_color(ColorRole::PrimaryContainer, window, cx)
        };
        let accent_fg = if spec.has_warning {
            role_color(ColorRole::OnErrorContainer, window, cx)
        } else {
            role_color(ColorRole::OnPrimaryContainer, window, cx)
        };
        let meta_color = if spec.has_warning {
            ColorRole::Error
        } else {
            ColorRole::OnSurfaceVariant
        };
        let category = spec.category;

        let mut footer = div()
            .flex()
            .items_baseline()
            .justify_between()
            .gap(px(8.))
            .pt(px(2.))
            .child(
                div().flex_shrink_0().child(
                    Text::title_small(spec.ratio_text)
                        .monospace(true)
                        .color(ColorRole::OnSurface),
                ),
            );
        if let Some(meta) = spec.meta_text {
            footer = footer.child(
                div()
                    .flex_shrink_0()
                    .child(Text::label_medium(meta).color(meta_color)),
            );
        }

        Card::elevated(spec.id)
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(18.))
            .gap(px(12.))
            .accessible_label(spec.title.clone())
            .on_activate(move |window, cx| {
                on_open(Some(category), window, cx);
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .child(
                        div()
                            .size(px(38.))
                            .rounded(px(12.))
                            .bg(accent_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(
                                symbol_icon_filled(spec.symbol)
                                    .size(px(19.))
                                    .color_override(accent_fg),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Text::title_medium(spec.title)
                                    .color(ColorRole::OnSurface)
                                    .truncate_to_container(),
                            )
                            .child(
                                Text::label_medium(spec.dir_label)
                                    .monospace(true)
                                    .color(ColorRole::OnSurfaceVariant),
                            ),
                    ),
            )
            .child(footer)
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (snap, startup_notices) = {
            let s = self.store.read(cx);
            (s.snapshot().clone(), s.startup_notices().to_vec())
        };
        let ov = &snap.overview;

        let skins_bytes: u64 = snap.skins.items.iter().map(|i| i.record.byte_size).sum();
        let sights_bytes: u64 = snap.sights.items.iter().map(|i| i.record.byte_size).sum();
        let enabled_loc_entries: usize = snap
            .localization
            .items
            .iter()
            .filter(|i| i.enabled)
            .map(|i| i.record.entry_count)
            .sum();
        let total_loc_entries: usize = snap
            .localization
            .items
            .iter()
            .map(|i| i.record.entry_count)
            .sum();
        let loc_entries_display = if enabled_loc_entries > 0 {
            enabled_loc_entries
        } else {
            total_loc_entries
        };

        let hero_bg = if ov.is_vanilla {
            role_color(ColorRole::SurfaceContainerHigh, window, cx)
        } else {
            role_color(ColorRole::PrimaryContainer, window, cx)
        };
        let hero_fg = if ov.is_vanilla {
            role_color(ColorRole::OnSurface, window, cx)
        } else {
            role_color(ColorRole::OnPrimaryContainer, window, cx)
        };

        let weak_menu = cx.entity().downgrade();
        let playset_menu = render_playset_menu(
            "home-playset-menu",
            ov,
            self.playset_menu_open,
            move |next, _, cx| {
                let _ = weak_menu.update(cx, |view, cx| {
                    view.playset_menu_open = next;
                    cx.notify();
                });
            },
            self.playset_actions.clone(),
            true,
            window,
            cx,
        );

        let badge_text = ov
            .game_dir
            .as_deref()
            .map(|dir| format_client_badge(dir, ov.game_version.as_deref(), &snap.settings));

        let on_detect = Rc::clone(&self.on_auto_detect);
        let on_settings = Rc::clone(&self.on_open_settings);
        let store_refresh = self.store.clone();
        let store_dismiss_notice = self.store.clone();

        let (sound_flag, loc_flag, blk_exists, blk_readonly) = match &ov.config_blk {
            Some(status) => (
                status.switches.enable_sound_mod.unwrap_or(false),
                status.switches.test_localization.unwrap_or(false),
                status.exists,
                status.is_read_only,
            ),
            None => (false, false, false, false),
        };

        let mut col = div()
            .w_full()
            .max_w(px(1080.))
            .mx_auto()
            .px(px(28.))
            .py(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.));

        // Startup recovery notices (if any)
        if !startup_notices.is_empty() {
            let combined = startup_notices
                .iter()
                .map(format_store_notice)
                .collect::<Vec<_>>()
                .join(" · ");
            col = col.child(
                Banner::new("home-startup-notice-banner", combined)
                    .tone(SemanticTone::Warning)
                    .icon(symbol_icon(Symbol::WARNING))
                    .on_dismiss(move |_, cx| {
                        store_dismiss_notice.update(cx, |s, cx| s.dismiss_startup_notices(cx));
                    }),
            );
        }

        // Running War Thunder process guard warning Banner
        if ov.game_running {
            let procs = ov.running_processes.join(", ");
            col = col.child(
                Banner::new(
                    "home-game-running-banner",
                    rust_i18n::t!("home.game_running_msg", procs = procs).into_owned(),
                )
                .title(rust_i18n::t!("home.game_running_title").into_owned())
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::WARNING))
                .action(
                    rust_i18n::t!("home.refresh_env").into_owned(),
                    move |_, cx| {
                        store_refresh.update(cx, |s, cx| s.refresh_environment(cx));
                    },
                ),
            );
        }

        // Hero War Thunder status card with Playset Dropdown Menu
        let hero_left = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(Text::headline_small("War Thunder").color_override(hero_fg))
                    .when_some(badge_text, |row, badge| {
                        row.child(
                            div()
                                .px(px(10.))
                                .py(px(3.))
                                .rounded_full()
                                .bg(role_color(ColorRole::Surface, window, cx).opacity(0.78))
                                .child(
                                    Text::label_medium(badge)
                                        .monospace(true)
                                        .color(ColorRole::OnSurface),
                                ),
                        )
                    }),
            )
            .child(if let Some(game_dir) = &ov.game_dir {
                Text::body_medium(game_dir.display().to_string())
                    .monospace(true)
                    .color_override(hero_fg.opacity(0.86))
                    .truncate_to_container()
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.))
                    .pt(px(2.))
                    .child(
                        Button::filled(
                            "home-auto-detect-btn",
                            rust_i18n::t!("home.auto_detect").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .leading_icon(symbol_icon(Symbol::SEARCH))
                        .on_activate(move |window, cx| on_detect(window, cx)),
                    )
                    .child(
                        Button::tonal(
                            "home-open-settings-btn",
                            rust_i18n::t!("home.open_settings").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .leading_icon(symbol_icon(Symbol::SETTINGS))
                        .on_activate(move |window, cx| on_settings(window, cx)),
                    )
                    .into_any_element()
            });

        col = col.child(
            Card::filled("home-hero-card")
                .shape(CornerRole::ExtraLarge.shape())
                .content_padding(LogicalEdges::all(20.))
                .gap(px(14.))
                .colors(CardColors {
                    container: Some(hero_bg),
                    content: Some(hero_fg),
                    ..CardColors::default()
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.))
                        .child(hero_left)
                        .child(div().flex_shrink_0().child(playset_menu)),
                ),
        );

        // 4 Category Summary Cards (2x2 grid)
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(14.))
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-skins",
                                category: ManageCategory::Skins,
                                symbol: Symbol::PALETTE,
                                title: rust_i18n::t!("home.stats.skins_title").into_owned(),
                                dir_label: "UserSkins/",
                                ratio_text: format!("{} / {}", ov.enabled_skins, ov.total_skins),
                                meta_text: (skins_bytes > 0).then(|| format_bytes(skins_bytes)),
                                has_warning: false,
                            },
                            window,
                            cx,
                        )))
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-sounds",
                                category: ManageCategory::Sounds,
                                symbol: Symbol::VOLUME_UP,
                                title: rust_i18n::t!("home.stats.sounds_title").into_owned(),
                                dir_label: "sound/mod/",
                                ratio_text: format!("{} / {}", ov.enabled_sounds, ov.total_sounds),
                                meta_text: (ov.sound_conflict_count > 0).then(|| {
                                    rust_i18n::t!(
                                        "home.stats.conflicts_count",
                                        count = ov.sound_conflict_count
                                    )
                                    .into_owned()
                                }),
                                has_warning: ov.sound_conflict_count > 0,
                            },
                            window,
                            cx,
                        ))),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(14.))
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-sights",
                                category: ManageCategory::Sights,
                                symbol: Symbol::CENTER_FOCUS_STRONG,
                                title: rust_i18n::t!("home.stats.sights_title").into_owned(),
                                dir_label: "UserSights/",
                                ratio_text: format!("{} / {}", ov.enabled_sights, ov.total_sights),
                                meta_text: (sights_bytes > 0).then(|| format_bytes(sights_bytes)),
                                has_warning: false,
                            },
                            window,
                            cx,
                        )))
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-loc",
                                category: ManageCategory::Localization,
                                symbol: Symbol::TRANSLATE,
                                title: rust_i18n::t!("home.stats.loc_title").into_owned(),
                                dir_label: "lang/",
                                ratio_text: format!("{} / {}", ov.enabled_locs, ov.total_locs),
                                meta_text: (loc_entries_display > 0).then(|| {
                                    rust_i18n::t!(
                                        "home.stats.entries_count",
                                        count = loc_entries_display
                                    )
                                    .into_owned()
                                }),
                                has_warning: false,
                            },
                            window,
                            cx,
                        ))),
                ),
        );

        // Bottom row: real config.blk flags + real library & deployment summary
        col = col.child(
            div()
                .w_full()
                .flex()
                .gap(px(14.))
                .child(
                    div().flex_1().min_w_0().child(
                        Card::filled("home-flags-card")
                            .shape(CornerRole::Large.shape())
                            .content_padding(LogicalEdges::all(18.))
                            .gap(px(12.))
                            .colors(CardColors {
                                container: Some(role_color(
                                    ColorRole::SurfaceContainerLow,
                                    window,
                                    cx,
                                )),
                                ..CardColors::default()
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        Text::title_small(
                                            rust_i18n::t!("home.flags_title").into_owned(),
                                        )
                                        .monospace(true)
                                        .color(ColorRole::OnSurface),
                                    )
                                    .when(blk_readonly, |row| {
                                        row.child(tonal_pill(
                                            &rust_i18n::t!("home.flag_readonly"),
                                            ColorRole::ErrorContainer,
                                            ColorRole::OnErrorContainer,
                                            false,
                                            window,
                                            cx,
                                        ))
                                    }),
                            )
                            .child(flag_row(
                                rust_i18n::t!("home.flag_sound").into_owned(),
                                blk_exists,
                                sound_flag,
                                window,
                                cx,
                            ))
                            .child(flag_row(
                                rust_i18n::t!("home.flag_loc").into_owned(),
                                blk_exists,
                                loc_flag,
                                window,
                                cx,
                            )),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Card::filled("home-library-card")
                            .shape(CornerRole::Large.shape())
                            .content_padding(LogicalEdges::all(18.))
                            .gap(px(12.))
                            .colors(CardColors {
                                container: Some(role_color(
                                    ColorRole::SurfaceContainerLow,
                                    window,
                                    cx,
                                )),
                                ..CardColors::default()
                            })
                            .child(
                                Text::title_small(rust_i18n::t!("home.library_title").into_owned())
                                    .color(ColorRole::OnSurface),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        Text::body_medium(
                                            rust_i18n::t!("home.library_size").into_owned(),
                                        )
                                        .color(ColorRole::OnSurfaceVariant),
                                    )
                                    .child(tonal_pill(
                                        &format_bytes(ov.library_total_bytes),
                                        ColorRole::SurfaceContainerHigh,
                                        ColorRole::OnSurface,
                                        true,
                                        window,
                                        cx,
                                    )),
                            )
                            .child(Divider::horizontal())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        Text::body_medium(
                                            rust_i18n::t!("home.deployed_entries").into_owned(),
                                        )
                                        .color(ColorRole::OnSurfaceVariant),
                                    )
                                    .child(tonal_pill(
                                        &ov.deployed_entry_count.to_string(),
                                        ColorRole::SurfaceContainerHigh,
                                        ColorRole::OnSurface,
                                        true,
                                        window,
                                        cx,
                                    )),
                            ),
                    ),
                ),
        );

        let _ = snap_revision(&snap);

        let content = div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(col);

        div()
            .relative()
            .size_full()
            .child(content)
            .child(Scrollbar::vertical("home-scrollbar", &self.scroll))
    }
}

fn snap_revision(snap: &AppSnapshot) -> u64 {
    snap.revision
}

fn flag_row(
    name: String,
    exists: bool,
    active: bool,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let pill = if !exists {
        tonal_pill(
            &rust_i18n::t!("home.flag_missing"),
            ColorRole::SurfaceContainerHigh,
            ColorRole::OnSurfaceVariant,
            false,
            window,
            cx,
        )
    } else if active {
        tonal_pill(
            &rust_i18n::t!("home.flag_on"),
            ColorRole::SecondaryContainer,
            ColorRole::OnSecondaryContainer,
            false,
            window,
            cx,
        )
    } else {
        tonal_pill(
            &rust_i18n::t!("home.flag_off"),
            ColorRole::SurfaceContainerHigh,
            ColorRole::OnSurfaceVariant,
            false,
            window,
            cx,
        )
    };

    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            Text::body_medium(name)
                .monospace(true)
                .color(ColorRole::OnSurfaceVariant),
        )
        .child(pill)
}

fn format_client_badge(game_dir: &Path, version: Option<&str>, settings: &SettingsSlice) -> String {
    let source_label = settings
        .discovered_installations
        .iter()
        .find(|inst| inst.root == game_dir)
        .map(|inst| format!("{:?}", inst.source))
        .or_else(|| {
            settings
                .settings
                .known_game_dirs
                .iter()
                .find(|rec| rec.path == game_dir)
                .map(|rec| format!("{:?}", rec.source))
        });

    let localized_source = match source_label.as_deref() {
        Some("Steam") => rust_i18n::t!("home.source.steam").into_owned(),
        Some("Gaijin") | Some("GaijinLauncher") => rust_i18n::t!("home.source.gaijin").into_owned(),
        Some("Epic") => rust_i18n::t!("home.source.epic").into_owned(),
        _ => rust_i18n::t!("home.source.manual").into_owned(),
    };

    match version {
        Some(ver) if !ver.trim().is_empty() => format!("{localized_source} · v{ver}"),
        _ => localized_source,
    }
}
