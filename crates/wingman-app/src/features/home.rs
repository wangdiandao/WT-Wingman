//! Home dashboard view displaying live War Thunder environment status, Playset dropdown switcher,
//! 3x2 real category summary cards (all 6 managed resource types), and real `config.blk` + library status.

use std::path::Path;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    Role, ScrollHandle, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::foundation::{apply_corner_shape, current_material_theme};
use gpui_material::theme::{ColorRole, CornerRole, LogicalEdges};
use gpui_material::{
    Banner, Button, Card, CardColors, ControlBorder, ControlSize, Dialog, DialogState, Divider,
    Scrollbar, SemanticTone, Text,
};
use gpui_material_symbols::Symbol;
use wingman_core::AppSnapshot;

use crate::components::playset_menu::{
    PlaysetMenuActions, PlaysetMenuOptions, render_playset_menu,
};
use crate::components::tonal_pill;
use crate::icons::{symbol_icon, symbol_icon_filled};
use crate::store::{
    AppStore, ManageCategory, format_bytes, format_core_error, format_store_notice,
    lock_and_run_for_manage,
};
use crate::theme::{hero_card_palette, role_color, warning_dot_color};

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
    restore_backup_dialog: Option<Entity<DialogState>>,
    launching_game: bool,
    restoring_backup: bool,
    action_banner: Option<(SemanticTone, String)>,
}

