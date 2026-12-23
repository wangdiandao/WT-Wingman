//! Settings view organized in 4 clean Material 3 `ListSection::segmented` sections:
//! 1. **Directories** (`War Thunder Directory`, multi-install selector, `UserSights`, `Library Directory`)
//! 2. **Appearance** (`Theme Mode`, 6 curated Material 3 Expressive `Accent Color` swatches, `Interface Density`)
//! 3. **General** (`Deployment Strategy`, `Interface Language`, `Backup & Diagnostics`)
//! 4. **About** (`WT-Wingman` brand/version/update status, `Automatically check for updates`, `GitHub Repository`)

use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    PathPromptOptions, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, StyledImage as _, Window, div, img, px,
};
use gpui_material::foundation::set_material_theme;
use gpui_material::theme::{ColorRole, TypeRole};
use gpui_material::{
    Button, Chip, ChoiceOption, ChoiceTile, ControlSize, Dialog, DialogState, IconButton, ListItem,
    ListItemColors, ListItemStateColors, ListSection, Scrollbar, SemanticTone, Switch, Text,
    Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    DEFAULT_GITHUB_REPO_SLUG, DEFAULT_GITHUB_REPO_URL, DeployStrategy, ThemeMode, UiDensity,
    UpdateStage,
};

use crate::i18n::{AppLocale, apply_locale};
use crate::icons::{brand_logo_image, github_icon, symbol_icon};
use crate::store::{AppStore, format_core_error, lock_and_run_for_manage};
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
    /// Trigger a manual GitHub Releases update check.
    pub on_check_updates: ActionFn,
    /// Open the centered Update Dialog for an available/ready update.
    pub on_open_update_dialog: ActionFn,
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
    import_backup_dialog: Entity<DialogState>,
    pending_import_backup_zip: Option<PathBuf>,
    deploy_strategy_busy: bool,
    maintenance_busy: bool,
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
            import_backup_dialog: cx.new(DialogState::new),
            pending_import_backup_zip: None,
            deploy_strategy_busy: false,
            maintenance_busy: false,
            callbacks,
        }
    }

    fn change_deploy_strategy(
        &mut self,
        next: DeployStrategy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.deploy_strategy_busy {
            return;
        }
        let (core, manage_playset_id, current) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.snapshot().settings.settings.deploy_strategy,
            )
        };
        if next == current {
            return;
        }

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        self.deploy_strategy_busy = true;
        cx.notify();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.set_deploy_strategy(next).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.deploy_strategy_busy = false;
                    cx.notify();
                });
                let msg = match res {
                    Ok(Some(report)) if !report.deployed_paths.is_empty() => rust_i18n::t!(
                        "settings.deploy_changed_redeployed",
                        count = report.deployed_paths.len()
                    )
                    .into_owned(),
                    Ok(_) => rust_i18n::t!("settings.deploy_changed").into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn toggle_extra_user_sights_dir(
        &mut self,
        target_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, manage_playset_id, mut next_dirs) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.snapshot()
                    .settings
                    .settings
                    .extra_user_sights_dirs
                    .clone(),
            )
        };
        let target_key = target_dir.to_string_lossy().to_ascii_lowercase();
        if let Some(pos) = next_dirs
            .iter()
            .position(|p| p.to_string_lossy().to_ascii_lowercase() == target_key)
        {
            next_dirs.remove(pos);
        } else {
            next_dirs.push(target_dir);
        }

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |_weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.set_extra_user_sights_dirs(next_dirs).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let msg = match res {
                    Ok(()) => rust_i18n::t!("settings.user_sights_extra_changed").into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn run_export_backup_zip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.maintenance_busy {
            return;
        }
        let (core, default_dir) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.snapshot().settings.settings.backup_dir.clone(),
            )
        };
        let rx = cx.prompt_for_new_path(&default_dir, Some("wt-wingman-backup.zip"));
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let Ok(Ok(Some(out_path))) = rx.await else {
                return;
            };
            let _ = weak.update(cx, |view, cx| {
                view.maintenance_busy = true;
                cx.notify();
            });
            let out_for_bg = out_path.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard
                        .export_config_backup_zip(&out_for_bg, true)
                        .map_err(Box::new)
                })
                .await;

            let _ = cx.update(|window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.maintenance_busy = false;
                    cx.notify();
                });
                let msg = match res {
                    Ok(report) => rust_i18n::t!(
                        "settings.export_backup_done",
                        count = report.exported_files.len()
                    )
                    .into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn prompt_import_backup_zip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.maintenance_busy {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                rust_i18n::t!("settings.import_backup_pick_prompt")
                    .into_owned()
                    .into(),
            ),
        });

        cx.spawn_in(window, async move |weak, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(zip_path) = paths.into_iter().next() else {
                return;
            };
            let _ = weak.update_in(cx, |view, window, cx| {
                view.pending_import_backup_zip = Some(zip_path);
                view.import_backup_dialog
                    .update(cx, |d, cx| d.open(window, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_import_backup_zip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(zip_path) = self.pending_import_backup_zip.take() else {
            return;
        };
        if self.maintenance_busy {
            return;
        }
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        self.maintenance_busy = true;
        cx.notify();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.import_config_backup_zip(&zip_path).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let _ = weak.update(cx, |view, cx| {
                    view.maintenance_busy = false;
                    cx.notify();
                });
                let msg = match res {
                    Ok(report) => {
                        let s = store.read(cx);
                        let next_locale = s.locale();
                        let (mode, seed, density) =
                            (s.theme_mode(), s.theme_seed(), s.ui_density());
                        apply_locale(next_locale, cx);
                        set_material_theme(
                            build_theme_with(mode, window.appearance(), seed, density),
                            cx,
                        );
                        rust_i18n::t!(
                            "settings.import_backup_done",
                            count = report.restored_files.len()
                        )
                        .into_owned()
                    }
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
    }

    fn run_export_diagnostics_zip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.maintenance_busy {
            return;
        }
        let (core, default_dir) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.snapshot().settings.settings.backup_dir.clone(),
            )
        };
        let rx = cx.prompt_for_new_path(&default_dir, Some("wt-wingman-diagnostics.zip"));
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let Ok(Ok(Some(out_path))) = rx.await else {
                return;
            };
            let _ = weak.update(cx, |view, cx| {
                view.maintenance_busy = true;
                cx.notify();
            });
            let out_for_bg = out_path.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard.export_diagnostics_zip(&out_for_bg).map_err(Box::new)
                })
                .await;

            let _ = cx.update(|window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.maintenance_busy = false;
                    cx.notify();
                });
                let msg = match res {
                    Ok(_) => rust_i18n::t!("settings.export_diagnostics_done").into_owned(),
                    Err(err) => format_core_error(&err),
                };
                on_toast(msg.into(), window, cx);
            });
        })
        .detach();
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

            // Multi-account extra UserSights sync targets (only shown when >1 dir is discovered)
            if snap.overview.discovered_user_sights.len() > 1 {
                let primary_key = snap
                    .overview
                    .active_user_sights_dir
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_ascii_lowercase());
                let extra_keys: Vec<String> = settings
                    .extra_user_sights_dirs
                    .iter()
                    .map(|p| p.to_string_lossy().to_ascii_lowercase())
                    .collect();
                let mut chips_row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(6.));
                for (idx, loc) in snap.overview.discovered_user_sights.iter().enumerate() {
                    let loc_key = loc.path.to_string_lossy().to_ascii_lowercase();
                    if primary_key.as_deref() == Some(loc_key.as_str()) {
                        continue;
                    }
                    let label = if let Some(uid) = &loc.account_uid {
                        rust_i18n::t!("settings.user_sights_uid", uid = uid).into_owned()
                    } else {
                        rust_i18n::t!("settings.user_sights_legacy").into_owned()
                    };
                    let selected = extra_keys.iter().any(|k| k == &loc_key);
                    let target_path = loc.path.clone();
                    let weak_extra = cx.entity().downgrade();
                    chips_row = chips_row.child(
                        Chip::filter(
                            SharedString::from(format!("settings-extra-sights-{idx}")),
                            label,
                        )
                        .tonal(true)
                        .selected(selected)
                        .on_change(move |_, window, cx| {
                            let _ = weak_extra.update(cx, |view, cx| {
                                view.toggle_extra_user_sights_dir(target_path.clone(), window, cx);
                            });
                        }),
                    );
                }

                directories_section = directories_section.item(
                    ListItem::new(
                        "settings-user-sights-extra-row",
                        rust_i18n::t!("settings.user_sights_extra_label").into_owned(),
                    )
                    .supporting(rust_i18n::t!("settings.user_sights_extra_desc").into_owned())
                    .leading(symbol_icon(Symbol::SYNC))
                    .trailing(chips_row)
                    .colors(tile_colors),
                );
            }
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
        let allow_hardlink = snap.settings.library_same_volume != Some(false);
        let deploy_options: Vec<ChoiceOption> = if allow_hardlink {
            vec![
                ChoiceOption::new(
                    "auto_hardlink",
                    rust_i18n::t!("settings.deploy_hardlink").into_owned(),
                ),
                ChoiceOption::new(
                    "always_copy",
                    rust_i18n::t!("settings.deploy_copy").into_owned(),
                ),
            ]
        } else {
            vec![ChoiceOption::new(
                "always_copy",
                rust_i18n::t!("settings.deploy_copy").into_owned(),
            )]
        };
        let selected_deploy = if allow_hardlink {
            match settings.deploy_strategy {
                DeployStrategy::AutoHardlink => "auto_hardlink",
                DeployStrategy::AlwaysCopy => "always_copy",
            }
        } else {
            "always_copy"
        };
        let weak_deploy = cx.entity().downgrade();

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
            let _ = weak_deploy.update(cx, |view, cx| {
                view.change_deploy_strategy(next, window, cx);
            });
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

        let weak_export_backup = cx.entity().downgrade();
        let weak_import_backup = cx.entity().downgrade();
        let weak_export_diag = cx.entity().downgrade();
        let maintenance_trailing = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(6.))
            .flex_shrink_0()
            .child(
                Button::tonal(
                    "settings-export-backup-btn",
                    rust_i18n::t!("settings.export_backup_btn").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(self.maintenance_busy)
                .on_activate(move |window, cx| {
                    let _ = weak_export_backup.update(cx, |view, cx| {
                        view.run_export_backup_zip(window, cx);
                    });
                }),
            )
            .child(
                Button::outlined(
                    "settings-import-backup-btn",
                    rust_i18n::t!("settings.import_backup_btn").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(self.maintenance_busy || snap.overview.game_running)
                .on_activate(move |window, cx| {
                    let _ = weak_import_backup.update(cx, |view, cx| {
                        view.prompt_import_backup_zip(window, cx);
                    });
                }),
            )
            .child(
                Button::outlined(
                    "settings-export-diagnostics-btn",
                    rust_i18n::t!("settings.export_diagnostics_btn").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(self.maintenance_busy)
                .on_activate(move |window, cx| {
                    let _ = weak_export_diag.update(cx, |view, cx| {
                        view.run_export_diagnostics_zip(window, cx);
                    });
                }),
            );

        let maintenance_tile = ListItem::new(
            "settings-maintenance-row",
            rust_i18n::t!("settings.maintenance_label").into_owned(),
        )
        .leading(symbol_icon(Symbol::BACKUP))
        .trailing(maintenance_trailing)
        .colors(tile_colors);

        let general_section = ListSection::segmented("settings-general-section")
            .item(deploy_tile)
            .item(language_tile)
            .item(maintenance_tile);

        // --- 4. About section (Brand + Version + Update Status, Auto-Check Updates, GitHub Repo) ---
        let update_state = self.store.read(cx).update_state().clone();
        let latest_result = update_state.latest.as_ref();
        let is_checking = matches!(update_state.stage, UpdateStage::Checking);
        let has_available_update = latest_result.is_some_and(|r| r.has_update);

        let version_pill = div()
            .px(px(10.))
            .py(px(3.))
            .rounded_full()
            .bg(role_color(ColorRole::SecondaryContainer, window, cx))
            .flex_shrink_0()
            .child(
                Text::new(
                    rust_i18n::t!(
                        "settings.about_version_badge",
                        version = env!("CARGO_PKG_VERSION")
                    )
                    .into_owned(),
                )
                .role(TypeRole::LabelMedium)
                .monospace(true)
                .color(ColorRole::OnSecondaryContainer),
            );

        let status_pill: Option<gpui::Div> = match &update_state.stage {
            UpdateStage::Downloading {
                downloaded_bytes,
                total_bytes,
            } => {
                let pct = total_bytes
                    .filter(|&t| t > 0)
                    .map(|t| ((*downloaded_bytes as f64 / t as f64) * 100.0).round() as u32)
                    .unwrap_or(0);
                Some(
                    div()
                        .px(px(10.))
                        .py(px(3.))
                        .rounded_full()
                        .bg(role_color(ColorRole::PrimaryContainer, window, cx))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .flex_shrink_0()
                        .child(
                            Text::new(
                                rust_i18n::t!("settings.about_downloading", percent = pct)
                                    .into_owned(),
                            )
                            .role(TypeRole::LabelMedium)
                            .color(ColorRole::OnPrimaryContainer),
                        ),
                )
            }
            UpdateStage::Verifying => Some(
                div()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(role_color(ColorRole::PrimaryContainer, window, cx))
                    .flex_shrink_0()
                    .child(
                        Text::new(rust_i18n::t!("settings.about_verifying").into_owned())
                            .role(TypeRole::LabelMedium)
                            .color(ColorRole::OnPrimaryContainer),
                    ),
            ),
            UpdateStage::ReadyToInstall { .. } => Some(
                div()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(role_color(ColorRole::TertiaryContainer, window, cx))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .flex_shrink_0()
                    .child(
                        symbol_icon(Symbol::VERIFIED)
                            .size(px(14.))
                            .color_override(role_color(ColorRole::OnTertiaryContainer, window, cx)),
                    )
                    .child(
                        Text::new(rust_i18n::t!("settings.about_ready_to_install").into_owned())
                            .role(TypeRole::LabelMedium)
                            .color(ColorRole::OnTertiaryContainer),
                    ),
            ),
            _ => {
                latest_result.map(|result| {
                    if result.has_update {
                        div()
                            .px(px(10.))
                            .py(px(3.))
                            .rounded_full()
                            .bg(role_color(ColorRole::PrimaryContainer, window, cx))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .flex_shrink_0()
                            .child(div().size(px(6.)).rounded_full().bg(role_color(
                                ColorRole::Primary,
                                window,
                                cx,
                            )))
                            .child(
                                Text::new(
                                    rust_i18n::t!(
                                        "settings.about_update_available",
                                        latest = result.latest_version.as_str()
                                    )
                                    .into_owned(),
                                )
                                .role(TypeRole::LabelMedium)
                                .color(ColorRole::OnPrimaryContainer),
                            )
                    } else {
                        div()
                            .px(px(10.))
                            .py(px(3.))
                            .rounded_full()
                            .bg(role_color(ColorRole::TertiaryContainer, window, cx))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .flex_shrink_0()
                            .child(symbol_icon(Symbol::CHECK).size(px(14.)).color_override(
                                role_color(ColorRole::OnTertiaryContainer, window, cx),
                            ))
                            .child(
                                Text::new(rust_i18n::t!("settings.about_up_to_date").into_owned())
                                    .role(TypeRole::LabelMedium)
                                    .color(ColorRole::OnTertiaryContainer),
                            )
                    }
                })
            }
        };

        let on_check_updates = Rc::clone(&self.callbacks.on_check_updates);
        let check_label = rust_i18n::t!("settings.about_check_updates").into_owned();
        let check_btn = if has_available_update {
            Button::text("settings-check-updates", check_label)
        } else {
            Button::tonal("settings-check-updates", check_label)
        }
        .size(ControlSize::Small)
        .leading_icon(symbol_icon(Symbol::REFRESH))
        .loading(is_checking)
        .on_activate(move |window, cx| on_check_updates(window, cx));

        let mut about_actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .flex_shrink_0()
            .child(check_btn);

        if let Some(result) = latest_result
            && result.has_update
        {
            let on_open_update = Rc::clone(&self.callbacks.on_open_update_dialog);
            about_actions = about_actions.child(
                Button::filled(
                    "settings-view-update-dialog",
                    rust_i18n::t!(
                        "settings.about_view_update",
                        latest = result.latest_version.as_str()
                    )
                    .into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::SYSTEM_UPDATE_ALT))
                .on_activate(move |window, cx| on_open_update(window, cx)),
            );
        }

        let brand_emblem = div()
            .size(px(48.))
            .rounded(px(16.))
            .bg(role_color(ColorRole::PrimaryContainer, window, cx))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .child(
                img(brand_logo_image())
                    .size(px(30.))
                    .object_fit(ObjectFit::Contain),
            );

        let mut identity_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .child(
                Text::title_large("WT-Wingman")
                    .emphasized(true)
                    .color(ColorRole::OnSurface),
            )
            .child(version_pill);
        if let Some(pill) = status_pill {
            identity_row = identity_row.child(pill);
        }

        let brand_row = ListItem::new("settings-about-brand-row", "WT-Wingman")
            .content(
                div()
                    .w_full()
                    .py(px(4.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .min_w_0()
                            .child(brand_emblem)
                            .child(identity_row),
                    )
                    .child(about_actions),
            )
            .colors(tile_colors);

        let auto_check_label = rust_i18n::t!("settings.about_auto_check_updates").into_owned();
        let store_auto_check = self.store.clone();
        let toast_auto_check = Rc::clone(&self.callbacks.on_toast);
        let auto_check_row =
            ListItem::new("settings-auto-check-updates-row", auto_check_label.clone())
                .trailing(
                    Switch::new(
                        "settings-auto-check-updates-switch",
                        auto_check_label,
                        settings.auto_check_updates,
                    )
                    .show_label(false)
                    .on_change(move |enabled, window, cx| {
                        match store_auto_check
                            .update(cx, |s, cx| s.set_auto_check_updates(enabled, cx))
                        {
                            Ok(()) => {
                                let key = if enabled {
                                    "settings.about_auto_check_on_toast"
                                } else {
                                    "settings.about_auto_check_off_toast"
                                };
                                toast_auto_check(
                                    rust_i18n::t!(key).into_owned().into(),
                                    window,
                                    cx,
                                );
                            }
                            Err(err) => {
                                toast_auto_check(format_core_error(&err).into(), window, cx)
                            }
                        }
                    }),
                )
                .colors(tile_colors);

        let toast_repo = Rc::clone(&self.callbacks.on_toast);
        let repo_btn = Button::text("settings-about-github-repo", DEFAULT_GITHUB_REPO_SLUG)
            .size(ControlSize::Small)
            .leading_icon(github_icon())
            .trailing_icon(symbol_icon(Symbol::OPEN_IN_NEW))
            .on_activate(move |window, cx| {
                if let Err(err) = wingman_sys::open_url(DEFAULT_GITHUB_REPO_URL) {
                    toast_repo(err.to_string().into(), window, cx);
                }
            });

        let repo_row = ListItem::new(
            "settings-about-repo-row",
            rust_i18n::t!("settings.about_github_repo").into_owned(),
        )
        .trailing(repo_btn)
        .colors(tile_colors);

        let about_section = ListSection::segmented("settings-about-section")
            .item(brand_row)
            .item(auto_check_row)
            .item(repo_row);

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
                    ))
                    .child(section_group(
                        rust_i18n::t!("settings.section_about").into_owned(),
                        about_section,
                    )),
            );

        let pending_zip_name = self
            .pending_import_backup_zip
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let weak_confirm_import = cx.entity().downgrade();
        let import_backup_dialog = Dialog::new(
            "settings-import-backup-dialog",
            &self.import_backup_dialog,
            rust_i18n::t!("settings.import_backup_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::RESTORE).size(px(24.)))
        .description(
            rust_i18n::t!("settings.import_backup_desc", file = pending_zip_name).into_owned(),
        )
        .confirm_tone(SemanticTone::Warning)
        .on_confirm(
            rust_i18n::t!("settings.import_backup_confirm").into_owned(),
            move |window, cx| {
                let _ = weak_confirm_import.update(cx, |view, cx| {
                    view.confirm_import_backup_zip(window, cx);
                });
            },
        );

        div()
            .relative()
            .size_full()
            .child(content)
            .child(Scrollbar::vertical("settings-scrollbar", &self.scroll))
            .child(import_backup_dialog)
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
