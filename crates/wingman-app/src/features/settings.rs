//! Settings view organized in 3 clean Material 3 `ListSection::segmented` sections:
//! 1. **Directories** (`War Thunder Directory`, multi-install selector, `UserSights`, `Library Directory`)
//! 2. **Appearance** (`Theme Mode`, 6 curated Material 3 Expressive `Accent Color` swatches, `Interface Density`)
//! 3. **General** (`Deployment Strategy`, `Interface Language`)

use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::foundation::set_material_theme;
use gpui_material::theme::ColorRole;
use gpui_material::{
    Button, ChoiceOption, ChoiceTile, ControlSize, DialogState, IconButton, ListItem,
    ListItemColors, ListItemStateColors, ListSection, Scrollbar, Text, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::{DeployStrategy, ThemeMode, UiDensity};

use crate::components::tonal_pill_with_id;
use crate::i18n::{AppLocale, apply_locale};
use crate::icons::symbol_icon;
use crate::store::{AppStore, format_core_error};
use crate::theme::{ACCENT_COLOR_PRESETS, argb_hsla, build_theme_with, role_color};

type ToastFn = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;
type ActionFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callbacks wired from [`crate::shell::AppShell`] into [`SettingsView`].
#[derive(Clone)]
pub struct SettingsCallbacks {
    /// Run background `discover_games()`.
    pub on_auto_detect: ActionFn,
    /// Open native directory picker for War Thunder game root.
    pub on_browse_game_dir: ActionFn,
    /// Open native directory picker for managed backup/library root (migrating existing library).
    pub on_browse_backup_dir: ActionFn,
    /// Show toast feedback.
    pub on_toast: ToastFn,
}

/// Settings view wired to [`AppStore`].
pub struct SettingsView {
    store: Entity<AppStore>,
    scroll: ScrollHandle,
    install_menu: Entity<DialogState>,
    sights_menu: Entity<DialogState>,
    theme_mode_menu: Entity<DialogState>,
    density_menu: Entity<DialogState>,
    deploy_menu: Entity<DialogState>,
    language_menu: Entity<DialogState>,
    callbacks: SettingsCallbacks,
}

impl SettingsView {
    /// Creates the Settings view with retained menu states.
    pub fn new(
        store: Entity<AppStore>,
        callbacks: SettingsCallbacks,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            store,
            scroll: ScrollHandle::new(),
            install_menu: cx.new(DialogState::new),
            sights_menu: cx.new(DialogState::new),
            theme_mode_menu: cx.new(DialogState::new),
            density_menu: cx.new(DialogState::new),
            deploy_menu: cx.new(DialogState::new),
            language_menu: cx.new(DialogState::new),
            callbacks,
        }
    }
}

