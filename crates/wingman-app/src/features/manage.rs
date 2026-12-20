//! Manage feature view with connected pill `ButtonGroup` category switcher
//! (`Skins` / `Sounds` / `Sights` / `Localization`) and minimalist 2-column Material 3 `Card` grids.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::{ColorRole, CornerRole, LogicalEdges, TypeRole};
use gpui_material::{
    Banner, Button, ButtonGroup, ButtonGroupItem, ButtonGroupSelection, ButtonGroupWidth, Card,
    CardColors, Chip, ControlSize, EmptyView, IconButton, Scrollbar, SemanticTone, Switch, Text,
};
use gpui_material_symbols::Symbol;

use crate::icons::symbol_icon;
use crate::mock::{
    ManageCategory, MockLocOverlay, MockSight, MockSkin, MockSoundMod, MockStore, StatusFilter,
};
use crate::theme::role_color;

type ToastFn = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// Mod management workspace with top pill switcher and minimalist Card grids.
pub struct ManageView {
    store: Entity<MockStore>,
    category: ManageCategory,
    filter: StatusFilter,
    scroll: ScrollHandle,
    on_toast: ToastFn,
}

impl ManageView {
    /// Creates a new Manage view starting on `initial_category`.
    pub fn new(
        store: Entity<MockStore>,
        initial_category: ManageCategory,
        on_toast: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            store,
            category: initial_category,
            filter: StatusFilter::All,
            scroll: ScrollHandle::new(),
            on_toast: Rc::new(on_toast),
        }
    }

    /// Programmatically switches the active top category (e.g. from Home summary cards).
    pub fn set_category(&mut self, category: ManageCategory, cx: &mut Context<Self>) {
        if self.category != category {
            self.category = category;
            self.filter = StatusFilter::All;
            cx.notify();
        }
    }

    /// Connected Material 3 pill `ButtonGroup` with spring sliding indicator (matching Verve).
    fn render_category_switcher(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let items = [
            ButtonGroupItem::new(
                ManageCategory::Skins.as_id(),
                rust_i18n::t!("manage.tabs.skins").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Sounds.as_id(),
                rust_i18n::t!("manage.tabs.sounds").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Sights.as_id(),
                rust_i18n::t!("manage.tabs.sights").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Localization.as_id(),
                rust_i18n::t!("manage.tabs.localization").into_owned(),
            ),
        ];

        let group = ButtonGroup::connected(
            "manage-category-group",
            rust_i18n::t!("manage.tabs.landmark").into_owned(),
            items,
        )
        .size(ControlSize::Small)
        .width(ButtonGroupWidth::FitContent)
        .sliding_indicator(true)
        .selection(
            ButtonGroupSelection::SingleRequired,
            [SharedString::from(self.category.as_id())],
        )
        .on_change(move |selection, _, cx| {
            if let Some(first) = selection.into_iter().next()
                && let Some(next) = ManageCategory::from_id(first.as_ref())
            {
                let _ = weak.update(cx, |view, cx| {
                    if view.category != next {
                        view.category = next;
                        view.filter = StatusFilter::All;
                        cx.notify();
                    }
                });
            }
        });

        div()
            .flex_none()
            .max_w_full()
            .p(px(4.))
            .rounded_full()
            .bg(role_color(ColorRole::SurfaceContainerHigh, window, cx))
            .child(group)
    }

    fn render_filter_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_all = cx.entity().downgrade();
        let weak_on = cx.entity().downgrade();
        let weak_off = cx.entity().downgrade();
        let on_toast = Rc::clone(&self.on_toast);

        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Chip::filter(
                            "filter-all",
                            rust_i18n::t!("manage.filter.all").into_owned(),
                        )
                        .tonal(true)
                        .selected(self.filter == StatusFilter::All)
                        .on_change(move |_, _, cx| {
                            let _ = weak_all.update(cx, |view, cx| {
                                if view.filter != StatusFilter::All {
                                    view.filter = StatusFilter::All;
                                    cx.notify();
                                }
                            });
                        }),
                    )
                    .child(
                        Chip::filter(
                            "filter-enabled",
                            rust_i18n::t!("manage.filter.enabled").into_owned(),
                        )
                        .tonal(true)
                        .selected(self.filter == StatusFilter::Enabled)
                        .on_change(move |_, _, cx| {
                            let _ = weak_on.update(cx, |view, cx| {
                                if view.filter != StatusFilter::Enabled {
                                    view.filter = StatusFilter::Enabled;
                                    cx.notify();
                                }
                            });
                        }),
                    )
                    .child(
                        Chip::filter(
                            "filter-disabled",
                            rust_i18n::t!("manage.filter.disabled").into_owned(),
                        )
                        .tonal(true)
                        .selected(self.filter == StatusFilter::Disabled)
                        .on_change(move |_, _, cx| {
                            let _ = weak_off.update(cx, |view, cx| {
                                if view.filter != StatusFilter::Disabled {
                                    view.filter = StatusFilter::Disabled;
                                    cx.notify();
                                }
                            });
                        }),
                    ),
            )
            .child(
                Button::tonal(
                    "manage-import-btn",
                    rust_i18n::t!("manage.import_action").into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::UPLOAD))
                .on_activate(move |window, cx| {
                    on_toast(
                        rust_i18n::t!("manage.import_mock_toast")
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    );
                }),
            )
    }

    /// Skins Card: ONLY name, vehicle ID, size, and switch.
    fn render_skin_card(
        &self,
        skin: &MockSkin,
        locale: crate::i18n::AppLocale,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.on_toast);
        let skin_id = skin.id;
        let title_str = skin.title.get(locale).to_owned();
        let title_for_toast = title_str.clone();

        let card_bg = if skin.enabled {
            role_color(ColorRole::SurfaceContainerLow, window, cx)
        } else {
            role_color(ColorRole::SurfaceContainerLowest, window, cx)
        };

        Card::elevated(SharedString::from(format!("skin-card-{}", skin.id)))
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(12.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_w_0()
                    .child(
                        Text::title_small(title_str)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        Text::label_medium(skin.vehicle_id)
                            .monospace(true)
                            .color(ColorRole::OnSurfaceVariant)
                            .truncate_to_container(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(tonal_pill(
                        &format!("{} MB", skin.size_mb),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                        window,
                        cx,
                    ))
                    .child(
                        Switch::new(
                            SharedString::from(format!("skin-switch-{}", skin.id)),
                            skin.title.get(locale),
                            skin.enabled,
                        )
                        .show_label(false)
                        .on_change(move |checked, window, cx| {
                            store.update(cx, |s, cx| {
                                if let Some(item) = s.skins.iter_mut().find(|i| i.id == skin_id) {
                                    item.enabled = checked;
                                    cx.notify();
                                }
                            });
                            let msg = if checked {
                                rust_i18n::t!("manage.toggled_on", name = title_for_toast)
                            } else {
                                rust_i18n::t!("manage.toggled_off", name = title_for_toast)
                            };
                            on_toast(msg.into_owned().into(), window, cx);
                        }),
                    ),
            )
            .into_any_element()
    }

    /// Sounds Card: no category tags, version number only (color-coded), priority controls, switch.
    fn render_sound_card(
        &self,
        slot: (usize, usize),
        pack: &MockSoundMod,
        conflicts: &BTreeMap<&'static str, Vec<&'static str>>,
        locale: crate::i18n::AppLocale,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let (rank, total_packs) = slot;
        let store_toggle = self.store.clone();
        let store_up = self.store.clone();
        let store_down = self.store.clone();
        let toast_toggle = Rc::clone(&self.on_toast);
        let toast_up = Rc::clone(&self.on_toast);
        let toast_down = Rc::clone(&self.on_toast);

        let pack_id = pack.id;
        let title_str = pack.title.get(locale).to_owned();
        let title_for_toast = title_str.clone();
        let pack_conflicts = conflicts.get(pack.id);

        let card_bg = if pack.enabled {
            role_color(ColorRole::SurfaceContainerLow, window, cx)
        } else {
            role_color(ColorRole::SurfaceContainerLowest, window, cx)
        };

        let ver_label = format!("v{}", pack.verified_version);
        let ver_badge = if pack.version_current {
            tonal_pill(
                &ver_label,
                ColorRole::SuccessContainer,
                ColorRole::OnSuccessContainer,
                window,
                cx,
            )
        } else {
            tonal_pill(
                &ver_label,
                ColorRole::ErrorContainer,
                ColorRole::OnErrorContainer,
                window,
                cx,
            )
        };

        let mut conflict_row = div().flex().items_center().flex_wrap().gap(px(6.));
        if let Some(banks) = pack_conflicts {
            for bank in banks {
                conflict_row = conflict_row.child(tonal_pill(
                    &rust_i18n::t!("manage.sounds.conflict_chip", bank = bank),
                    ColorRole::ErrorContainer,
                    ColorRole::OnErrorContainer,
                    window,
                    cx,
                ));
            }
        }

        Card::elevated(SharedString::from(format!("sound-card-{}", pack.id)))
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(10.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(8.))
                                    .bg(role_color(ColorRole::PrimaryContainer, window, cx))
                                    .flex_shrink_0()
                                    .child(
                                        Text::label_medium(format!("#{}", rank + 1))
                                            .monospace(true)
                                            .color(ColorRole::OnPrimaryContainer),
                                    ),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Text::title_small(title_str)
                                        .color(ColorRole::OnSurface)
                                        .truncate_to_container(),
                                ),
                            ),
                    )
                    .child(ver_badge),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Text::label_medium(pack.author).color(ColorRole::OnSurfaceVariant))
                    .child(tonal_pill(
                        &format!(
                            "{} · {} MB",
                            rust_i18n::t!("manage.sounds.banks_count", count = pack.banks.len()),
                            pack.size_mb
                        ),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                        window,
                        cx,
                    )),
            )
            .when(pack_conflicts.is_some(), |card| card.child(conflict_row))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .pt(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                IconButton::standard(
                                    SharedString::from(format!("sound-up-{}", pack.id)),
                                    rust_i18n::t!("manage.sounds.priority_up").into_owned(),
                                    symbol_icon(Symbol::ARROW_UPWARD),
                                )
                                .size(ControlSize::Small)
                                .disabled(rank == 0)
                                .on_activate(move |window, cx| {
                                    let moved = store_up.update(cx, |s, cx| {
                                        let r = s.move_sound_priority(pack_id, -1);
                                        if r.is_some() {
                                            cx.notify();
                                        }
                                        r.map(|t| t.get(s.locale).to_owned())
                                    });
                                    if let Some(name) = moved {
                                        toast_up(
                                            rust_i18n::t!("manage.priority_moved", name = name)
                                                .into_owned()
                                                .into(),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            )
                            .child(
                                IconButton::standard(
                                    SharedString::from(format!("sound-down-{}", pack.id)),
                                    rust_i18n::t!("manage.sounds.priority_down").into_owned(),
                                    symbol_icon(Symbol::ARROW_DOWNWARD),
                                )
                                .size(ControlSize::Small)
                                .disabled(rank + 1 >= total_packs)
                                .on_activate(move |window, cx| {
                                    let moved = store_down.update(cx, |s, cx| {
                                        let r = s.move_sound_priority(pack_id, 1);
                                        if r.is_some() {
                                            cx.notify();
                                        }
                                        r.map(|t| t.get(s.locale).to_owned())
                                    });
                                    if let Some(name) = moved {
                                        toast_down(
                                            rust_i18n::t!("manage.priority_moved", name = name)
                                                .into_owned()
                                                .into(),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            ),
                    )
                    .child(
                        Switch::new(
                            SharedString::from(format!("sound-switch-{}", pack.id)),
                            pack.title.get(locale),
                            pack.enabled,
                        )
                        .show_label(false)
                        .on_change(move |checked, window, cx| {
                            store_toggle.update(cx, |s, cx| {
                                if let Some(item) = s.sounds.iter_mut().find(|i| i.id == pack_id) {
                                    item.enabled = checked;
                                    cx.notify();
                                }
                            });
                            let msg = if checked {
                                rust_i18n::t!("manage.toggled_on", name = title_for_toast)
                            } else {
                                rust_i18n::t!("manage.toggled_off", name = title_for_toast)
                            };
                            toast_toggle(msg.into_owned().into(), window, cx);
                        }),
                    ),
            )
            .into_any_element()
    }

    /// Sights Card: ONLY `.blk`-derivable essential info (title, scope/vehicle, `.blk` filename, switch).
    fn render_sight_card(
        &self,
        sight: &MockSight,
        locale: crate::i18n::AppLocale,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.on_toast);
        let sight_id = sight.id;
        let title_str = sight.title.get(locale).to_owned();
        let title_for_toast = title_str.clone();

        let card_bg = if sight.enabled {
            role_color(ColorRole::SurfaceContainerLow, window, cx)
        } else {
            role_color(ColorRole::SurfaceContainerLowest, window, cx)
        };

        Card::elevated(SharedString::from(format!("sight-card-{}", sight.id)))
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(12.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_w_0()
                    .child(
                        Text::title_small(title_str)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        Text::label_medium(sight.blk_file)
                            .monospace(true)
                            .color(ColorRole::OnSurfaceVariant)
                            .truncate_to_container(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(tonal_pill(
                        sight.target_scope,
                        if sight.is_universal {
                            ColorRole::PrimaryContainer
                        } else {
                            ColorRole::SecondaryContainer
                        },
                        if sight.is_universal {
                            ColorRole::OnPrimaryContainer
                        } else {
                            ColorRole::OnSecondaryContainer
                        },
                        window,
                        cx,
                    ))
                    .child(
                        Switch::new(
                            SharedString::from(format!("sight-switch-{}", sight.id)),
                            sight.title.get(locale),
                            sight.enabled,
                        )
                        .show_label(false)
                        .on_change(move |checked, window, cx| {
                            store.update(cx, |s, cx| {
                                if let Some(item) = s.sights.iter_mut().find(|i| i.id == sight_id) {
                                    item.enabled = checked;
                                    cx.notify();
                                }
                            });
                            let msg = if checked {
                                rust_i18n::t!("manage.toggled_on", name = title_for_toast)
                            } else {
                                rust_i18n::t!("manage.toggled_off", name = title_for_toast)
                            };
                            on_toast(msg.into_owned().into(), window, cx);
                        }),
                    ),
            )
            .into_any_element()
    }

    /// Localization Card: no kind pill, no preview box — title, CSV targets, color-coded base version, count, switch.
    fn render_loc_card(
        &self,
        overlay: &MockLocOverlay,
        locale: crate::i18n::AppLocale,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.on_toast);
        let overlay_id = overlay.id;
        let title_str = overlay.title.get(locale).to_owned();
        let title_for_toast = title_str.clone();

        let card_bg = if overlay.enabled {
            role_color(ColorRole::SurfaceContainerLow, window, cx)
        } else {
            role_color(ColorRole::SurfaceContainerLowest, window, cx)
        };

        let ver_label = format!("v{}", overlay.base_version);
        let sync_pill = if overlay.base_synced {
            tonal_pill(
                &ver_label,
                ColorRole::SuccessContainer,
                ColorRole::OnSuccessContainer,
                window,
                cx,
            )
        } else {
            tonal_pill(
                &ver_label,
                ColorRole::ErrorContainer,
                ColorRole::OnErrorContainer,
                window,
                cx,
            )
        };

        let mut csv_row = div().flex().items_center().flex_wrap().gap(px(6.));
        for csv in overlay.target_csvs {
            csv_row = csv_row.child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .bg(role_color(ColorRole::SurfaceContainerHigh, window, cx))
                    .child(
                        Text::label_small(*csv)
                            .monospace(true)
                            .color(ColorRole::OnSurfaceVariant),
                    ),
            );
        }

        Card::elevated(SharedString::from(format!("loc-card-{}", overlay.id)))
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(10.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::title_small(title_str)
                                .color(ColorRole::OnSurface)
                                .truncate_to_container(),
                        ),
                    )
                    .child(sync_pill),
            )
            .child(csv_row)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .pt(px(2.))
                    .child(tonal_pill(
                        &rust_i18n::t!("manage.loc.entries_badge", count = overlay.entry_count),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                        window,
                        cx,
                    ))
                    .child(
                        Switch::new(
                            SharedString::from(format!("loc-switch-{}", overlay.id)),
                            overlay.title.get(locale),
                            overlay.enabled,
                        )
                        .show_label(false)
                        .on_change(move |checked, window, cx| {
                            store.update(cx, |s, cx| {
                                if let Some(item) =
                                    s.localizations.iter_mut().find(|i| i.id == overlay_id)
                                {
                                    item.enabled = checked;
                                    cx.notify();
                                }
                            });
                            let msg = if checked {
                                rust_i18n::t!("manage.toggled_on", name = title_for_toast)
                            } else {
                                rust_i18n::t!("manage.toggled_off", name = title_for_toast)
                            };
                            on_toast(msg.into_owned().into(), window, cx);
                        }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ManageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.store.read(cx).clone();
        let locale = snap.locale;
        let filter = self.filter;
        let conflicts = snap.sound_bank_conflicts();
        let distinct_conflicts = snap.distinct_bank_conflict_count();

        let cards: Vec<AnyElement> = match self.category {
            ManageCategory::Skins => snap
                .skins
                .iter()
                .filter(|item| filter.matches(item.enabled))
                .map(|skin| self.render_skin_card(skin, locale, window, cx))
                .collect(),
            ManageCategory::Sounds => {
                let total = snap.sounds.len();
                snap.sounds
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| filter.matches(item.enabled))
                    .map(|(idx, pack)| {
                        self.render_sound_card((idx, total), pack, &conflicts, locale, window, cx)
                    })
                    .collect()
            }
            ManageCategory::Sights => snap
                .sights
                .iter()
                .filter(|item| filter.matches(item.enabled))
                .map(|sight| self.render_sight_card(sight, locale, window, cx))
                .collect(),
            ManageCategory::Localization => snap
                .localizations
                .iter()
                .filter(|item| filter.matches(item.enabled))
                .map(|overlay| self.render_loc_card(overlay, locale, window, cx))
                .collect(),
        };

        let show_conflict_banner =
            self.category == ManageCategory::Sounds && distinct_conflicts > 0;

        let grid: AnyElement = if cards.is_empty() {
            div()
                .w_full()
                .py(px(48.))
                .child(
                    EmptyView::new(
                        "manage-empty",
                        rust_i18n::t!("manage.empty_filtered").into_owned(),
                    )
                    .icon(symbol_icon(Symbol::INVENTORY_2)),
                )
                .into_any_element()
        } else {
            let mut col = div().w_full().flex().flex_col().gap(px(14.));
            let mut iter = cards.into_iter();
            while let Some(left) = iter.next() {
                let right = iter.next();
                let row = div()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .gap(px(14.))
                    .child(div().flex_1().min_w_0().child(left))
                    .child(match right {
                        Some(card) => div().flex_1().min_w_0().child(card),
                        None => div().flex_1().min_w_0(),
                    });
                col = col.child(row);
            }
            col.into_any_element()
        };

        let scroll_body = div()
            .id("manage-cards-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .w_full()
                    .max_w(px(1120.))
                    .mx_auto()
                    .px(px(28.))
                    .pt(px(16.))
                    .pb(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(self.render_filter_bar(cx))
                    .when(show_conflict_banner, |col| {
                        col.child(
                            Banner::new(
                                "sounds-conflict-banner",
                                rust_i18n::t!(
                                    "manage.sounds.conflict_banner",
                                    count = distinct_conflicts
                                )
                                .into_owned(),
                            )
                            .tone(SemanticTone::Warning)
                            .icon(symbol_icon(Symbol::WARNING)),
                        )
                    })
                    .child(grid),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            // Top pill category switcher bar (no redundant page title)
            .child(
                div()
                    .w_full()
                    .bg(role_color(ColorRole::Surface, window, cx))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(1120.))
                            .mx_auto()
                            .px(px(28.))
                            .pt(px(16.))
                            .pb(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(self.render_category_switcher(window, cx)),
                    ),
            )
            // Scrollable cards area with native interactive Material 3 scrollbar
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(scroll_body)
                    .child(Scrollbar::vertical("manage-scrollbar", &self.scroll)),
            )
    }
}

fn tonal_pill(
    label: &str,
    bg_role: ColorRole,
    fg_role: ColorRole,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    div()
        .px(px(9.))
        .py(px(3.))
        .rounded(px(999.))
        .bg(role_color(bg_role, window, cx))
        .child(
            Text::new(label.to_owned())
                .role(TypeRole::LabelSmall)
                .monospace(true)
                .color(fg_role),
        )
}
