//! Minimal Home dashboard view (no redundant page headline or Manage CTA).

use std::rc::Rc;

use gpui::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::{ColorRole, CornerRole, CornerShape, LogicalEdges, TypeRole};
use gpui_material::{Card, CardColors, Chip, Divider, Scrollbar, Switch, Text};
use gpui_material_symbols::Symbol;

use crate::icons::symbol_icon_filled;
use crate::mock::{ManageCategory, MockLoadout, MockStore};
use crate::theme::role_color;

type OpenManageFn = Rc<dyn Fn(Option<ManageCategory>, &mut Window, &mut App)>;
type ToastFn = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// Home dashboard view.
pub struct HomeView {
    store: Entity<MockStore>,
    scroll: ScrollHandle,
    on_open_manage: OpenManageFn,
    on_toast: ToastFn,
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
        store: Entity<MockStore>,
        on_open_manage: impl Fn(Option<ManageCategory>, &mut Window, &mut App) + 'static,
        on_toast: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            store,
            scroll: ScrollHandle::new(),
            on_open_manage: Rc::new(on_open_manage),
            on_toast: Rc::new(on_toast),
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
        let snap = self.store.read(cx).clone();
        let (skins_on, skins_total) = snap.category_counts(ManageCategory::Skins);
        let (sounds_on, sounds_total) = snap.category_counts(ManageCategory::Sounds);
        let (sights_on, sights_total) = snap.category_counts(ManageCategory::Sights);
        let (loc_on, loc_total) = snap.category_counts(ManageCategory::Localization);
        let conflict_count = snap.distinct_bank_conflict_count();
        let skins_mb = snap.active_skins_size_mb();
        let loc_entries = snap.active_loc_entries();
        let sound_flag = snap.sound_mod_flag_active();
        let loc_flag = snap.localization_flag_active();

        let store_vanilla = self.store.clone();
        let toast_vanilla = Rc::clone(&self.on_toast);
        let store_loadout_hist = self.store.clone();
        let toast_loadout_hist = Rc::clone(&self.on_toast);
        let store_loadout_voice = self.store.clone();
        let toast_loadout_voice = Rc::clone(&self.on_toast);

        let hero_bg = if snap.vanilla_mode {
            role_color(ColorRole::SurfaceContainerHigh, window, cx)
        } else {
            role_color(ColorRole::PrimaryContainer, window, cx)
        };
        let hero_fg = if snap.vanilla_mode {
            role_color(ColorRole::OnSurface, window, cx)
        } else {
            role_color(ColorRole::OnPrimaryContainer, window, cx)
        };

        let flag_pill = |active: bool, window: &Window, cx: &App| {
            let (bg, fg, label) = if active {
                (
                    role_color(ColorRole::SecondaryContainer, window, cx),
                    role_color(ColorRole::OnSecondaryContainer, window, cx),
                    rust_i18n::t!("home.flag_on").into_owned(),
                )
            } else {
                (
                    role_color(ColorRole::SurfaceContainerHigh, window, cx),
                    role_color(ColorRole::OnSurfaceVariant, window, cx),
                    rust_i18n::t!("home.flag_off").into_owned(),
                )
            };
            div()
                .px(px(10.))
                .py(px(3.))
                .rounded(px(999.))
                .bg(bg)
                .child(Text::label_medium(label).color_override(fg))
        };