fn accent_preset_label(id: &str) -> String {
    match id {
        "steel_blue" => rust_i18n::t!("settings.accent_steel_blue").into_owned(),
        "olive_green" => rust_i18n::t!("settings.accent_olive_green").into_owned(),
        "indigo" => rust_i18n::t!("settings.accent_indigo").into_owned(),
        "amber" => rust_i18n::t!("settings.accent_amber").into_owned(),
        "crimson" => rust_i18n::t!("settings.accent_crimson").into_owned(),
        "slate" => rust_i18n::t!("settings.accent_slate").into_owned(),
        _ => id.to_owned(),
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.store.read(cx).snapshot().clone();
        let settings = &snap.settings.settings;
        let locale = AppLocale::from_language(settings.language);
        let tile_colors = ListItemColors {
            normal: ListItemStateColors {
                container: Some(role_color(ColorRole::SurfaceContainerLow, window, cx)),
                ..ListItemStateColors::default()
            },
            ..ListItemColors::default()
        };

        // --- 1. Directories section (Game Dir + Multi-Install + UserSights + Library Dir) ---
        let game_dir_text = settings
            .game_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| rust_i18n::t!("settings.game_dir_unset").into_owned());
        let has_game_dir = settings.game_dir.is_some();

        let on_detect = Rc::clone(&self.callbacks.on_auto_detect);
        let on_browse_game = Rc::clone(&self.callbacks.on_browse_game_dir);
        let store_open_game = self.store.clone();
        let toast_open_game = Rc::clone(&self.callbacks.on_toast);
        let open_folder_label = rust_i18n::t!("settings.open_folder").into_owned();

        let game_trailing = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .flex_shrink_0()
            .child(
                Button::tonal(
                    "settings-game-detect",
                    rust_i18n::t!("settings.auto_detect").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| on_detect(window, cx)),
            )
            .child(
                Button::outlined(
                    "settings-game-browse",
                    rust_i18n::t!("settings.browse").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| on_browse_game(window, cx)),
            )
            .child(Tooltip::plain(
                "settings-game-open-tip",
                IconButton::standard(
                    "settings-game-open",
                    open_folder_label.clone(),
                    symbol_icon(Symbol::FOLDER_OPEN),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(!has_game_dir)
                .on_activate(move |window, cx| {
                    if let Err(err) = store_open_game.read(cx).open_game_dir() {
                        toast_open_game(format_core_error(&err).into(), window, cx);
                    }
                }),
                open_folder_label.clone(),
            ));

        let mut directories_section = ListSection::segmented("settings-directories-section").item(
            ListItem::new(
                "settings-game-dir-row",
                rust_i18n::t!("settings.game_dir_label").into_owned(),
            )
            .supporting(game_dir_text)
            .leading(symbol_icon(Symbol::SPORTS_ESPORTS))
            .trailing(game_trailing)
            .colors(tile_colors),
        );

        // Multi-installation selector (only when >1 known installation exists)
        if settings.known_game_dirs.len() > 1 {
            let install_options: Vec<ChoiceOption> = settings
                .known_game_dirs
                .iter()
                .map(|rec| {
                    let path_str = rec.path.display().to_string();
                    let label = match &rec.version {
                        Some(v) => format!("{path_str} (v{v})"),
                        None => path_str.clone(),
                    };
                    ChoiceOption::new(path_str, label)
                })
                .collect();
            let selected_install = settings
                .game_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let store_install = self.store.clone();
            let toast_install = Rc::clone(&self.callbacks.on_toast);

            directories_section = directories_section.item(
                ChoiceTile::new(
                    "settings-known-installs-tile",
                    rust_i18n::t!("settings.detected_installs_label").into_owned(),
                    install_options,
                    selected_install,
                )
                .leading(symbol_icon(Symbol::LAYERS))
                .colors(tile_colors)
                .menu_state(&self.install_menu)
                .on_select(move |selected, window, cx| {
                    let path = PathBuf::from(selected.as_ref());
                    let res = store_install.update(cx, |s, cx| s.set_game_dir(path, cx));
                    match res {
                        Ok(_) => toast_install(
                            rust_i18n::t!("settings.game_dir_changed")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        ),
                        Err(err) => toast_install(format_core_error(&err).into(), window, cx),
                    }
                }),
            );
        }

        // UserSights directory selector (when per-UID or legacy dirs discovered)
        if !snap.overview.discovered_user_sights.is_empty() {
            let sights_options: Vec<ChoiceOption> = snap
                .overview
                .discovered_user_sights
                .iter()
                .map(|loc| {
                    let id = loc.path.display().to_string();
                    let label = if let Some(uid) = &loc.account_uid {
                        rust_i18n::t!("settings.user_sights_uid", uid = uid).into_owned()
                    } else {
                        rust_i18n::t!("settings.user_sights_legacy").into_owned()
                    };
                    ChoiceOption::new(id, label)
                })
                .collect();
            let selected_sights = snap
                .overview
                .active_user_sights_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let store_sights = self.store.clone();
            let toast_sights = Rc::clone(&self.callbacks.on_toast);

            directories_section = directories_section.item(
                ChoiceTile::new(
                    "settings-user-sights-tile",
                    rust_i18n::t!("settings.user_sights_label").into_owned(),
                    sights_options,
                    selected_sights,
                )
                .leading(symbol_icon(Symbol::CENTER_FOCUS_STRONG))
                .colors(tile_colors)
                .menu_state(&self.sights_menu)
                .on_select(move |selected, window, cx| {
                    let dir = PathBuf::from(selected.as_ref());
                    store_sights.update(cx, |s, cx| s.set_user_sights_dir(Some(dir), cx));
                    toast_sights(
                        rust_i18n::t!("settings.user_sights_changed")
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    );
                }),
            );
        }

        // Library / Backup directory row (merged inside Directories section)
        let on_browse_backup = Rc::clone(&self.callbacks.on_browse_backup_dir);
        let store_open_backup = self.store.clone();
        let toast_open_backup = Rc::clone(&self.callbacks.on_toast);

        let backup_trailing = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .flex_shrink_0()
            .when_some(snap.settings.library_same_volume, |row, same_vol| {
                let (label, bg, fg) = if same_vol {
                    (
                        rust_i18n::t!("settings.volume_same_hardlink").into_owned(),
                        ColorRole::SecondaryContainer,
                        ColorRole::OnSecondaryContainer,
                    )
                } else {
                    (
                        rust_i18n::t!("settings.volume_cross_copy").into_owned(),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                    )
                };
                row.child(
                    div()
                        .id("settings-backup-volume-pill")
                        .child(tonal_pill_with_id(
                            "settings-backup-volume-pill-inner",
                            &label,
                            bg,
                            fg,
                            false,
                            window,
                            cx,
                        ))
                        .test_support(),
                )
            })
            .child(
                Button::outlined(
                    "settings-backup-browse",
                    rust_i18n::t!("settings.browse").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| on_browse_backup(window, cx)),
            )
            .child(Tooltip::plain(
                "settings-backup-open-tip",
                IconButton::standard(
                    "settings-backup-open",
                    open_folder_label.clone(),
                    symbol_icon(Symbol::FOLDER_OPEN),
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| {
                    if let Err(err) = store_open_backup.read(cx).open_backup_dir() {
                        toast_open_backup(format_core_error(&err).into(), window, cx);
                    }
                }),
                open_folder_label,
            ));

        directories_section = directories_section.item(
            ListItem::new(
                "settings-backup-dir-row",
                rust_i18n::t!("settings.backup_dir_label").into_owned(),
            )
            .supporting(settings.backup_dir.display().to_string())
            .leading(symbol_icon(Symbol::STORAGE))
            .trailing(backup_trailing)
            .colors(tile_colors),
        );

        // --- 2. Appearance section (Theme Mode + Accent Color + Interface Density) ---
        let theme_mode_options = [
            ChoiceOption::new(
                "system",
                rust_i18n::t!("settings.theme_mode_system").into_owned(),
            ),
            ChoiceOption::new(
                "light",
                rust_i18n::t!("settings.theme_mode_light").into_owned(),
            ),
            ChoiceOption::new(
                "dark",
                rust_i18n::t!("settings.theme_mode_dark").into_owned(),
            ),
        ];
        let selected_theme_mode = match settings.theme_mode {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        };
        let store_theme_mode = self.store.clone();
        let toast_theme_mode = Rc::clone(&self.callbacks.on_toast);

        let theme_mode_tile = ChoiceTile::new(
            "settings-theme-mode-tile",
            rust_i18n::t!("settings.theme_mode_label").into_owned(),
            theme_mode_options,
            selected_theme_mode,
        )
        .leading(symbol_icon(Symbol::DARK_MODE))
        .colors(tile_colors)
        .menu_state(&self.theme_mode_menu)
        .on_select(move |selected, window, cx| {
            let next = match selected.as_ref() {
                "light" => ThemeMode::Light,
                "dark" => ThemeMode::Dark,
                _ => ThemeMode::System,
            };
            match store_theme_mode.update(cx, |s, cx| s.set_theme_mode(next, cx)) {
                Ok(()) => {
                    let (seed, density) = {
                        let s = store_theme_mode.read(cx);
                        (s.theme_seed(), s.ui_density())
                    };
                    set_material_theme(
                        build_theme_with(next, window.appearance(), seed, density),
                        cx,
                    );
                    toast_theme_mode(
                        rust_i18n::t!("settings.appearance_changed")
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    );
                }
                Err(err) => toast_theme_mode(format_core_error(&err).into(), window, cx),
            }
        });

        let ring_color = role_color(ColorRole::OnSurface, window, cx);
        let hover_ring_color = role_color(ColorRole::Outline, window, cx);
        let current_seed = settings.theme_seed;

        let mut swatches_row = div().flex().items_center().gap(px(8.)).flex_shrink_0();
        for preset in ACCENT_COLOR_PRESETS {
            let selected = current_seed == preset.argb;
            let swatch_label = accent_preset_label(preset.id);
            let swatch_id = SharedString::from(format!("settings-accent-{}", preset.id));
            let tip_id = SharedString::from(format!("settings-accent-tip-{}", preset.id));
            let store_seed = self.store.clone();
            let toast_seed = Rc::clone(&self.callbacks.on_toast);
            let preset_argb = preset.argb;

            let btn = gpui_base::Button::new(swatch_id)
                .role(Role::Button)
                .accessibility_label(swatch_label.clone())
                .aria_selected(selected)
                .w(px(30.))
                .h(px(30.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .border_2()
                .border_color(if selected {
                    ring_color
                } else {
                    gpui::transparent_black()
                })
                .when(!selected, |b| {
                    b.hover(move |s| s.border_color(hover_ring_color))
                })
                .on_click(move |_, window, cx| {
                    if store_seed.read(cx).theme_seed() == preset_argb {
                        return;
                    }
                    match store_seed.update(cx, |s, cx| s.set_theme_seed(preset_argb, cx)) {
                        Ok(()) => {
                            let (mode, density) = {
                                let s = store_seed.read(cx);
                                (s.theme_mode(), s.ui_density())
                            };
                            set_material_theme(
                                build_theme_with(mode, window.appearance(), preset_argb, density),
                                cx,
                            );
                            toast_seed(
                                rust_i18n::t!("settings.appearance_changed")
                                    .into_owned()
                                    .into(),
                                window,
                                cx,
                            );
                        }
                        Err(err) => toast_seed(format_core_error(&err).into(), window, cx),
                    }
                })
                .child(
                    div()
                        .size(px(22.))
                        .rounded_full()
                        .bg(argb_hsla(preset.argb))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |dot| {
                            dot.child(
                                symbol_icon(Symbol::CHECK)
                                    .size(px(14.))
                                    .color_override(gpui::white()),
                            )
                        }),
                );

            swatches_row = swatches_row.child(Tooltip::plain(tip_id, btn, swatch_label));
        }

        let accent_color_item = ListItem::new(
            "settings-theme-seed-row",
            rust_i18n::t!("settings.accent_color_label").into_owned(),
        )
        .leading(symbol_icon(Symbol::PALETTE))
        .trailing(swatches_row)
        .colors(tile_colors);

        let density_options = [
            ChoiceOption::new(
                "compact",
                rust_i18n::t!("settings.density_compact").into_owned(),
            ),
            ChoiceOption::new(
                "standard",
                rust_i18n::t!("settings.density_standard").into_owned(),
            ),
            ChoiceOption::new(
                "comfortable",
                rust_i18n::t!("settings.density_comfortable").into_owned(),
            ),
        ];
        let selected_density = match settings.ui_density {
            UiDensity::Compact => "compact",
            UiDensity::Standard => "standard",
            UiDensity::Comfortable => "comfortable",
        };
        let store_density = self.store.clone();
        let toast_density = Rc::clone(&self.callbacks.on_toast);

        let density_tile = ChoiceTile::new(
            "settings-ui-density-tile",
            rust_i18n::t!("settings.density_label").into_owned(),
            density_options,
            selected_density,
        )
        .leading(symbol_icon(Symbol::DENSITY_MEDIUM))
        .colors(tile_colors)
        .menu_state(&self.density_menu)
        .on_select(move |selected, window, cx| {
            let next = match selected.as_ref() {
                "compact" => UiDensity::Compact,
                "comfortable" => UiDensity::Comfortable,
                _ => UiDensity::Standard,
            };
            match store_density.update(cx, |s, cx| s.set_ui_density(next, cx)) {
                Ok(()) => {
                    let (mode, seed) = {
                        let s = store_density.read(cx);
                        (s.theme_mode(), s.theme_seed())
                    };
                    set_material_theme(build_theme_with(mode, window.appearance(), seed, next), cx);
                    toast_density(
                        rust_i18n::t!("settings.appearance_changed")
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    );
                }
                Err(err) => toast_density(format_core_error(&err).into(), window, cx),
            }
        });

        let appearance_section = ListSection::segmented("settings-appearance-section")
            .item(theme_mode_tile)
            .item(accent_color_item)
            .item(density_tile);

        // --- 3. General section (Deployment Strategy + Interface Language) ---
        let deploy_options = [
            ChoiceOption::new(
                "auto_hardlink",
                rust_i18n::t!("settings.deploy_hardlink").into_owned(),
            ),
            ChoiceOption::new(
                "always_copy",
                rust_i18n::t!("settings.deploy_copy").into_owned(),
            ),
        ];
        let selected_deploy = match settings.deploy_strategy {
            DeployStrategy::AutoHardlink => "auto_hardlink",
            DeployStrategy::AlwaysCopy => "always_copy",
        };
        let store_deploy = self.store.clone();
        let toast_deploy = Rc::clone(&self.callbacks.on_toast);

        let deploy_tile = ChoiceTile::new(
            "settings-deploy-tile",
            rust_i18n::t!("settings.deploy_strategy_label").into_owned(),
            deploy_options,
            selected_deploy,
        )
        .leading(symbol_icon(Symbol::TUNE))
        .colors(tile_colors)
        .menu_state(&self.deploy_menu)
        .on_select(move |selected, window, cx| {
            let next = match selected.as_ref() {
                "always_copy" => DeployStrategy::AlwaysCopy,
                _ => DeployStrategy::AutoHardlink,
            };
            match store_deploy.update(cx, |s, cx| s.set_deploy_strategy(next, cx)) {
                Ok(()) => toast_deploy(
                    rust_i18n::t!("settings.deploy_changed").into_owned().into(),
                    window,
                    cx,
                ),
                Err(err) => toast_deploy(format_core_error(&err).into(), window, cx),
            }
        });

        let lang_options = [
            ChoiceOption::new(
                AppLocale::ZhCn.as_tag(),
                rust_i18n::t!("settings.language_zh").into_owned(),
            ),
            ChoiceOption::new(
                AppLocale::EnUs.as_tag(),
                rust_i18n::t!("settings.language_en").into_owned(),
            ),
        ];
        let store_lang = self.store.clone();
        let toast_lang = Rc::clone(&self.callbacks.on_toast);

        let language_tile = ChoiceTile::new(
            "settings-language-tile",
            rust_i18n::t!("settings.language_label").into_owned(),
            lang_options,
            locale.as_tag(),
        )
        .leading(symbol_icon(Symbol::LANGUAGE))
        .colors(tile_colors)
        .menu_state(&self.language_menu)
        .on_select(move |selected, window, cx| {
            let Some(next) = AppLocale::from_id(selected.as_ref()) else {
                return;
            };
            if next == store_lang.read(cx).locale() {
                return;
            }
            match store_lang.update(cx, |s, cx| s.set_language(next.to_language(), cx)) {
                Ok(()) => {
                    apply_locale(next, cx);
                    let msg = rust_i18n::t!("settings.language_changed").into_owned();
                    toast_lang(msg.into(), window, cx);
                }
                Err(err) => toast_lang(format_core_error(&err).into(), window, cx),
            }
        });

        let general_section = ListSection::segmented("settings-general-section")
            .item(deploy_tile)
            .item(language_tile);

        let content = div()
            .id("settings-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .w_full()
                    .max_w(px(820.))
                    .mx_auto()
                    .px(px(28.))
                    .py(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child(section_group(
                        rust_i18n::t!("settings.section_directories").into_owned(),
                        directories_section,
                    ))
                    .child(section_group(
                        rust_i18n::t!("settings.section_appearance").into_owned(),
                        appearance_section,
                    ))
                    .child(section_group(
                        rust_i18n::t!("settings.section_general").into_owned(),
                        general_section,
                    )),
            );

        div()
            .relative()
            .size_full()
            .child(content)
            .child(Scrollbar::vertical("settings-scrollbar", &self.scroll))
    }
}

fn section_group(title: String, section: impl IntoElement) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .px(px(4.))
                .child(Text::title_small(title).color(ColorRole::Primary)),
        )
        .child(section)
}
