//! Manage feature view with:
//! - Left-aligned connected pill `ButtonGroup` category switcher (`Skins` / `Audio` / `Sights` / `Text` / `Hangars` / `Missions`)
//! - Right-aligned Playset Dropdown Menu (`Vanilla`, user playsets with trailing delete button, divider, `New Playset`)
//! - Filter chips (`All` / `Enabled` / `Disabled`) and `SplitButton` Import controls (Archives / Folder / Adopt UserSkins)
//! - Strictly real-data-only 2-column Material 3 `Card` grids (ZERO fabricated fields).

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::{ColorRole, CornerRole, LogicalEdges};
use gpui_material::{
    Banner, Button, ButtonGroup, ButtonGroupItem, ButtonGroupSelection, ButtonGroupWidth,
    ButtonVariant, Card, CardColors, Chip, ControlSize, EmptyView, IconButton, MenuItem, Scrollbar,
    SemanticTone, SplitButton, Switch, Text, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    HangarViewItem, LocViewItem, MissionViewItem, ModKind, SightScope, SightViewItem, SkinViewItem,
    SoundViewItem,
};

use crate::components::import_sheet::{loc_paradigm_label, sound_domain_label};
use crate::components::playset_menu::{
    PlaysetMenuActions, PlaysetMenuOptions, render_playset_menu,
};
use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::{AppStore, ManageCategory, StatusFilter, format_bytes};
use crate::theme::role_color;

/// Action callback taking no payload.
pub type ManageActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback to toggle a mod in the active playset (`kind`, `id`, `display_name`, `next_enabled`).
pub type ToggleModFn = Rc<dyn Fn(ModKind, String, String, bool, &mut Window, &mut App)>;
/// Callback to adjust sound mod priority (`id`, `display_name`, `delta`).
pub type MovePriorityFn = Rc<dyn Fn(String, String, isize, &mut Window, &mut App)>;
/// Callback to reveal a mod in OS Explorer (`kind`, `id`).
pub type RevealModFn = Rc<dyn Fn(ModKind, String, &mut Window, &mut App)>;
/// Callback to request confirmation for deleting a mod (`kind`, `id`, `display_name`).
pub type DeleteModFn = Rc<dyn Fn(ModKind, String, String, &mut Window, &mut App)>;

/// Callbacks wired from [`crate::shell::AppShell`] into [`ManageView`].
#[derive(Clone)]
pub struct ManageCallbacks {
    /// Open native file picker for archives/files (`files: true, directories: false`).
    pub on_import_files: ManageActionFn,
    /// Open native folder picker (`files: false, directories: true`).
    pub on_import_folder: ManageActionFn,
    /// Scan `<WT_ROOT>/UserSkins/` and adopt unmanaged skins.
    pub on_adopt_skins: ManageActionFn,
    /// Toggle a mod in the active playset (`kind`, `id`, `display_name`, `next_enabled`).
    pub on_toggle_mod: ToggleModFn,
    /// Move sound mod priority (`id`, `display_name`, `delta`).
    pub on_move_sound_priority: MovePriorityFn,
    /// Reveal mod directory/file in OS Explorer (`kind`, `id`).
    pub on_reveal_mod: RevealModFn,
    /// Request confirmation to delete a mod from library (`kind`, `id`, `display_name`).
    pub on_delete_mod: DeleteModFn,
    /// Invoked when clicking a mod switch while in Vanilla mode.
    pub on_vanilla_guard: ManageActionFn,
}

#[derive(Debug, Clone, Copy)]
struct CardInteractionState {
    is_vanilla: bool,
    is_locked: bool,
    delete_disabled: bool,
}

/// Mod management workspace backed by [`AppStore`].
pub struct ManageView {
    store: Entity<AppStore>,
    category: ManageCategory,
    filter: StatusFilter,
    playset_menu_open: bool,
    scroll: ScrollHandle,
    playset_actions: PlaysetMenuActions,
    callbacks: ManageCallbacks,
}