struct CategoryCardSpec {
    id: &'static str,
    category: ManageCategory,
    symbol: Symbol,
    title: String,
    dir_label: &'static str,
    ratio_text: String,
    meta_text: Option<String>,
    badge_bg: ColorRole,
    badge_fg: ColorRole,
    bar_fill: ColorRole,
    active_ratio: f32,
    show_warning_dot: bool,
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
            restore_backup_dialog: None,
            launching_game: false,
            restoring_backup: false,
            action_banner: None,
        }
    }

    fn run_launch_war_thunder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.launching_game {
            return;
        }
        let core = self.store.read(cx).core_handle();
        self.launching_game = true;
        self.action_banner = None;
        cx.notify();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard.launch_war_thunder().map_err(Box::new)
                })
                .await;

            let _ = weak.update(cx, |view, cx| {
                view.launching_game = false;
                if let Err(err) = res {
                    view.action_banner = Some((SemanticTone::Danger, format_core_error(&err)));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_restore_config_blk_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restoring_backup {
            return;
        }
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        self.restoring_backup = true;
        self.action_banner = None;
        cx.notify();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.restore_config_blk_backup().map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|_window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.restoring_backup = false;
                    view.action_banner = Some(match res {
                        Ok(()) => (
                            SemanticTone::Success,
                            rust_i18n::t!("home.restore_backup_done").into_owned(),
                        ),
                        Err(err) => (SemanticTone::Danger, format_core_error(&err)),
                    });
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn render_category_card(
        &self,
        spec: CategoryCardSpec,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement {
        let on_open = Rc::clone(&self.on_open_manage);
        let accent_bg = role_color(spec.badge_bg, window, cx);
        let accent_fg = role_color(spec.badge_fg, window, cx);
        let bar_track = role_color(ColorRole::SurfaceContainerHighest, window, cx);
        let bar_fill = role_color(spec.bar_fill, window, cx);
        let warn_dot = warning_dot_color(window, cx);
        let card_surface = role_color(ColorRole::SurfaceContainerLow, window, cx);
        let category = spec.category;
        let clamped_ratio = spec.active_ratio.clamp(0.0, 1.0);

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
                div().flex_shrink_0().child(
                    Text::label_medium(meta)
                        .id(gpui::SharedString::from(format!("{}-meta", spec.id)))
                        .color(ColorRole::OnSurfaceVariant),
                ),
            );
        }

        Card::elevated(spec.id)
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(10.))
            .accessible_label(spec.title.clone())
            .on_activate(move |window, cx| {
                on_open(Some(category), window, cx);
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_w_0()
                    .child(
                        div()
                            .relative()
                            .size(px(36.))
                            .rounded(px(10.))
                            .bg(accent_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(
                                symbol_icon_filled(spec.symbol)
                                    .size(px(18.))
                                    .color_override(accent_fg),
                            )
                            .when(spec.show_warning_dot, |badge| {
                                badge.child(
                                    div()
                                        .id(gpui::SharedString::from(format!(
                                            "{}-warn-dot",
                                            spec.id
                                        )))
                                        .absolute()
                                        .top(px(-2.))
                                        .right(px(-2.))
                                        .size(px(9.))
                                        .rounded_full()
                                        .bg(warn_dot)
                                        .border_2()
                                        .border_color(card_surface)
                                        .test_support(),
                                )
                            }),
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
                                    .color(ColorRole::OnSurfaceVariant)
                                    .truncate_to_container(),
                            ),
                    ),
            )
            .child(footer)
            .child(
                div()
                    .w_full()
                    .h(px(3.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(bar_track)
                    .when(clamped_ratio > 0.0, |track| {
                        track.child(
                            div()
                                .h_full()
                                .w(gpui::relative(clamped_ratio))
                                .rounded_full()
                                .bg(bar_fill.opacity(0.85)),
                        )
                    }),
            )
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
        let sounds_bytes: u64 = snap.sounds.items.iter().map(|i| i.record.byte_size).sum();
        let sights_bytes: u64 = snap.sights.items.iter().map(|i| i.record.byte_size).sum();
        let hangars_bytes: u64 = snap.hangars.items.iter().map(|i| i.record.byte_size).sum();
        let missions_bytes: u64 = snap.missions.items.iter().map(|i| i.record.byte_size).sum();

        let hero_palette = hero_card_palette(ov.game_running, ov.game_dir.is_some(), window, cx);
        let hero_bg = hero_palette.container;
        let hero_fg = hero_palette.content;
        let version_pill_bg = hero_palette.version_pill_bg;
        let version_pill_fg = hero_palette.version_pill_fg;
        let hero_status_accent = hero_palette.status_accent;
        let hero_border = hero_palette.border;

        if ov.game_running && self.playset_menu_open {
            self.playset_menu_open = false;
        }
        let game_running = ov.game_running;
        let weak_menu = cx.entity().downgrade();
        let playset_menu = render_playset_menu(
            "home-playset-menu",
            ov,
            self.playset_menu_open && !game_running,
            move |next, _, cx| {
                if game_running {
                    return;
                }
                let _ = weak_menu.update(cx, |view, cx| {
                    view.playset_menu_open = next;
                    cx.notify();
                });
            },
            self.playset_actions.clone(),
            PlaysetMenuOptions {
                selected_playset_id: ov.active_playset_id.as_deref(),
                on_hero_surface: true,
                disabled: game_running,
                lock_active_playset: false,
            },
            window,
            cx,
        );

        let version_badge = format_version_badge(ov.game_version.as_deref());

        let on_detect = Rc::clone(&self.on_auto_detect);
        let on_settings = Rc::clone(&self.on_open_settings);
        let store_dismiss_notice = self.store.clone();

        let (sound_flag, loc_flag, blk_exists, blk_readonly, blk_has_backup) = match &ov.config_blk
        {
            Some(status) => (
                status.switches.enable_sound_mod.unwrap_or(false),
                status.switches.test_localization.unwrap_or(false),
                status.exists,
                status.is_read_only,
                status.has_backup,
            ),
            None => (false, false, false, false, false),
        };
        let restore_dialog_state = self
            .restore_backup_dialog
            .get_or_insert_with(|| cx.new(DialogState::new))
            .clone();
        let hangar_blk_value = ov
            .hangar_blk
            .as_deref()
            .or_else(|| ov.config_blk.as_ref().and_then(|s| s.hangar_blk.as_deref()));

        let mut col = div()
            .w_full()
            .max_w(px(1120.))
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

        // Transient launch / config.blk restore feedback banner (if any)
        if let Some((tone, ref msg)) = self.action_banner {
            let weak_dismiss = cx.entity().downgrade();
            let icon = match tone {
                SemanticTone::Danger => Symbol::ERROR,
                SemanticTone::Success => Symbol::CHECK_CIRCLE,
                _ => Symbol::INFO,
            };
            col = col.child(
                Banner::new("home-action-feedback-banner", msg.clone())
                    .tone(tone)
                    .icon(symbol_icon(icon))
                    .on_dismiss(move |_, cx| {
                        let _ = weak_dismiss.update(cx, |view, cx| {
                            view.action_banner = None;
                            cx.notify();
                        });
                    }),
            );
        }

        // Hero War Thunder status card with version-only pill (no install path, no source prefix)
        // and right-aligned Playset Dropdown Menu; container tone & left status bar reflect live
        // game running state.
        let mut hero_left = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.))
                    .when_some(hero_status_accent, |row, accent| {
                        row.child(
                            div()
                                .id("home-hero-running-dot")
                                .size(px(9.))
                                .rounded_full()
                                .bg(accent)
                                .flex_shrink_0()
                                .test_support(),
                        )
                    })
                    .child(Text::headline_small("War Thunder").color_override(hero_fg))
                    .when_some(version_badge, |row, badge| {
                        row.child(
                            div()
                                .id("home-hero-version-pill")
                                .px(px(10.))
                                .py(px(3.))
                                .rounded_full()
                                .bg(version_pill_bg)
                                .child(
                                    Text::label_medium(badge)
                                        .id("home-hero-version-text")
                                        .monospace(true)
                                        .color_override(version_pill_fg),
                                ),
                        )
                    }),
            );

        if ov.game_dir.is_none() {
            hero_left = hero_left.child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.))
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
                    ),
            );
        }

        col = col.child(
            Card::filled("home-hero-card")
                .shape(CornerRole::ExtraLarge.shape())
                .content_padding(LogicalEdges::all(20.))
                .gap(px(14.))
                .when_some(hero_border, |card, border_color| {
                    card.border(ControlBorder {
                        width: px(1.),
                        color: border_color,
                    })
                })
                .colors(CardColors {
                    container: Some(hero_bg),
                    content: Some(hero_fg),
                    ..CardColors::default()
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .when_some(hero_status_accent, |row, accent| {
                                    row.child(
                                        div()
                                            .id("home-hero-running-bar")
                                            .w(px(4.))
                                            .h(px(32.))
                                            .rounded_full()
                                            .bg(accent)
                                            .flex_shrink_0()
                                            .test_support(),
                                    )
                                })
                                .child(hero_left),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .flex_shrink_0()
                                .child({
                                    let weak_launch = cx.entity().downgrade();
                                    let launch_disabled = ov.game_running
                                        || ov.game_dir.is_none()
                                        || self.launching_game;
                                    Button::filled(
                                        "home-launch-game-btn",
                                        rust_i18n::t!("home.launch_game").into_owned(),
                                    )
                                    .size(ControlSize::Small)
                                    .leading_icon(symbol_icon(Symbol::PLAY_ARROW))
                                    .disabled(launch_disabled)
                                    .loading(self.launching_game)
                                    .on_activate(
                                        move |window, cx| {
                                            let _ = weak_launch.update(cx, |view, cx| {
                                                view.run_launch_war_thunder(window, cx);
                                            });
                                        },
                                    )
                                })
                                .child(playset_menu),
                        ),
                ),
        );

        let ratio = |enabled: usize, total: usize| -> f32 {
            if total == 0 {
                0.0
            } else {
                enabled as f32 / total as f32
            }
        };
        let loc_ratio = if ov.loc_modified_entries > 0 {
            1.0
        } else {
            0.0
        };

        // 6 Category Summary Cards (3x2 balanced Bento grid with differentiated M3 tonal badges)
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-skins",
                                category: ManageCategory::Skins,
                                symbol: Symbol::PALETTE,
                                title: rust_i18n::t!("home.stats.skins_title").into_owned(),
                                dir_label: "UserSkins/",
                                ratio_text: format!("{} / {}", ov.enabled_skins, ov.total_skins),
                                meta_text: (skins_bytes > 0).then(|| format_bytes(skins_bytes)),
                                badge_bg: ColorRole::PrimaryContainer,
                                badge_fg: ColorRole::OnPrimaryContainer,
                                bar_fill: ColorRole::Primary,
                                active_ratio: ratio(ov.enabled_skins, ov.total_skins),
                                show_warning_dot: false,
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
                                meta_text: (sounds_bytes > 0).then(|| format_bytes(sounds_bytes)),
                                badge_bg: ColorRole::SecondaryContainer,
                                badge_fg: ColorRole::OnSecondaryContainer,
                                bar_fill: ColorRole::Primary,
                                active_ratio: ratio(ov.enabled_sounds, ov.total_sounds),
                                show_warning_dot: !ov.is_vanilla && ov.sound_conflict_count > 0,
                            },
                            window,
                            cx,
                        )))
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-sights",
                                category: ManageCategory::Sights,
                                symbol: Symbol::CENTER_FOCUS_STRONG,
                                title: rust_i18n::t!("home.stats.sights_title").into_owned(),
                                dir_label: "UserSights/",
                                ratio_text: format!("{} / {}", ov.enabled_sights, ov.total_sights),
                                meta_text: (sights_bytes > 0).then(|| format_bytes(sights_bytes)),
                                badge_bg: ColorRole::PrimaryContainer,
                                badge_fg: ColorRole::OnPrimaryContainer,
                                bar_fill: ColorRole::Primary,
                                active_ratio: ratio(ov.enabled_sights, ov.total_sights),
                                show_warning_dot: false,
                            },
                            window,
                            cx,
                        ))),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(12.))
                        .child(
                            div().flex_1().min_w_0().child(
                                self.render_category_card(
                                    CategoryCardSpec {
                                        id: "home-cat-loc",
                                        category: ManageCategory::Localization,
                                        symbol: Symbol::TRANSLATE,
                                        title: rust_i18n::t!("home.stats.loc_title").into_owned(),
                                        dir_label: "lang/",
                                        ratio_text: rust_i18n::t!(
                                            "home.stats.loc_edits",
                                            count = ov.loc_modified_entries
                                        )
                                        .into_owned(),
                                        meta_text: (ov.loc_modified_files > 0).then(|| {
                                            rust_i18n::t!(
                                                "home.stats.loc_files",
                                                count = ov.loc_modified_files
                                            )
                                            .into_owned()
                                        }),
                                        badge_bg: ColorRole::SecondaryContainer,
                                        badge_fg: ColorRole::OnSecondaryContainer,
                                        bar_fill: ColorRole::Primary,
                                        active_ratio: loc_ratio,
                                        show_warning_dot: false,
                                    },
                                    window,
                                    cx,
                                ),
                            ),
                        )
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-hangars",
                                category: ManageCategory::Hangars,
                                symbol: Symbol::WAREHOUSE,
                                title: rust_i18n::t!("home.stats.hangars_title").into_owned(),
                                dir_label: "hangarBlk",
                                ratio_text: format!(
                                    "{} / {}",
                                    ov.hangars_enabled, ov.hangars_total
                                ),
                                meta_text: (hangars_bytes > 0).then(|| format_bytes(hangars_bytes)),
                                badge_bg: ColorRole::TertiaryContainer,
                                badge_fg: ColorRole::OnTertiaryContainer,
                                bar_fill: ColorRole::Tertiary,
                                active_ratio: if ov.hangars_enabled > 0 { 1.0 } else { 0.0 },
                                show_warning_dot: false,
                            },
                            window,
                            cx,
                        )))
                        .child(div().flex_1().min_w_0().child(self.render_category_card(
                            CategoryCardSpec {
                                id: "home-cat-missions",
                                category: ManageCategory::Missions,
                                symbol: Symbol::FLAG,
                                title: rust_i18n::t!("home.stats.missions_title").into_owned(),
                                dir_label: "UserMissions/",
                                ratio_text: format!(
                                    "{} / {}",
                                    ov.missions_enabled, ov.missions_total
                                ),
                                meta_text:
                                    (missions_bytes > 0).then(|| format_bytes(missions_bytes)),
                                badge_bg: ColorRole::TertiaryContainer,
                                badge_fg: ColorRole::OnTertiaryContainer,
                                bar_fill: ColorRole::Tertiary,
                                active_ratio: ratio(ov.missions_enabled, ov.missions_total),
                                show_warning_dot: false,
                            },
                            window,
                            cx,
                        ))),
                ),
        );

        // Bottom row: real config.blk flags + real library & deployment summary.
        // Rendered as stretched Material filled surface containers (matching Card::filled
        // SurfaceContainerLow / CornerRole::Large tokens) so both cards always share equal
        // height and aligned bottom edges under flex `items_stretch()`.
        col = col.child(
            div()
                .w_full()
                .flex()
                .items_stretch()
                .gap(px(14.))
                .child(
                    summary_surface_card("home-flags-card", window, cx)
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
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .flex_shrink_0()
                                        .when(blk_readonly, |row| {
                                            row.child(tonal_pill(
                                                &rust_i18n::t!("home.flag_readonly"),
                                                ColorRole::ErrorContainer,
                                                ColorRole::OnErrorContainer,
                                                false,
                                                window,
                                                cx,
                                            ))
                                        })
                                        .when(blk_has_backup, |row| {
                                            let dialog_open = restore_dialog_state.clone();
                                            let restore_disabled =
                                                ov.game_running || self.restoring_backup;
                                            row.child(
                                                Button::outlined(
                                                    "home-restore-backup-btn",
                                                    rust_i18n::t!("home.restore_backup_btn")
                                                        .into_owned(),
                                                )
                                                .size(ControlSize::ExtraSmall)
                                                .leading_icon(symbol_icon(Symbol::RESTORE))
                                                .disabled(restore_disabled)
                                                .loading(self.restoring_backup)
                                                .on_activate(move |window, cx| {
                                                    dialog_open.update(cx, |d, cx| {
                                                        d.open(window, cx);
                                                    });
                                                }),
                                            )
                                        }),
                                ),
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
                        ))
                        .child(flag_hangar_row(
                            rust_i18n::t!("home.flag_hangar").into_owned(),
                            blk_exists,
                            hangar_blk_value,
                            window,
                            cx,
                        ))
                        .test_support(),
                )
                .child(
                    summary_surface_card("home-library-card", window, cx)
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
                        )
                        .test_support(),
                ),
        );

        let _ = snap_revision(&snap);

        let content = div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(col);

        let weak_restore = cx.entity().downgrade();
        let restore_dialog = Dialog::new(
            "home-restore-backup-dialog",
            &restore_dialog_state,
            rust_i18n::t!("home.restore_backup_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::RESTORE).size(px(24.)))
        .description(rust_i18n::t!("home.restore_backup_desc").into_owned())
        .confirm_tone(SemanticTone::Warning)
        .on_confirm(
            rust_i18n::t!("home.restore_backup_confirm").into_owned(),
            move |window, cx| {
                let _ = weak_restore.update(cx, |view, cx| {
                    view.run_restore_config_blk_backup(window, cx);
                });
            },
        );

        div()
            .relative()
            .size_full()
            .child(content)
            .child(Scrollbar::vertical("home-scrollbar", &self.scroll))
            .child(restore_dialog)
    }
}