        let content = div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .w_full()
                    .max_w(px(1080.))
                    .mx_auto()
                    .px(px(28.))
                    .py(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    // Hero War Thunder status card
                    .child(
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
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(10.))
                                                    .child(
                                                        Text::headline_small("War Thunder")
                                                            .color_override(hero_fg),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(10.))
                                                            .py(px(3.))
                                                            .rounded(px(999.))
                                                            .bg(role_color(
                                                                ColorRole::Surface,
                                                                window,
                                                                cx,
                                                            )
                                                            .opacity(0.75))
                                                            .child(
                                                                Text::label_medium(format!(
                                                                    "{} · v{}",
                                                                    rust_i18n::t!(
                                                                        "home.client_badge"
                                                                    ),
                                                                    snap.game_version
                                                                ))
                                                                .monospace(true)
                                                                .color(ColorRole::OnSurface),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                Text::body_medium(snap.game_path)
                                                    .monospace(true)
                                                    .color_override(hero_fg.opacity(0.84))
                                                    .truncate_to_container(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(12.))
                                            .px(px(14.))
                                            .py(px(10.))
                                            .rounded(px(16.))
                                            .bg(role_color(ColorRole::Surface, window, cx)
                                                .opacity(0.78))
                                            .flex_shrink_0()
                                            .child(
                                                Text::label_large(
                                                    rust_i18n::t!("home.vanilla_label")
                                                        .into_owned(),
                                                )
                                                .color(ColorRole::OnSurface),
                                            )
                                            .child(
                                                Switch::new(
                                                    "home-vanilla-switch",
                                                    rust_i18n::t!("home.vanilla_label")
                                                        .into_owned(),
                                                    snap.vanilla_mode,
                                                )
                                                .show_label(false)
                                                .on_change(move |checked, window, cx| {
                                                    store_vanilla.update(cx, |s, cx| {
                                                        s.vanilla_mode = checked;
                                                        cx.notify();
                                                    });
                                                    let msg = if checked {
                                                        rust_i18n::t!("home.vanilla_toggled_on")
                                                            .into_owned()
                                                    } else {
                                                        rust_i18n::t!("home.vanilla_toggled_off")
                                                            .into_owned()
                                                    };
                                                    toast_vanilla(msg.into(), window, cx);
                                                }),
                                            ),
                                    ),
                            ),
                    )
                    // 4 Category Summary Cards (2x2 grid)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .gap(px(14.))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            self.render_category_card(
                                                CategoryCardSpec {
                                                    id: "home-cat-skins",
                                                    category: ManageCategory::Skins,
                                                    symbol: Symbol::PALETTE,
                                                    title: rust_i18n::t!("home.stats.skins_title")
                                                        .into_owned(),
                                                    dir_label: "UserSkins/",
                                                    ratio_text: format!(
                                                        "{skins_on} / {skins_total}"
                                                    ),
                                                    meta_text: Some(format!(
                                                        "{:.2} GB",
                                                        f64::from(skins_mb) / 1024.0
                                                    )),
                                                    has_warning: false,
                                                },
                                                window,
                                                cx,
                                            ),
                                        ),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            self.render_category_card(
                                                CategoryCardSpec {
                                                    id: "home-cat-sounds",
                                                    category: ManageCategory::Sounds,
                                                    symbol: Symbol::VOLUME_UP,
                                                    title: rust_i18n::t!("home.stats.sounds_title")
                                                        .into_owned(),
                                                    dir_label: "sound/mod/",
                                                    ratio_text: format!(
                                                        "{sounds_on} / {sounds_total}"
                                                    ),
                                                    meta_text: (conflict_count > 0).then(|| {
                                                        rust_i18n::t!(
                                                            "home.stats.conflicts_count",
                                                            count = conflict_count
                                                        )
                                                        .into_owned()
                                                    }),
                                                    has_warning: conflict_count > 0,
                                                },
                                                window,
                                                cx,
                                            ),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .gap(px(14.))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            self.render_category_card(
                                                CategoryCardSpec {
                                                    id: "home-cat-sights",
                                                    category: ManageCategory::Sights,
                                                    symbol: Symbol::CENTER_FOCUS_STRONG,
                                                    title: rust_i18n::t!("home.stats.sights_title")
                                                        .into_owned(),
                                                    dir_label: "UserSights/",
                                                    ratio_text: format!(
                                                        "{sights_on} / {sights_total}"
                                                    ),
                                                    meta_text: None,
                                                    has_warning: false,
                                                },
                                                window,
                                                cx,
                                            ),
                                        ),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            self.render_category_card(
                                                CategoryCardSpec {
                                                    id: "home-cat-loc",
                                                    category: ManageCategory::Localization,
                                                    symbol: Symbol::TRANSLATE,
                                                    title: rust_i18n::t!("home.stats.loc_title")
                                                        .into_owned(),
                                                    dir_label: "lang/",
                                                    ratio_text: format!("{loc_on} / {loc_total}"),
                                                    meta_text: Some(
                                                        rust_i18n::t!(
                                                            "home.stats.entries_count",
                                                            count = loc_entries
                                                        )
                                                        .into_owned(),
                                                    ),
                                                    has_warning: false,
                                                },
                                                window,
                                                cx,
                                            ),
                                        ),
                                    ),
                            ),
                    )
                    // Bottom row: config.blk flags + quick loadout & recent sync activity
                    .child(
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
                                                .justify_between()
                                                .child(
                                                    Text::body_medium(
                                                        rust_i18n::t!("home.flag_sound")
                                                            .into_owned(),
                                                    )
                                                    .monospace(true)
                                                    .color(ColorRole::OnSurfaceVariant),
                                                )
                                                .child(flag_pill(sound_flag, window, cx)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    Text::body_medium(
                                                        rust_i18n::t!("home.flag_loc").into_owned(),
                                                    )
                                                    .monospace(true)
                                                    .color(ColorRole::OnSurfaceVariant),
                                                )
                                                .child(flag_pill(loc_flag, window, cx)),
                                        )
                                        .child(Divider::horizontal())
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.))
                                                .child(
                                                    Text::label_large(
                                                        rust_i18n::t!("home.loadout_title")
                                                            .into_owned(),
                                                    )
                                                    .color(ColorRole::OnSurface),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(8.))
                                                        .child(
                                                            Chip::filter(
                                                                "loadout-historical",
                                                                rust_i18n::t!(
                                                                    "home.loadout_historical"
                                                                )
                                                                .into_owned(),
                                                            )
                                                            .tonal(true)
                                                            .selected(
                                                                snap.loadout
                                                                    == MockLoadout::Historical,
                                                            )
                                                            .on_change(move |_, window, cx| {
                                                                store_loadout_hist.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.apply_loadout(
                                                                            MockLoadout::Historical,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                );
                                                                let name = rust_i18n::t!(
                                                                    "home.loadout_historical"
                                                                )
                                                                .into_owned();
                                                                toast_loadout_hist(
                                                                    rust_i18n::t!(
                                                                        "home.loadout_switched",
                                                                        name = name
                                                                    )
                                                                    .into_owned()
                                                                    .into(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            }),
                                                        )
                                                        .child(
                                                            Chip::filter(
                                                                "loadout-voice",
                                                                rust_i18n::t!("home.loadout_anime")
                                                                    .into_owned(),
                                                            )
                                                            .tonal(true)
                                                            .selected(
                                                                snap.loadout
                                                                    == MockLoadout::VoiceCombo,
                                                            )
                                                            .on_change(move |_, window, cx| {
                                                                store_loadout_voice.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.apply_loadout(
                                                                            MockLoadout::VoiceCombo,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                );
                                                                let name = rust_i18n::t!(
                                                                    "home.loadout_anime"
                                                                )
                                                                .into_owned();
                                                                toast_loadout_voice(
                                                                    rust_i18n::t!(
                                                                        "home.loadout_switched",
                                                                        name = name
                                                                    )
                                                                    .into_owned()
                                                                    .into(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            }),
                                                        ),
                                                ),
                                        ),
                                ),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Card::filled("home-activity-card")
                                        .shape(CornerShape::Radii([16., 16., 16., 16.]))
                                        .content_padding(LogicalEdges::all(18.))
                                        .gap(px(10.))
                                        .colors(CardColors {
                                            container: Some(role_color(
                                                ColorRole::SurfaceContainerLow,
                                                window,
                                                cx,
                                            )),
                                            ..CardColors::default()
                                        })
                                        .child(
                                            Text::title_small(
                                                rust_i18n::t!("home.activity_title").into_owned(),
                                            )
                                            .color(ColorRole::OnSurface),
                                        )
                                        .child(activity_row(
                                            "14:22",
                                            rust_i18n::t!("home.activity_1").into_owned(),
                                            window,
                                            cx,
                                        ))
                                        .child(activity_row(
                                            "14:21",
                                            rust_i18n::t!("home.activity_2").into_owned(),
                                            window,
                                            cx,
                                        ))
                                        .child(activity_row(
                                            "14:18",
                                            rust_i18n::t!("home.activity_3").into_owned(),
                                            window,
                                            cx,
                                        )),
                                ),
                            ),
                    ),
            );

        div()
            .relative()
            .size_full()
            .child(content)
            .child(Scrollbar::vertical("home-scrollbar", &self.scroll))
    }
}

fn activity_row(time: &'static str, text: String, window: &Window, cx: &App) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .py(px(4.))
        .child(
            div()
                .px(px(7.))
                .py(px(2.))
                .rounded(px(6.))
                .bg(role_color(ColorRole::SurfaceContainerHigh, window, cx))
                .flex_shrink_0()
                .child(
                    Text::new(time)
                        .role(TypeRole::LabelSmall)
                        .monospace(true)
                        .color(ColorRole::OnSurfaceVariant),
                ),
        )
        .child(
            Text::body_small(text)
                .color(ColorRole::OnSurfaceVariant)
                .truncate_to_container(),
        )
}