impl ManageView {
    /// Creates a new Manage view starting on `initial_category`.
    pub fn new(
        store: Entity<AppStore>,
        initial_category: ManageCategory,
        playset_actions: PlaysetMenuActions,
        callbacks: ManageCallbacks,
    ) -> Self {
        Self {
            store,
            category: initial_category,
            filter: StatusFilter::All,
            playset_menu_open: false,
            scroll: ScrollHandle::new(),
            playset_actions,
            callbacks,
        }
    }

    /// Programmatically switches the active top category (e.g. from Home summary cards or import).
    pub fn set_category(&mut self, category: ManageCategory, cx: &mut Context<Self>) {
        if self.category != category {
            self.category = category;
            self.filter = StatusFilter::All;
            cx.notify();
        }
    }

    /// Connected Material 3 pill `ButtonGroup` with spring sliding indicator (left-aligned).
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
            ButtonGroupItem::new(
                ManageCategory::Hangars.as_id(),
                rust_i18n::t!("manage.tabs.hangars").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Missions.as_id(),
                rust_i18n::t!("manage.tabs.missions").into_owned(),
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

    fn render_filter_bar(&self, has_game_dir: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_all = cx.entity().downgrade();
        let weak_on = cx.entity().downgrade();
        let weak_off = cx.entity().downgrade();

        let on_files_primary = Rc::clone(&self.callbacks.on_import_files);
        let on_files_menu = Rc::clone(&self.callbacks.on_import_files);
        let on_folder_menu = Rc::clone(&self.callbacks.on_import_folder);
        let on_adopt_menu = Rc::clone(&self.callbacks.on_adopt_skins);

        let mut import_menu_items = vec![
            MenuItem::new(
                "manage-import-files",
                rust_i18n::t!("manage.import_files").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::UPLOAD_FILE).size(px(18.)))
            .on_activate(move |window, cx| on_files_menu(window, cx)),
            MenuItem::new(
                "manage-import-folder",
                rust_i18n::t!("manage.import_folder").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::DRIVE_FOLDER_UPLOAD).size(px(18.)))
            .on_activate(move |window, cx| on_folder_menu(window, cx)),
        ];