fn summary_surface_card(id: &'static str, window: &Window, cx: &App) -> gpui::Stateful<gpui::Div> {
    let theme = current_material_theme(window, cx);
    apply_corner_shape(
        div()
            .id(id)
            .role(Role::Group)
            .accessibility_id(id)
            .flex_1()
            .min_w_0()
            .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
            .text_color(role_color(ColorRole::OnSurface, window, cx))
            .overflow_hidden()
            .p(px(19.))
            .flex()
            .flex_col()
            .gap(px(12.)),
        CornerRole::Large.shape(),
        theme.layout.direction,
    )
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

fn flag_hangar_row(
    name: String,
    exists: bool,
    hangar_blk: Option<&str>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let active_name = hangar_blk
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            Path::new(raw)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| raw.to_owned())
        });

    let (pill_label, bg_role, fg_role, monospace) = if !exists {
        (
            rust_i18n::t!("home.flag_missing").into_owned(),
            ColorRole::SurfaceContainerHigh,
            ColorRole::OnSurfaceVariant,
            false,
        )
    } else if let Some(filename) = active_name {
        (
            filename,
            ColorRole::SecondaryContainer,
            ColorRole::OnSecondaryContainer,
            true,
        )
    } else {
        (
            rust_i18n::t!("home.flag_default").into_owned(),
            ColorRole::SurfaceContainerHigh,
            ColorRole::OnSurfaceVariant,
            false,
        )
    };

    let pill = div()
        .id("home-flag-hangar-pill")
        .px(px(10.))
        .py(px(3.))
        .rounded_full()
        .bg(role_color(bg_role, window, cx))
        .flex_shrink_0()
        .child(
            Text::label_medium(pill_label)
                .id("home-flag-hangar-value")
                .monospace(monospace)
                .color(fg_role)
                .truncate(px(200.)),
        );

    div()
        .id("home-flag-hangar-row")
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            Text::body_medium(name)
                .id("home-flag-hangar-label")
                .monospace(true)
                .color(ColorRole::OnSurfaceVariant),
        )
        .child(pill)
}

/// Formats the Home hero version pill with **only** the game version (e.g. `v2.63.0.21`),
/// never prefixing client source labels (`Steam`, `Gaijin`, `Epic`, `Manual`).
/// Returns `None` when no version string is available.
pub fn format_version_badge(version: Option<&str>) -> Option<String> {
    let trimmed = version?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('v') || trimmed.starts_with('V') {
        Some(trimmed.to_owned())
    } else {
        Some(format!("v{trimmed}"))
    }
}