        if self.category == ManageCategory::Skins && has_game_dir {
            import_menu_items.push(MenuItem::divider("manage-import-divider"));
            import_menu_items.push(
                MenuItem::new(
                    "manage-adopt-skins",
                    rust_i18n::t!("manage.adopt_skins").into_owned(),
                )
                .leading(|| symbol_icon(Symbol::FOLDER_OPEN).size(px(18.)))
                .on_activate(move |window, cx| on_adopt_menu(window, cx)),
            );
        }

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
                SplitButton::new(
                    "manage-import-split",
                    rust_i18n::t!("manage.import_action").into_owned(),
                    rust_i18n::t!("manage.import_more_label").into_owned(),
                    import_menu_items,
                )
                .variant(ButtonVariant::FilledTonal)
                .size(ControlSize::Small)
                .menu_anchor(Anchor::TopRight)
                .leading_icon(symbol_icon(Symbol::UPLOAD))
                .on_activate(move |window, cx| on_files_primary(window, cx)),
            )
    }

    /// Skins Card: ONLY real fields (display name, vehicle IDs / .blk count, byte size,
    /// missing-texture warning badge if any, reveal, delete, switch).
    fn render_skin_card(
        &self,
        item: &SkinViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let rec = &item.record;
        let card_bg = card_container_color(item.enabled, window, cx);
        let subtitle = if !rec.vehicle_ids.is_empty() {
            rec.vehicle_ids.join(" · ")
        } else {
            rust_i18n::t!("manage.skins.blk_count", count = rec.blk_files.len()).into_owned()
        };

        let mut badges = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(tonal_pill(
                &format_bytes(rec.byte_size),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));

        if item.has_missing_textures {
            badges = badges.child(tonal_pill(
                &rust_i18n::t!(
                    "manage.skins.missing_textures",
                    count = rec.missing_textures.len()
                ),
                ColorRole::ErrorContainer,
                ColorRole::OnErrorContainer,
                false,
                window,
                cx,
            ));
        }

        let controls = self.render_card_controls(
            ModKind::Skin,
            &rec.id,
            &rec.display_name,
            item.enabled,
            state,
        );

        Card::elevated(SharedString::from(format!("skin-card-{}", rec.id)))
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
                        Text::title_small(rec.display_name.clone())
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        Text::label_medium(subtitle)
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
                    .child(badges)
                    .child(controls),
            )
            .into_any_element()
    }

    /// Sounds Card: ONLY real fields (priority #N + up/down when enabled, display name,
    /// .bank count, real domain chips, byte size, real .bank conflict chips, reveal, delete, switch).
    fn render_sound_card(
        &self,
        item: &SoundViewItem,
        enabled_total: usize,
        state: CardInteractionState,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let rec = &item.record;
        let card_bg = card_container_color(item.enabled, window, cx);

        let mut title_row = div().flex().items_center().gap(px(8.)).flex_1().min_w_0();

        if let Some(rank) = item.priority_index {
            title_row = title_row.child(tonal_pill(
                &format!("#{}", rank + 1),
                ColorRole::PrimaryContainer,
                ColorRole::OnPrimaryContainer,
                true,
                window,
                cx,
            ));
        }

        title_row = title_row.child(
            div().flex_1().min_w_0().child(
                Text::title_small(rec.display_name.clone())
                    .color(ColorRole::OnSurface)
                    .truncate_to_container(),
            ),
        );

        let mut meta_row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(tonal_pill(
                &format!(
                    "{} · {}",
                    rust_i18n::t!("manage.sounds.banks_count", count = rec.bank_files.len()),
                    format_bytes(rec.byte_size)
                ),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));

        for tag in &rec.domain_tags {
            meta_row = meta_row.child(tonal_pill(
                &sound_domain_label(tag),
                ColorRole::SecondaryContainer,
                ColorRole::OnSecondaryContainer,
                false,
                window,
                cx,
            ));
        }

        let mut conflict_row = div().flex().items_center().flex_wrap().gap(px(6.));
        for bank in &item.conflicting_banks {
            conflict_row = conflict_row.child(tonal_pill(
                &rust_i18n::t!("manage.sounds.conflict_chip", bank = bank),
                ColorRole::ErrorContainer,
                ColorRole::OnErrorContainer,
                true,
                window,
                cx,
            ));
        }

        let on_up = Rc::clone(&self.callbacks.on_move_sound_priority);
        let on_down = Rc::clone(&self.callbacks.on_move_sound_priority);
        let id_up = rec.id.clone();
        let name_up = rec.display_name.clone();
        let id_down = rec.id.clone();
        let name_down = rec.display_name.clone();

        let priority_controls = if let Some(rank) = item.priority_index {
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    IconButton::standard(
                        SharedString::from(format!("sound-up-{}", rec.id)),
                        rust_i18n::t!("manage.sounds.priority_up").into_owned(),
                        symbol_icon(Symbol::ARROW_UPWARD),
                    )
                    .size(ControlSize::ExtraSmall)
                    .disabled(state.is_locked || rank == 0)
                    .on_activate(move |window, cx| {
                        on_up(id_up.clone(), name_up.clone(), -1, window, cx);
                    }),
                )
                .child(
                    IconButton::standard(
                        SharedString::from(format!("sound-down-{}", rec.id)),
                        rust_i18n::t!("manage.sounds.priority_down").into_owned(),
                        symbol_icon(Symbol::ARROW_DOWNWARD),
                    )
                    .size(ControlSize::ExtraSmall)
                    .disabled(state.is_locked || rank + 1 >= enabled_total)
                    .on_activate(move |window, cx| {
                        on_down(id_down.clone(), name_down.clone(), 1, window, cx);
                    }),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let controls = self.render_card_controls(
            ModKind::Sound,
            &rec.id,
            &rec.display_name,
            item.enabled,
            state,
        );

        Card::elevated(SharedString::from(format!("sound-card-{}", rec.id)))
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(10.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(title_row)
            .child(meta_row)
            .when(!item.conflicting_banks.is_empty(), |card| {
                card.child(conflict_row)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .pt(px(2.))
                    .child(priority_controls)
                    .child(controls),
            )
            .into_any_element()
    }

    /// Sights Card: ONLY real fields (display name, .blk filename or count, real scope,
    /// byte size, reveal, delete, switch).
    fn render_sight_card(
        &self,
        item: &SightViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let rec = &item.record;
        let card_bg = card_container_color(item.enabled, window, cx);

        let blk_subtitle = if rec.blk_files.len() == 1 {
            rec.blk_files[0].clone()
        } else {
            rust_i18n::t!("manage.sights.blk_count", count = rec.blk_files.len()).into_owned()
        };

        let (scope_label, is_universal) = match &rec.scope {
            SightScope::AllTanks => (rust_i18n::t!("manage.sights.all_tanks").into_owned(), true),
            SightScope::Vehicles(vs) => {
                if vs.len() <= 2 {
                    (vs.join(", "), false)
                } else {
                    (
                        rust_i18n::t!("manage.sights.vehicles_count", count = vs.len())
                            .into_owned(),
                        false,
                    )
                }
            }
        };

        let controls = self.render_card_controls(
            ModKind::Sight,
            &rec.id,
            &rec.display_name,
            item.enabled,
            state,
        );

        Card::elevated(SharedString::from(format!("sight-card-{}", rec.id)))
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
                        Text::title_small(rec.display_name.clone())
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        Text::label_medium(blk_subtitle)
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(tonal_pill(
                                &scope_label,
                                if is_universal {
                                    ColorRole::PrimaryContainer
                                } else {
                                    ColorRole::SecondaryContainer
                                },
                                if is_universal {
                                    ColorRole::OnPrimaryContainer
                                } else {
                                    ColorRole::OnSecondaryContainer
                                },
                                !is_universal,
                                window,
                                cx,
                            ))
                            .child(tonal_pill(
                                &format_bytes(rec.byte_size),
                                ColorRole::SurfaceContainerHigh,
                                ColorRole::OnSurfaceVariant,
                                true,
                                window,
                                cx,
                            )),
                    )
                    .child(controls),
            )
            .into_any_element()
    }

    /// Localization Card: ONLY real fields (display name, real paradigm badge, CSV count,
    /// entry count, byte size, reveal, delete, switch).
    fn render_loc_card(
        &self,
        item: &LocViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let rec = &item.record;
        let card_bg = card_container_color(item.enabled, window, cx);

        let csv_count = if !rec.target_csv_files.is_empty() {
            rec.target_csv_files.len()
        } else {
            rec.modular_blk_files.len()
        };

        let controls = self.render_card_controls(
            ModKind::Localization,
            &rec.id,
            &rec.display_name,
            item.enabled,
            state,
        );

        let mut badges = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(tonal_pill(
                &loc_paradigm_label(rec.paradigm),
                ColorRole::SecondaryContainer,
                ColorRole::OnSecondaryContainer,
                true,
                window,
                cx,
            ))
            .child(tonal_pill(
                &rust_i18n::t!("manage.loc.csv_count", count = csv_count),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));

        if rec.entry_count > 0 {
            badges = badges.child(tonal_pill(
                &rust_i18n::t!("manage.loc.entries_badge", count = rec.entry_count),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));
        }

        badges = badges.child(tonal_pill(
            &format_bytes(rec.byte_size),
            ColorRole::SurfaceContainerHigh,
            ColorRole::OnSurfaceVariant,
            true,
            window,
            cx,
        ));

        Card::elevated(SharedString::from(format!("loc-card-{}", rec.id)))
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(12.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(
                Text::title_small(rec.display_name.clone())
                    .color(ColorRole::OnSurface)
                    .truncate_to_container(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(badges)
                    .child(controls),
            )
            .into_any_element()
    }

    /// Hangars Card: ONLY real fields (display name, entry `.blk` filename, byte size,
    /// optional custom-assets pill when `has_custom_content`, optional file count if >1,
    /// reveal, delete, switch — backend enforces single-active hangar per playset).
    fn render_hangar_card(
        &self,
        item: &HangarViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let rec = &item.record;
        let card_bg = card_container_color(item.enabled, window, cx);

        let mut badges = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(tonal_pill(
                &format_bytes(rec.byte_size),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));

        if rec.has_custom_content {
            badges = badges.child(tonal_pill(
                &rust_i18n::t!("manage.hangars.custom_assets"),
                ColorRole::SecondaryContainer,
                ColorRole::OnSecondaryContainer,
                false,
                window,
                cx,
            ));
        }

        if rec.file_count > 1 {
            badges = badges.child(tonal_pill(
                &rust_i18n::t!("manage.hangars.files_count", count = rec.file_count),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));
        }

        let controls = self.render_card_controls(
            ModKind::Hangar,
            &rec.id,
            &rec.display_name,
            item.enabled,
            state,
        );

        Card::elevated(SharedString::from(format!("hangar-card-{}", rec.id)))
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
                        Text::title_small(rec.display_name.clone())
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        Text::label_medium(rec.entry_blk.clone())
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
                    .child(badges)
                    .child(controls),
            )
            .into_any_element()
    }

    /// Missions Card: ONLY real fields (display name, `.blk` count or single `.blk` filename,
    /// byte size, optional localization badge when `has_loc_csv`, reveal, delete, switch).
    fn render_mission_card(
        &self,
        item: &MissionViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let rec = &item.record;
        let card_bg = card_container_color(item.enabled, window, cx);

        let blk_subtitle = if rec.mission_blks.len() == 1 {
            rec.mission_blks[0].clone()
        } else {
            rust_i18n::t!("manage.missions.blk_count", count = rec.mission_blks.len()).into_owned()
        };

        let mut badges = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(tonal_pill(
                &format_bytes(rec.byte_size),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            ));

        if rec.has_loc_csv {
            badges = badges.child(tonal_pill(
                &rust_i18n::t!("manage.missions.has_loc"),
                ColorRole::SecondaryContainer,
                ColorRole::OnSecondaryContainer,
                false,
                window,
                cx,
            ));
        }

        let controls = self.render_card_controls(
            ModKind::Mission,
            &rec.id,
            &rec.display_name,
            item.enabled,
            state,
        );

        Card::elevated(SharedString::from(format!("mission-card-{}", rec.id)))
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
                        Text::title_small(rec.display_name.clone())
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(
                        Text::label_medium(blk_subtitle)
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
                    .child(badges)
                    .child(controls),
            )
            .into_any_element()
    }

    fn render_card_controls(
        &self,
        kind: ModKind,
        mod_id: &str,
        display_name: &str,
        enabled: bool,
        state: CardInteractionState,
    ) -> impl IntoElement {
        let on_reveal = Rc::clone(&self.callbacks.on_reveal_mod);
        let on_delete = Rc::clone(&self.callbacks.on_delete_mod);
        let on_toggle = Rc::clone(&self.callbacks.on_toggle_mod);
        let on_vanilla = Rc::clone(&self.callbacks.on_vanilla_guard);

        let id_reveal = mod_id.to_owned();
        let id_delete = mod_id.to_owned();
        let name_delete = display_name.to_owned();
        let id_toggle = mod_id.to_owned();
        let name_toggle = display_name.to_owned();

        let reveal_tip = rust_i18n::t!("manage.reveal_action").into_owned();
        let delete_tip = rust_i18n::t!("manage.delete_mod_action").into_owned();

        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(Tooltip::plain(
                SharedString::from(format!("tip-reveal-{mod_id}")),
                IconButton::standard(
                    SharedString::from(format!("mod-reveal-{mod_id}")),
                    reveal_tip.clone(),
                    symbol_icon(Symbol::FOLDER_OPEN),
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| {
                    on_reveal(kind, id_reveal.clone(), window, cx);
                }),
                reveal_tip,
            ))
            .child(Tooltip::plain(
                SharedString::from(format!("tip-del-{mod_id}")),
                IconButton::standard(
                    SharedString::from(format!("mod-del-{mod_id}")),
                    delete_tip.clone(),
                    symbol_icon(Symbol::DELETE),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(state.delete_disabled)
                .on_activate(move |window, cx| {
                    on_delete(kind, id_delete.clone(), name_delete.clone(), window, cx);
                }),
                delete_tip,
            ))
            .child(
                Switch::new(
                    SharedString::from(format!("mod-switch-{mod_id}")),
                    display_name.to_owned(),
                    enabled,
                )
                .show_label(false)
                .disabled(state.is_locked)
                .on_change(move |checked, window, cx| {
                    if state.is_vanilla {
                        on_vanilla(window, cx);
                    } else {
                        on_toggle(
                            kind,
                            id_toggle.clone(),
                            name_toggle.clone(),
                            checked,
                            window,
                            cx,
                        );
                    }
                }),
            )
    }
}

impl Render for ManageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (snap, manage_playset_id, is_locked, active_snap) = {
            let s = self.store.read(cx);
            (
                s.manage_snapshot().clone(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
                s.snapshot().clone(),
            )
        };
        let ov = &snap.overview;
        let is_viewing_vanilla = manage_playset_id.is_none();
        let has_game_dir = ov.game_dir.is_some();
        let game_running = ov.game_running;
        let filter = self.filter;

        let (total_in_cat, cards): (usize, Vec<AnyElement>) = match self.category {
            ManageCategory::Skins => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .skins
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.skins.total_count,
                    snap.skins
                        .items
                        .iter()
                        .filter(|item| filter.matches(item.enabled))
                        .map(|item| {
                            let state = CardInteractionState {
                                is_vanilla: is_viewing_vanilla,
                                is_locked,
                                delete_disabled: is_locked
                                    || (game_running
                                        && active_ids.contains(item.record.id.as_str())),
                            };
                            self.render_skin_card(item, state, window, cx)
                        })
                        .collect(),
                )
            }
            ManageCategory::Sounds => {
                let enabled_total = snap.sounds.enabled_count;
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .sounds
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.sounds.total_count,
                    snap.sounds
                        .items
                        .iter()
                        .filter(|item| filter.matches(item.enabled))
                        .map(|item| {
                            let state = CardInteractionState {
                                is_vanilla: is_viewing_vanilla,
                                is_locked,
                                delete_disabled: is_locked
                                    || (game_running
                                        && active_ids.contains(item.record.id.as_str())),
                            };
                            self.render_sound_card(item, enabled_total, state, window, cx)
                        })
                        .collect(),
                )
            }
            ManageCategory::Sights => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .sights
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.sights.total_count,
                    snap.sights
                        .items
                        .iter()
                        .filter(|item| filter.matches(item.enabled))
                        .map(|item| {
                            let state = CardInteractionState {
                                is_vanilla: is_viewing_vanilla,
                                is_locked,
                                delete_disabled: is_locked
                                    || (game_running
                                        && active_ids.contains(item.record.id.as_str())),
                            };
                            self.render_sight_card(item, state, window, cx)
                        })
                        .collect(),
                )
            }
            ManageCategory::Localization => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .localization
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.localization.total_count,
                    snap.localization
                        .items
                        .iter()
                        .filter(|item| filter.matches(item.enabled))
                        .map(|item| {
                            let state = CardInteractionState {
                                is_vanilla: is_viewing_vanilla,
                                is_locked,
                                delete_disabled: is_locked
                                    || (game_running
                                        && active_ids.contains(item.record.id.as_str())),
                            };
                            self.render_loc_card(item, state, window, cx)
                        })
                        .collect(),
                )
            }
            ManageCategory::Hangars => {
                let active_hangar_id = if game_running && !is_locked {
                    active_snap.hangars.active_hangar_id.as_deref()
                } else {
                    None
                };
                (
                    snap.hangars.total_count,
                    snap.hangars
                        .items
                        .iter()
                        .filter(|item| filter.matches(item.enabled))
                        .map(|item| {
                            let state = CardInteractionState {
                                is_vanilla: is_viewing_vanilla,
                                is_locked,
                                delete_disabled: is_locked
                                    || (game_running
                                        && active_hangar_id == Some(item.record.id.as_str())),
                            };
                            self.render_hangar_card(item, state, window, cx)
                        })
                        .collect(),
                )
            }
            ManageCategory::Missions => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .missions
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.missions.total_count,
                    snap.missions
                        .items
                        .iter()
                        .filter(|item| filter.matches(item.enabled))
                        .map(|item| {
                            let state = CardInteractionState {
                                is_vanilla: is_viewing_vanilla,
                                is_locked,
                                delete_disabled: is_locked
                                    || (game_running
                                        && active_ids.contains(item.record.id.as_str())),
                            };
                            self.render_mission_card(item, state, window, cx)
                        })
                        .collect(),
                )
            }
        };

        let distinct_conflicts = snap.sounds.conflicts.len();
        let show_conflict_banner =
            self.category == ManageCategory::Sounds && distinct_conflicts > 0;

        let grid: AnyElement = if cards.is_empty() {
            let empty_title = if total_in_cat == 0 {
                rust_i18n::t!("manage.empty_library").into_owned()
            } else {
                rust_i18n::t!("manage.empty_filtered").into_owned()
            };
            let on_import = Rc::clone(&self.callbacks.on_import_files);
            let on_adopt = Rc::clone(&self.callbacks.on_adopt_skins);

            let mut empty_view =
                EmptyView::new("manage-empty", empty_title).icon(symbol_icon(Symbol::INVENTORY_2));
            if total_in_cat == 0 {
                empty_view = empty_view.primary_action(
                    Button::filled(
                        "manage-empty-import-btn",
                        rust_i18n::t!("manage.import_action").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .leading_icon(symbol_icon(Symbol::UPLOAD))
                    .on_activate(move |window, cx| on_import(window, cx)),
                );
                if self.category == ManageCategory::Skins && has_game_dir {
                    empty_view = empty_view.secondary_action(
                        Button::tonal(
                            "manage-empty-adopt-btn",
                            rust_i18n::t!("manage.adopt_skins").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
                        .on_activate(move |window, cx| on_adopt(window, cx)),
                    );
                }
            }

            div()
                .w_full()
                .py(px(48.))
                .child(empty_view)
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

        let weak_menu = cx.entity().downgrade();
        let playset_menu = render_playset_menu(
            "manage-playset-menu",
            ov,
            self.playset_menu_open,
            move |next, _, cx| {
                let _ = weak_menu.update(cx, |view, cx| {
                    view.playset_menu_open = next;
                    cx.notify();
                });
            },
            self.playset_actions.clone(),
            PlaysetMenuOptions {
                selected_playset_id: manage_playset_id.as_deref(),
                on_hero_surface: false,
                disabled: false,
                trigger_locked: is_locked,
                lock_active_playset: game_running,
            },
            window,
            cx,
        );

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
                    .pt(px(14.))
                    .pb(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(self.render_filter_bar(has_game_dir, cx))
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
            // Top bar: Left-aligned category switcher + Right-aligned Playset dropdown menu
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
                            .justify_between()
                            .gap(px(16.))
                            .child(self.render_category_switcher(window, cx))
                            .child(div().flex_shrink_0().child(playset_menu)),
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

fn card_container_color(enabled: bool, window: &Window, cx: &App) -> gpui::Hsla {
    if enabled {
        role_color(ColorRole::SurfaceContainerLow, window, cx)
    } else {
        role_color(ColorRole::SurfaceContainerLowest, window, cx)
    }
}
