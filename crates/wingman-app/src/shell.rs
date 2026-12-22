//! Root desktop application shell with custom `TitleBar`, animated collapsible 3-item sidebar,
//! window-wide `ExternalPaths` drag-and-drop import, global Playset dialogs, Import Confirmation
//! SideSheet, and `SnackbarHost`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, AsyncWindowContext, Bounds, Context, Entity, ExternalPaths, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement, PathPromptOptions,
    Render, ScrollHandle, SharedString, Styled, StyledImage as _, Subscription, Task, Window,
    WindowBounds, WindowOptions, div, img, px, size,
};
use gpui_material::foundation::{animate, current_material_theme, set_material_theme};
use gpui_material::theme::{ColorRole, LogicalEdges, MotionKind, MotionSpeed};
use gpui_material::window_chrome::{
    CaptionButtonLabels, TitleBar, TitleBarColors, title_bar_window_options_with_height,
};
use gpui_material::{
    Button, ButtonColors, ButtonVariant, Checkbox, CheckboxState, ControlSize, Dialog, DialogState,
    IconButton, LinearProgress, SemanticTone, Snackbar, SnackbarHost, Text, TextField,
    TextFieldEvent, TextFieldState, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    CommitImportOptions, DEFAULT_GITHUB_RELEASES_PAGE, GitHubUpdateChecker, HttpUpdateDownloader,
    IncompleteReason, ModKind, RejectedReason, SniffOutcome, SniffResult, UnsupportedKind,
    UpdateChecker, UpdateDownloader, UpdateInstaller, UpdateRuntimeState, UpdateStage,
    WindowsNsisInstaller,
};

use crate::components::adopt_sheet::{AdoptSession, AdoptSheetCallbacks, render_adopt_sheet};
use crate::components::import_sheet::{
    ImportSession, ImportSheetCallbacks, localized_import_preview_labels, needs_confirmation_sheet,
    render_import_sheet,
};
use crate::components::playset_menu::PlaysetMenuActions;
use crate::components::preview_pane::{PreviewLightboxProps, render_preview_lightbox};
use crate::components::update_dialog::{
    UpdateDialogCallbacks, render_update_dialog, should_auto_prompt_update,
};
use crate::features::home::HomeView;
use crate::features::manage::{ManageCallbacks, ManageView, evict_mod_preview_assets};
use crate::features::settings::{SettingsCallbacks, SettingsView};
use crate::i18n::apply_locale;
use crate::icons::{brand_logo_image, symbol_icon, symbol_icon_filled};
use crate::store::{
    AppStore, ManageCategory, SidebarRoute, commit_import_for_manage_on_core,
    commit_imports_batch_for_manage_on_core, discard_staged_on_core, format_core_error,
    lock_and_run_for_manage, sniff_staged_on_core,
};
use crate::theme::{build_theme_with, role_color};

const TITLE_BAR_HEIGHT_PX: f32 = 44.0;
const DEFAULT_WIDTH_PX: f32 = 1120.0;
const DEFAULT_HEIGHT_PX: f32 = 720.0;
const MIN_WIDTH_PX: f32 = 820.0;
const MIN_HEIGHT_PX: f32 = 520.0;
const SIDEBAR_EXPANDED_PX: f32 = 196.0;
const SIDEBAR_COLLAPSED_PX: f32 = 79.0;
const SIDEBAR_PAD_X_PX: f32 = 10.0;
const SNACKBAR_WIDTH_PX: f32 = 360.0;
const SNACKBAR_BOTTOM_OFFSET_PX: f32 = 20.0;
const SNACKBAR_RIGHT_OFFSET_PX: f32 = 24.0;
const GAME_STATUS_POLL_INTERVAL: Duration = Duration::from_secs(3);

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

/// Where the "New Playset" dialog was opened from so Home and Manage stay decoupled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreatePlaysetOrigin {
    Home,
    Manage,
}

/// Root desktop shell owning navigation, sidebar state, [`AppStore`], feature views,
/// global playset & deletion dialogs, import confirmation side sheet, and [`SnackbarHost`].
pub struct AppShell {
    store: Entity<AppStore>,
    focus_handle: FocusHandle,
    route: SidebarRoute,
    sidebar_expanded: bool,
    home: Entity<HomeView>,
    manage: Entity<ManageView>,
    settings: Entity<SettingsView>,
    snackbar: Entity<SnackbarHost>,

    // New Playset dialog state
    create_playset_dialog: Entity<DialogState>,
    create_playset_input: Entity<TextFieldState>,
    create_playset_origin: CreatePlaysetOrigin,
    create_playset_activate: bool,
    create_playset_error: Option<SharedString>,

    // Rename Playset dialog state
    rename_playset_dialog: Entity<DialogState>,
    rename_playset_input: Entity<TextFieldState>,
    pending_rename_playset: Option<(String, String)>,
    rename_playset_error: Option<SharedString>,

    // Duplicate Playset dialog state
    duplicate_playset_dialog: Entity<DialogState>,
    duplicate_playset_input: Entity<TextFieldState>,
    pending_duplicate_playset: Option<(String, String, CreatePlaysetOrigin)>,
    duplicate_playset_error: Option<SharedString>,

    // Delete Playset confirmation dialog state
    delete_playset_dialog: Entity<DialogState>,
    pending_delete_playset: Option<(String, String)>,

    // Delete Mod confirmation dialog state
    delete_mod_dialog: Entity<DialogState>,
    pending_delete_mod: Option<(ModKind, String, String)>,

    // Import confirmation SideSheet + sequential drop queue
    import_sheet_state: Entity<DialogState>,
    import_sheet_scroll: ScrollHandle,
    sight_scope_input: Entity<TextFieldState>,
    import_session: Option<ImportSession>,
    import_preview_lightbox_open: bool,
    import_lightbox_focus: FocusHandle,
    import_lightbox_scroll: ScrollHandle,
    import_queue: VecDeque<PathBuf>,
    import_in_flight: bool,

    // Import error/rejected/unsupported alert dialog
    import_error_dialog: Entity<DialogState>,
    import_error_message: SharedString,

    // Two-stage Local Surface Adoption confirmation SideSheet
    adopt_sheet_state: Entity<DialogState>,
    adopt_sheet_scroll: ScrollHandle,
    adopt_session: Option<AdoptSession>,
    adopt_scanning: bool,

    // In-app Update Dialog state
    update_dialog_state: Entity<DialogState>,
    update_dialog_scroll: ScrollHandle,

    // Tracks whether the active GPUI drag is an OS ExternalPaths file drop (never internal DnD)
    dragging_external_paths: bool,

    // Route-aware store notification tracking so hidden tabs do not re-render on background updates
    store_notify_gen: u64,
    home_synced_gen: u64,
    manage_synced_gen: u64,
    settings_synced_gen: u64,

    _subscriptions: Vec<Subscription>,
    _game_status_poll_task: Task<()>,
    _startup_update_check_task: Task<()>,
}

impl AppShell {
    /// Constructs the desktop shell bound to an initialized [`AppStore`].
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        wingman_editor::init(cx);
        let (initial_locale, initial_mode, initial_seed, initial_density) = {
            let s = store.read(cx);
            (s.locale(), s.theme_mode(), s.theme_seed(), s.ui_density())
        };
        apply_locale(initial_locale, cx);
        if initial_mode != wingman_core::ThemeMode::System
            || initial_seed != crate::theme::DEFAULT_SEED_ARGB
            || initial_density != wingman_core::UiDensity::Standard
        {
            set_material_theme(
                build_theme_with(
                    initial_mode,
                    window.appearance(),
                    initial_seed,
                    initial_density,
                ),
                cx,
            );
        }

        let snackbar = cx.new(|_| SnackbarHost::default());
        let create_playset_dialog = cx.new(DialogState::new);
        let create_playset_input = cx.new(|cx| TextFieldState::new(window, cx));
        let rename_playset_dialog = cx.new(DialogState::new);
        let rename_playset_input = cx.new(|cx| TextFieldState::new(window, cx));
        let duplicate_playset_dialog = cx.new(DialogState::new);
        let duplicate_playset_input = cx.new(|cx| TextFieldState::new(window, cx));
        let delete_playset_dialog = cx.new(DialogState::new);
        let delete_mod_dialog = cx.new(DialogState::new);
        let import_sheet_state = cx.new(DialogState::new);
        let sight_scope_input = cx.new(|cx| TextFieldState::new(window, cx));
        let import_error_dialog = cx.new(DialogState::new);
        let adopt_sheet_state = cx.new(DialogState::new);
        let update_dialog_state = cx.new(DialogState::new);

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
        let home_playset_actions = PlaysetMenuActions {
            on_select: {
                let weak = weak_shell.clone();
                Rc::new(move |id, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.switch_playset(id, window, cx);
                    });
                })
            },
            on_create: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_create_playset_dialog(CreatePlaysetOrigin::Home, window, cx);
                    });
                })
            },
            on_rename: {
                let weak = weak_shell.clone();
                Rc::new(move |id, name, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_rename_playset_dialog(id, name, window, cx);
                    });
                })
            },
            on_clone: {
                let weak = weak_shell.clone();
                Rc::new(move |id, name, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.clone_playset(id, name, CreatePlaysetOrigin::Home, window, cx);
                    });
                })
            },
            on_duplicate: Some({
                let weak = weak_shell.clone();
                Rc::new(move |id, name, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_duplicate_playset_dialog(
                            id,
                            name,
                            CreatePlaysetOrigin::Home,
                            window,
                            cx,
                        );
                    });
                })
            }),
            on_delete: {
                let weak = weak_shell.clone();
                Rc::new(move |id, name, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_delete_playset_dialog(id, name, window, cx);
                    });
                })
            },
        };
        let manage_playset_actions = PlaysetMenuActions {
            on_select: {
                let weak = weak_shell.clone();
                Rc::new(move |id, _window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.select_manage_playset(id, cx);
                    });
                })
            },
            on_create: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_create_playset_dialog(CreatePlaysetOrigin::Manage, window, cx);
                    });
                })
            },
            on_rename: Rc::clone(&home_playset_actions.on_rename),
            on_clone: {
                let weak = weak_shell.clone();
                Rc::new(move |id, name, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.clone_playset(id, name, CreatePlaysetOrigin::Manage, window, cx);
                    });
                })
            },
            on_duplicate: Some({
                let weak = weak_shell.clone();
                Rc::new(move |id, name, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_duplicate_playset_dialog(
                            id,
                            name,
                            CreatePlaysetOrigin::Manage,
                            window,
                            cx,
                        );
                    });
                })
            }),
            on_delete: Rc::clone(&home_playset_actions.on_delete),
        };

        let home = cx.new({
            let store = store.clone();
            let ps_actions = home_playset_actions;
            let weak_manage = weak_shell.clone();
            let weak_settings = weak_shell.clone();
            let weak_detect = weak_shell.clone();
            move |_| {
                HomeView::new(
                    store,
                    ps_actions,
                    move |category, _, cx| {
                        let _ = weak_manage.update(cx, |shell, cx| {
                            shell.navigate_to_manage(category, cx);
                        });
                    },
                    move |_, cx| {
                        let _ = weak_settings.update(cx, |shell, cx| {
                            shell.set_route(SidebarRoute::Settings, cx);
                        });
                    },
                    move |window, cx| {
                        let _ = weak_detect.update(cx, |shell, cx| {
                            shell.run_auto_detect_games(window, cx);
                        });
                    },
                )
            }
        });

        let manage_callbacks = ManageCallbacks {
            on_import_files: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.prompt_import_files(window, cx));
                })
            },
            on_import_folder: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.prompt_import_folder(window, cx));
                })
            },
            on_adopt_local: {
                let weak = weak_shell.clone();
                Rc::new(move |filter_kind, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.run_scan_local_surfaces(filter_kind, window, cx);
                    });
                })
            },
            on_toggle_mod: {
                let weak = weak_shell.clone();
                Rc::new(move |kind, id, name, enabled, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.toggle_mod(kind, id, name, enabled, window, cx);
                    });
                })
            },
            on_reorder_sound: {
                let weak = weak_shell.clone();
                Rc::new(move |id, name, target_index, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.reorder_sound(id, name, target_index, window, cx);
                    });
                })
            },
            on_reveal_mod: {
                let weak = weak_shell.clone();
                Rc::new(move |kind, id, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Err(err) = shell.store.read(cx).reveal_mod(kind, &id) {
                            shell.show_toast(format_core_error(&err), window, cx);
                        }
                    });
                })
            },
            on_delete_mod: {
                let weak = weak_shell.clone();
                Rc::new(move |kind, id, name, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_delete_mod_dialog(kind, id, name, window, cx);
                    });
                })
            },
            on_toast: Rc::new(make_toast()),
        };

        let manage = cx.new(|cx| {
            ManageView::new(
                store.clone(),
                ManageCategory::Skins,
                manage_playset_actions,
                manage_callbacks,
                window,
                cx,
            )
        });

        let settings_callbacks = SettingsCallbacks {
            on_auto_detect: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.run_auto_detect_games(window, cx));
                })
            },
            on_browse_game_dir: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.prompt_game_dir(window, cx));
                })
            },
            on_browse_backup_dir: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.prompt_backup_dir(window, cx));
                })
            },
            on_check_updates: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.check_for_updates(false, window, cx));
                })
            },
            on_open_update_dialog: {
                let weak = weak_shell.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.open_update_dialog(window, cx));
                })
            },
            on_toast: Rc::new(make_toast()),
        };

        let settings = cx.new({
            let store = store.clone();
            move |cx| SettingsView::new(store, settings_callbacks, cx)
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe(&store, |this, _, cx| {
            this.store_notify_gen = this.store_notify_gen.wrapping_add(1);
            match this.route {
                SidebarRoute::Home => {
                    this.home_synced_gen = this.store_notify_gen;
                    this.home.update(cx, |_, cx| cx.notify());
                }
                SidebarRoute::Manage => {
                    this.manage_synced_gen = this.store_notify_gen;
                    this.manage.update(cx, |m, cx| {
                        m.notify_localization(cx);
                        cx.notify();
                    });
                }
                SidebarRoute::Settings => {
                    this.settings_synced_gen = this.store_notify_gen;
                    this.settings.update(cx, |_, cx| cx.notify());
                }
            }
            cx.notify();
        }));
        subscriptions.push(cx.observe_window_appearance(window, |this, window, cx| {
            let (mode, seed, density) = {
                let s = this.store.read(cx);
                (s.theme_mode(), s.theme_seed(), s.ui_density())
            };
            set_material_theme(
                build_theme_with(mode, window.appearance(), seed, density),
                cx,
            );
        }));
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_game_running_async(window, cx);
            }
        }));
        subscriptions.push(cx.subscribe_in(
            &create_playset_input,
            window,
            |this, _, event: &TextFieldEvent, window, cx| match event {
                TextFieldEvent::Change if this.create_playset_error.is_some() => {
                    this.create_playset_error = None;
                    cx.notify();
                }
                TextFieldEvent::PressEnter { .. } if this.submit_create_playset(window, cx) => {
                    this.create_playset_dialog
                        .update(cx, |d, cx| d.close(window, cx));
                }
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &rename_playset_input,
            window,
            |this, _, event: &TextFieldEvent, window, cx| match event {
                TextFieldEvent::Change if this.rename_playset_error.is_some() => {
                    this.rename_playset_error = None;
                    cx.notify();
                }
                TextFieldEvent::PressEnter { .. } if this.submit_rename_playset(window, cx) => {
                    this.rename_playset_dialog
                        .update(cx, |d, cx| d.close(window, cx));
                }
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &duplicate_playset_input,
            window,
            |this, _, event: &TextFieldEvent, window, cx| match event {
                TextFieldEvent::Change if this.duplicate_playset_error.is_some() => {
                    this.duplicate_playset_error = None;
                    cx.notify();
                }
                TextFieldEvent::PressEnter { .. } if this.submit_duplicate_playset(window, cx) => {
                    this.duplicate_playset_dialog
                        .update(cx, |d, cx| d.close(window, cx));
                }
                _ => {}
            },
        ));

        let poll_store = store.clone();
        let game_status_poll_task = cx.spawn_in(window, async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(GAME_STATUS_POLL_INTERVAL)
                    .await;
                if !Self::poll_game_running_once(&poll_store, cx).await {
                    break;
                }
            }
        });

        let auto_check_on_startup = !cfg!(test)
            && !cfg!(feature = "test-support")
            && store
                .read(cx)
                .snapshot()
                .settings
                .settings
                .auto_check_updates;
        let startup_update_check_task = cx.spawn_in(window, async move |weak, cx| {
            if !auto_check_on_startup {
                return;
            }
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = weak.update_in(cx, |shell, window, cx| {
                shell.check_for_updates(true, window, cx);
            });
        });

        Self {
            store,
            focus_handle: cx.focus_handle(),
            route: SidebarRoute::Home,
            sidebar_expanded: true,
            home,
            manage,
            settings,
            snackbar,
            create_playset_dialog,
            create_playset_input,
            create_playset_origin: CreatePlaysetOrigin::Home,
            create_playset_activate: true,
            create_playset_error: None,
            rename_playset_dialog,
            rename_playset_input,
            pending_rename_playset: None,
            rename_playset_error: None,
            duplicate_playset_dialog,
            duplicate_playset_input,
            pending_duplicate_playset: None,
            duplicate_playset_error: None,
            delete_playset_dialog,
            pending_delete_playset: None,
            delete_mod_dialog,
            pending_delete_mod: None,
            import_sheet_state,
            import_sheet_scroll: ScrollHandle::new(),
            sight_scope_input,
            import_session: None,
            import_preview_lightbox_open: false,
            import_lightbox_focus: cx.focus_handle(),
            import_lightbox_scroll: ScrollHandle::new(),
            import_queue: VecDeque::new(),
            import_in_flight: false,
            import_error_dialog,
            import_error_message: SharedString::default(),
            adopt_sheet_state,
            adopt_sheet_scroll: ScrollHandle::new(),
            adopt_session: None,
            adopt_scanning: false,
            update_dialog_state,
            update_dialog_scroll: ScrollHandle::new(),
            dragging_external_paths: false,
            store_notify_gen: 0,
            home_synced_gen: 0,
            manage_synced_gen: 0,
            settings_synced_gen: 0,
            _subscriptions: subscriptions,
            _game_status_poll_task: game_status_poll_task,
            _startup_update_check_task: startup_update_check_task,
        }
    }

    fn open_update_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_dialog_state
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn check_for_updates(&mut self, automatic: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current_state = self.store.read(cx).update_state().clone();
        if matches!(current_state.stage, UpdateStage::Checking) || current_state.stage.is_busy() {
            return;
        }

        let checking_state = UpdateRuntimeState {
            stage: UpdateStage::Checking,
            latest: current_state.latest.clone(),
            last_checked_unix_secs: current_state.last_checked_unix_secs,
            triggered_automatically: automatic,
        };
        self.store
            .update(cx, |s, cx| s.set_update_state(checking_state, cx));

        let store = self.store.clone();
        let current_version = env!("CARGO_PKG_VERSION").to_owned();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { GitHubUpdateChecker::default().check_latest(&current_version) })
                .await;

            let now_unix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_secs()).ok());

            let _ = weak.update_in(cx, |shell, window, cx| match res {
                Ok(result) => {
                    let has_update = result.has_update;
                    let latest_ver = result.latest_version.clone();
                    let stage = if has_update {
                        UpdateStage::Available
                    } else {
                        UpdateStage::UpToDate
                    };
                    let next_state = UpdateRuntimeState {
                        stage: stage.clone(),
                        latest: Some(result.clone()),
                        last_checked_unix_secs: now_unix,
                        triggered_automatically: automatic,
                    };
                    store.update(cx, |s, cx| s.set_update_state(next_state, cx));

                    if automatic {
                        let (auto_enabled, skipped, prompted) = {
                            let s = store.read(cx);
                            let cfg = &s.snapshot().settings.settings;
                            (
                                cfg.auto_check_updates,
                                cfg.skipped_update_version.clone(),
                                s.auto_update_prompted_version().map(str::to_owned),
                            )
                        };
                        if should_auto_prompt_update(
                            Some(&result),
                            &stage,
                            true,
                            auto_enabled,
                            skipped.as_deref(),
                            prompted.as_deref(),
                        ) {
                            store.update(cx, |s, _| {
                                s.mark_auto_update_prompted(latest_ver);
                            });
                            shell.open_update_dialog(window, cx);
                        }
                    } else if has_update {
                        shell.show_toast(
                            rust_i18n::t!("settings.about_update_found_toast", latest = latest_ver)
                                .into_owned(),
                            window,
                            cx,
                        );
                        shell.open_update_dialog(window, cx);
                    } else {
                        shell.show_toast(
                            rust_i18n::t!(
                                "settings.about_up_to_date_toast",
                                version = env!("CARGO_PKG_VERSION")
                            )
                            .into_owned(),
                            window,
                            cx,
                        );
                    }
                }
                Err(err) => {
                    let msg = err.to_string();
                    let prev = store.read(cx).update_state().clone();
                    let next_state = UpdateRuntimeState {
                        stage: if automatic {
                            UpdateStage::Idle
                        } else {
                            UpdateStage::Failed {
                                message: msg.clone(),
                            }
                        },
                        latest: prev.latest,
                        last_checked_unix_secs: now_unix,
                        triggered_automatically: automatic,
                    };
                    store.update(cx, |s, cx| s.set_update_state(next_state, cx));
                    if !automatic {
                        shell.show_toast(
                            rust_i18n::t!("settings.about_update_check_failed", error = msg)
                                .into_owned(),
                            window,
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    fn download_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (asset, updates_dir, prev_state) = {
            let s = self.store.read(cx);
            let st = s.update_state().clone();
            if st.stage.is_busy() {
                return;
            }
            let Some(asset) = st.latest.as_ref().and_then(|r| r.installer_asset.clone()) else {
                return;
            };
            (asset, s.updates_dir(), st)
        };

        let cancel = Arc::new(AtomicBool::new(false));
        self.store.update(cx, |s, cx| {
            s.set_update_download_cancel(Some(Arc::clone(&cancel)));
            s.set_update_state(
                UpdateRuntimeState {
                    stage: UpdateStage::Downloading {
                        downloaded_bytes: 0,
                        total_bytes: asset.size_bytes,
                    },
                    latest: prev_state.latest.clone(),
                    last_checked_unix_secs: prev_state.last_checked_unix_secs,
                    triggered_automatically: prev_state.triggered_automatically,
                },
                cx,
            );
        });

        let store = self.store.clone();
        let (prog_tx, prog_rx) = std::sync::mpsc::channel();
        let cancel_for_bg = Arc::clone(&cancel);

        cx.spawn_in(window, async move |weak, cx| {
            let download_task = cx.background_executor().spawn(async move {
                let on_progress: wingman_core::UpdateDownloadProgressFn = Arc::new(move |p| {
                    let _ = prog_tx.send(p);
                });
                HttpUpdateDownloader::new().download_installer(
                    &asset,
                    &updates_dir,
                    cancel_for_bg,
                    on_progress,
                )
            });

            // Poll progress channel smoothly while download runs in background.
            let prog_store = store.clone();
            let prog_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest_progress = None;
                    while let Ok(p) = prog_rx.try_recv() {
                        latest_progress = Some(p);
                    }
                    if let Some(p) = latest_progress {
                        let _ = cx.update(|_, cx| {
                            prog_store.update(cx, |s, cx| s.update_download_progress(p, cx));
                        });
                    }
                    let still_downloading = cx
                        .update(|_, cx| {
                            matches!(
                                prog_store.read(cx).update_state().stage,
                                UpdateStage::Downloading { .. }
                            )
                        })
                        .unwrap_or(false);
                    if !still_downloading {
                        break;
                    }
                }
            });

            let result = download_task.await;
            drop(prog_task);

            let _ = weak.update_in(cx, |shell, window, cx| {
                store.update(cx, |s, _| s.set_update_download_cancel(None));
                let cur = store.read(cx).update_state().clone();
                match result {
                    Ok(installer_path) => {
                        store.update(cx, |s, cx| {
                            s.set_update_state(
                                UpdateRuntimeState {
                                    stage: UpdateStage::ReadyToInstall { installer_path },
                                    latest: cur.latest,
                                    last_checked_unix_secs: cur.last_checked_unix_secs,
                                    triggered_automatically: cur.triggered_automatically,
                                },
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        if msg.to_ascii_lowercase().contains("cancelled") {
                            store.update(cx, |s, cx| {
                                s.set_update_state(
                                    UpdateRuntimeState {
                                        stage: UpdateStage::Available,
                                        latest: cur.latest,
                                        last_checked_unix_secs: cur.last_checked_unix_secs,
                                        triggered_automatically: cur.triggered_automatically,
                                    },
                                    cx,
                                );
                            });
                            shell.show_toast(
                                rust_i18n::t!("update_dialog.cancelled_toast").into_owned(),
                                window,
                                cx,
                            );
                        } else {
                            store.update(cx, |s, cx| {
                                s.set_update_state(
                                    UpdateRuntimeState {
                                        stage: UpdateStage::Failed { message: msg },
                                        latest: cur.latest,
                                        last_checked_unix_secs: cur.last_checked_unix_secs,
                                        triggered_automatically: cur.triggered_automatically,
                                    },
                                    cx,
                                );
                            });
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn cancel_update_download(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, _| s.cancel_update_download());
    }

    fn install_downloaded_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installer_path) = self
            .store
            .read(cx)
            .update_state()
            .ready_installer_path()
            .map(PathBuf::from)
        else {
            return;
        };

        let cur = self.store.read(cx).update_state().clone();
        self.store.update(cx, |s, cx| {
            s.set_update_state(
                UpdateRuntimeState {
                    stage: UpdateStage::Installing,
                    latest: cur.latest.clone(),
                    last_checked_unix_secs: cur.last_checked_unix_secs,
                    triggered_automatically: cur.triggered_automatically,
                },
                cx,
            );
        });

        match WindowsNsisInstaller.launch_installer(&installer_path) {
            Ok(()) => {
                // Gracefully quit so NSIS can swap wt-wingman.exe cleanly and relaunch.
                cx.quit();
            }
            Err(err) => {
                let msg = err.to_string();
                self.store.update(cx, |s, cx| {
                    s.set_update_state(
                        UpdateRuntimeState {
                            stage: UpdateStage::Failed { message: msg },
                            latest: cur.latest,
                            last_checked_unix_secs: cur.last_checked_unix_secs,
                            triggered_automatically: cur.triggered_automatically,
                        },
                        cx,
                    );
                });
                let _ = window;
            }
        }
    }

    fn open_update_release_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self
            .store
            .read(cx)
            .update_state()
            .latest
            .as_ref()
            .map(|r| r.release_url.clone())
            .unwrap_or_else(|| DEFAULT_GITHUB_RELEASES_PAGE.to_owned());
        if let Err(err) = wingman_sys::open_url(&url) {
            self.show_toast(err.to_string(), window, cx);
        }
    }

    fn skip_current_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = self
            .store
            .read(cx)
            .update_state()
            .latest
            .as_ref()
            .map(|r| r.latest_version.clone());
        let Some(version) = version else {
            return;
        };
        match self.store.update(cx, |s, cx| {
            s.set_skipped_update_version(Some(version.clone()), cx)
        }) {
            Ok(()) => {
                self.update_dialog_state
                    .update(cx, |d, cx| d.close(window, cx));
                self.show_toast(
                    rust_i18n::t!("update_dialog.skipped_toast", version = version).into_owned(),
                    window,
                    cx,
                );
            }
            Err(err) => self.show_toast(format_core_error(&err), window, cx),
        }
    }

    /// Performs a lightweight background check for running War Thunder processes **without
    /// acquiring `WingmanCore`'s mutex**, and refreshes only the lightweight process state
    /// (`refresh_running_processes`) when the running state actually changes.
    async fn poll_game_running_once(store: &Entity<AppStore>, cx: &mut AsyncWindowContext) -> bool {
        let Ok((prev_running, checker, core, manage_playset_id)) = cx.update(|_, cx| {
            let s = store.read(cx);
            (
                s.snapshot().overview.game_running,
                s.process_checker(),
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
            )
        }) else {
            return false;
        };

        let refreshed = cx
            .background_executor()
            .spawn(async move {
                let running_now = checker.is_war_thunder_running();
                if running_now == prev_running {
                    return None;
                }
                let (_, active, manage) = lock_and_run_for_manage(&core, manage_playset_id, |c| {
                    c.refresh_running_processes();
                    Ok(())
                });
                Some((active, manage))
            })
            .await;

        if let Some((active, manage)) = refreshed {
            return cx
                .update(|_, cx| {
                    store.update(cx, |s, cx| s.apply_snapshots(active, manage, cx));
                })
                .is_ok();
        }
        true
    }

    fn check_game_running_async(&self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        cx.spawn_in(window, async move |_, cx| {
            let _ = Self::poll_game_running_once(&store, cx).await;
        })
        .detach();
    }

    fn show_toast(&self, message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let msg = message.into();
        self.snackbar.update(cx, |host, cx| {
            host.replace(Snackbar::new(msg), window, cx);
        });
    }

    fn set_route(&mut self, route: SidebarRoute, cx: &mut Context<Self>) {
        self.route = route;
        match route {
            SidebarRoute::Home if self.home_synced_gen != self.store_notify_gen => {
                self.home_synced_gen = self.store_notify_gen;
                self.home.update(cx, |_, cx| cx.notify());
            }
            SidebarRoute::Manage if self.manage_synced_gen != self.store_notify_gen => {
                self.manage_synced_gen = self.store_notify_gen;
                self.manage.update(cx, |m, cx| {
                    m.notify_localization(cx);
                    cx.notify();
                });
            }
            SidebarRoute::Settings if self.settings_synced_gen != self.store_notify_gen => {
                self.settings_synced_gen = self.store_notify_gen;
                self.settings.update(cx, |_, cx| cx.notify());
            }
            _ => {}
        }
        cx.notify();
    }

    fn navigate_to_manage(&mut self, category: Option<ManageCategory>, cx: &mut Context<Self>) {
        self.set_route(SidebarRoute::Manage, cx);
        if let Some(cat) = category {
            self.manage
                .update(cx, |view, cx| view.set_category(cat, cx));
        }
    }

    // -------------------------------------------------------------------------
    // Playset CRUD & Switching
    // -------------------------------------------------------------------------

    fn open_create_playset_dialog(
        &mut self,
        origin: CreatePlaysetOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create_playset_origin = origin;
        self.create_playset_error = None;
        self.create_playset_activate = origin == CreatePlaysetOrigin::Home;
        self.create_playset_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.create_playset_dialog
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn submit_create_playset(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let raw_name = self.create_playset_input.read(cx).value().to_string();
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            self.create_playset_error =
                Some(rust_i18n::t!("playset.empty_name_err").into_owned().into());
            cx.notify();
            return false;
        }

        let game_running = self.store.read(cx).snapshot().overview.game_running;
        match self.store.update(cx, |s, cx| s.create_playset(trimmed, cx)) {
            Ok(created) => {
                self.create_playset_error = None;
                let msg = rust_i18n::t!("playset.created_toast", name = created.name).into_owned();
                self.show_toast(msg, window, cx);
                match self.create_playset_origin {
                    CreatePlaysetOrigin::Manage => {
                        // Switch only Manage's editing selection to the new playset so the user
                        // can immediately configure it without altering Home's deployed playset.
                        self.store
                            .update(cx, |s, cx| s.set_manage_playset_id(Some(created.id), cx));
                    }
                    CreatePlaysetOrigin::Home => {
                        if !game_running && self.create_playset_activate {
                            self.switch_playset(Some(created.id), window, cx);
                        }
                    }
                }
                true
            }
            Err(err) => {
                self.create_playset_error = Some(format_core_error(&err).into());
                cx.notify();
                false
            }
        }
    }

    fn open_rename_playset_dialog(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rename_playset_error = None;
        self.pending_rename_playset = Some((id, name.clone()));
        self.rename_playset_input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        self.rename_playset_dialog
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn submit_rename_playset(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((id, _)) = self.pending_rename_playset.clone() else {
            return true;
        };
        let raw_name = self.rename_playset_input.read(cx).value().to_string();
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            self.rename_playset_error =
                Some(rust_i18n::t!("playset.empty_name_err").into_owned().into());
            cx.notify();
            return false;
        }
        match self
            .store
            .update(cx, |s, cx| s.rename_playset(&id, trimmed, cx))
        {
            Ok(updated) => {
                self.pending_rename_playset = None;
                self.rename_playset_error = None;
                let msg = rust_i18n::t!("playset.renamed_toast", name = updated.name).into_owned();
                self.show_toast(msg, window, cx);
                true
            }
            Err(err) => {
                self.rename_playset_error = Some(format_core_error(&err).into());
                cx.notify();
                false
            }
        }
    }

    fn suggest_duplicate_playset_name(&self, source_name: &str, cx: &App) -> String {
        let suffix = rust_i18n::t!("playset.clone_suffix").into_owned();
        let existing_names: Vec<String> = self
            .store
            .read(cx)
            .snapshot()
            .overview
            .playsets
            .iter()
            .map(|p| p.name.clone())
            .collect();
        let mut candidate = format!("{source_name} ({suffix})");
        let mut n = 2usize;
        while existing_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&candidate))
        {
            candidate = format!("{source_name} ({suffix} {n})");
            n += 1;
        }
        candidate
    }

    fn open_duplicate_playset_dialog(
        &mut self,
        source_id: String,
        source_name: String,
        origin: CreatePlaysetOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggested = self.suggest_duplicate_playset_name(&source_name, cx);
        self.duplicate_playset_error = None;
        self.pending_duplicate_playset = Some((source_id, source_name, origin));
        self.duplicate_playset_input.update(cx, |input, cx| {
            input.set_value(suggested, window, cx);
        });
        self.duplicate_playset_dialog
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn submit_duplicate_playset(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((source_id, _, origin)) = self.pending_duplicate_playset.clone() else {
            return true;
        };
        let raw_name = self.duplicate_playset_input.read(cx).value().to_string();
        let trimmed = raw_name.trim().to_owned();
        if trimmed.is_empty() {
            self.duplicate_playset_error =
                Some(rust_i18n::t!("playset.empty_name_err").into_owned().into());
            cx.notify();
            return false;
        }
        let duplicate_exists = self
            .store
            .read(cx)
            .snapshot()
            .overview
            .playsets
            .iter()
            .any(|ps| ps.name.eq_ignore_ascii_case(&trimmed));
        if duplicate_exists {
            self.duplicate_playset_error = Some(
                rust_i18n::t!("error.duplicate_playset", name = trimmed)
                    .into_owned()
                    .into(),
            );
            cx.notify();
            return false;
        }

        self.pending_duplicate_playset = None;
        self.duplicate_playset_error = None;

        let (core, manage_playset_id, game_running) = {
            let s = self.store.read(cx);
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                s.snapshot().overview.game_running,
            )
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let name_for_core = trimmed.clone();
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.duplicate_playset(&source_id, name_for_core)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(new_id) => {
                        let msg = rust_i18n::t!("import_playset.duplicated_toast", name = trimmed)
                            .into_owned();
                        snackbar.update(cx, |host, cx| {
                            host.replace(Snackbar::new(msg), window, cx);
                        });
                        match origin {
                            CreatePlaysetOrigin::Manage => {
                                store.update(cx, |s, cx| s.set_manage_playset_id(Some(new_id), cx));
                            }
                            CreatePlaysetOrigin::Home => {
                                if !game_running {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.switch_playset(Some(new_id), window, cx);
                                    });
                                }
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format_core_error(&err);
                        snackbar.update(cx, |host, cx| {
                            host.replace(Snackbar::new(msg), window, cx);
                        });
                    }
                }
            });
        })
        .detach();
        true
    }

    fn clone_playset(
        &mut self,
        source_id: String,
        source_name: String,
        origin: CreatePlaysetOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let candidate = self.suggest_duplicate_playset_name(&source_name, cx);
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.clone_playset(&source_id, &candidate).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(cloned) => {
                        let msg =
                            rust_i18n::t!("playset.cloned_toast", name = cloned.name).into_owned();
                        snackbar.update(cx, |host, cx| {
                            host.replace(Snackbar::new(msg), window, cx);
                        });
                        if origin == CreatePlaysetOrigin::Manage {
                            store.update(cx, |s, cx| s.set_manage_playset_id(Some(cloned.id), cx));
                        }
                    }
                    Err(err) => {
                        let msg = format_core_error(&err);
                        snackbar.update(cx, |host, cx| {
                            host.replace(Snackbar::new(msg), window, cx);
                        });
                    }
                }
            });
        })
        .detach();
    }

    fn open_delete_playset_dialog(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_delete_playset = Some((id, name));
        self.delete_playset_dialog
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn confirm_delete_playset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name)) = self.pending_delete_playset.take() else {
            return;
        };
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.delete_playset(&id).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let msg = match res {
                    Ok(_) => rust_i18n::t!("playset.deleted_toast", name = name).into_owned(),
                    Err(err) => format_core_error(&err),
                };
                snackbar.update(cx, |host, cx| {
                    host.replace(Snackbar::new(msg), window, cx);
                });
            });
        })
        .detach();
    }

    fn select_manage_playset(&mut self, playset_id: Option<String>, cx: &mut Context<Self>) {
        // Switching playsets in Manage ONLY changes the editing target without calling
        // switch_playset, modifying Home's active_playset_id, or deploying to <WT_ROOT>.
        self.store
            .update(cx, |s, cx| s.set_manage_playset_id(playset_id, cx));
    }

    fn switch_playset(
        &mut self,
        playset_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, manage_playset_id, target_name) = {
            let s = self.store.read(cx);
            let name = playset_id.as_ref().and_then(|id| {
                s.snapshot()
                    .overview
                    .playsets
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| p.name.clone())
            });
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                name,
            )
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.switch_playset(playset_id).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let msg = match res {
                    Ok(_) => match target_name {
                        Some(name) => {
                            rust_i18n::t!("playset.switched_toast", name = name).into_owned()
                        }
                        None => rust_i18n::t!("playset.switched_vanilla_toast").into_owned(),
                    },
                    Err(err) => format_core_error(&err),
                };
                snackbar.update(cx, |host, cx| {
                    host.replace(Snackbar::new(msg), window, cx);
                });
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Mod Toggle / Priority / Delete
    // -------------------------------------------------------------------------

    fn toggle_mod(
        &mut self,
        kind: ModKind,
        mod_id: String,
        display_name: String,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, target_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let Some(playset_id) = target_playset_id else {
            return;
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.toggle_mod_in_playset(&playset_id, kind, &mod_id, enabled)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let msg = match res {
                    Ok(_) => {
                        if enabled {
                            rust_i18n::t!("manage.toggled_on", name = display_name).into_owned()
                        } else {
                            rust_i18n::t!("manage.toggled_off", name = display_name).into_owned()
                        }
                    }
                    Err(err) => format_core_error(&err),
                };
                snackbar.update(cx, |host, cx| {
                    host.replace(Snackbar::new(msg), window, cx);
                });
            });
        })
        .detach();
    }

    fn reorder_sound(
        &mut self,
        mod_id: String,
        display_name: String,
        target_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, target_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let Some(playset_id) = target_playset_id else {
            return;
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    let manage_id = Some(playset_id.clone());
                    lock_and_run_for_manage(&core, manage_id, |c| {
                        c.reorder_sound_in_playset(&playset_id, &mod_id, target_index)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let msg = match res {
                    Ok(_) => {
                        rust_i18n::t!("manage.priority_moved", name = display_name).into_owned()
                    }
                    Err(err) => format_core_error(&err),
                };
                snackbar.update(cx, |host, cx| {
                    host.replace(Snackbar::new(msg), window, cx);
                });
            });
        })
        .detach();
    }

    fn open_delete_mod_dialog(
        &mut self,
        kind: ModKind,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_delete_mod = Some((kind, id, name));
        self.delete_mod_dialog
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn confirm_delete_mod(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, id, name)) = self.pending_delete_mod.take() else {
            return;
        };
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.remove_mod_from_library(kind, &id).map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let msg = match res {
                    Ok(_) => rust_i18n::t!("manage.deleted_mod_toast", name = name).into_owned(),
                    Err(err) => format_core_error(&err),
                };
                snackbar.update(cx, |host, cx| {
                    host.replace(Snackbar::new(msg), window, cx);
                });
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Environment Detection & Directory Pickers
    // -------------------------------------------------------------------------

    fn run_auto_detect_games(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.discover_games().map_err(Box::new)
                    })
                })
                .await;

            let _ = cx.update(|window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                let msg = match res {
                    Ok(found) if !found.is_empty() => {
                        rust_i18n::t!("home.detect_found", count = found.len()).into_owned()
                    }
                    Ok(_) => rust_i18n::t!("home.detect_none").into_owned(),
                    Err(err) => format_core_error(&err),
                };
                snackbar.update(cx, |host, cx| {
                    host.replace(Snackbar::new(msg), window, cx);
                });
            });
        })
        .detach();
    }

    fn prompt_game_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                rust_i18n::t!("settings.pick_game_dir_prompt")
                    .into_owned()
                    .into(),
            ),
        });
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(mut paths))) = rx.await
                && let Some(dir) = paths.pop()
            {
                let (res, active_snap, manage_snap) = cx
                    .background_executor()
                    .spawn(async move {
                        lock_and_run_for_manage(&core, manage_playset_id, |c| {
                            c.set_game_dir(dir).map_err(Box::new)
                        })
                    })
                    .await;

                let _ = cx.update(|window, cx| {
                    store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                    let msg = match res {
                        Ok(_) => rust_i18n::t!("settings.game_dir_changed").into_owned(),
                        Err(err) => format_core_error(&err),
                    };
                    snackbar.update(cx, |host, cx| {
                        host.replace(Snackbar::new(msg), window, cx);
                    });
                });
            }
        })
        .detach();
    }

    fn prompt_backup_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                rust_i18n::t!("settings.pick_backup_dir_prompt")
                    .into_owned()
                    .into(),
            ),
        });
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let snackbar = self.snackbar.clone();

        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(mut paths))) = rx.await
                && let Some(dir) = paths.pop()
            {
                let (res, active_snap, manage_snap) = cx
                    .background_executor()
                    .spawn(async move {
                        lock_and_run_for_manage(&core, manage_playset_id, |c| {
                            c.set_backup_dir(dir, true).map_err(Box::new)
                        })
                    })
                    .await;

                let _ = cx.update(|window, cx| {
                    store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                    let msg = match res {
                        Ok(()) => rust_i18n::t!("settings.backup_dir_changed").into_owned(),
                        Err(err) => format_core_error(&err),
                    };
                    snackbar.update(cx, |host, cx| {
                        host.replace(Snackbar::new(msg), window, cx);
                    });
                });
            }
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Import Pickers, Drag-and-Drop Queue, Sniffing & Confirmation Sheet
    // -------------------------------------------------------------------------

    fn prompt_import_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(
                rust_i18n::t!("import.pick_files_prompt")
                    .into_owned()
                    .into(),
            ),
        });
        cx.spawn_in(window, async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && !paths.is_empty()
            {
                let _ = weak.update_in(cx, |shell, window, cx| {
                    shell.enqueue_import_paths(paths, window, cx);
                });
            }
        })
        .detach();
    }

    fn prompt_import_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(
                rust_i18n::t!("import.pick_folder_prompt")
                    .into_owned()
                    .into(),
            ),
        });
        cx.spawn_in(window, async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && !paths.is_empty()
            {
                let _ = weak.update_in(cx, |shell, window, cx| {
                    shell.enqueue_import_paths(paths, window, cx);
                });
            }
        })
        .detach();
    }

    fn run_scan_local_surfaces(
        &mut self,
        filter_kind: Option<ModKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.adopt_scanning {
            return;
        }
        self.adopt_scanning = true;
        self.store.update(cx, |s, cx| {
            s.set_busy_message(Some(rust_i18n::t!("adopt.scanning").into_owned()), cx);
        });
        let core = self.store.read(cx).core_handle();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard.scan_local_surfaces(filter_kind).map_err(Box::new)
                })
                .await;

            let _ = weak.update_in(cx, |shell, window, cx| {
                shell.adopt_scanning = false;
                shell.store.update(cx, |s, cx| s.set_busy_message(None, cx));
                match res {
                    Ok(report) if report.candidates.is_empty() => {
                        let msg = match filter_kind {
                            Some(ModKind::Skin) => {
                                rust_i18n::t!("manage.adopt_skins_none").into_owned()
                            }
                            Some(ModKind::Sight) => {
                                rust_i18n::t!("manage.adopt_sights_none").into_owned()
                            }
                            Some(ModKind::Sound) => {
                                rust_i18n::t!("manage.adopt_sounds_none").into_owned()
                            }
                            Some(ModKind::Hangar) => {
                                rust_i18n::t!("manage.adopt_hangars_none").into_owned()
                            }
                            Some(ModKind::Mission) => {
                                rust_i18n::t!("manage.adopt_missions_none").into_owned()
                            }
                            Some(ModKind::Localization) => {
                                rust_i18n::t!("manage.adopt_localization_none").into_owned()
                            }
                            None => rust_i18n::t!("adopt.none_found").into_owned(),
                        };
                        shell.show_toast(msg, window, cx);
                    }
                    Ok(report) => {
                        shell.adopt_session = Some(AdoptSession::from_report(report));
                        shell
                            .adopt_sheet_state
                            .update(cx, |d, cx| d.open(window, cx));
                        cx.notify();
                    }
                    Err(err) => {
                        shell.show_toast(format_core_error(&err), window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn confirm_adopt_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.adopt_session.as_mut() else {
            return;
        };
        if session.committing {
            return;
        }
        let selected_ids = session.ordered_selected_ids();
        if selected_ids.is_empty() {
            return;
        }
        let (core, manage_playset_id, enable_playset_id) = {
            let s = self.store.read(cx);
            let manage_id = s.manage_playset_id().map(str::to_owned);
            let enable_id = if session.enable_in_playset && !s.is_manage_playset_locked() {
                manage_id.clone()
            } else {
                None
            };
            (s.core_handle(), manage_id, enable_id)
        };
        session.committing = true;
        self.store.update(cx, |s, cx| {
            s.set_busy_message(Some(rust_i18n::t!("adopt.committing").into_owned()), cx);
        });
        cx.notify();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id, |c| {
                        c.commit_adopt_candidates(selected_ids, enable_playset_id)
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = weak.update_in(cx, |shell, window, cx| {
                shell.store.update(cx, |s, cx| {
                    s.set_busy_message(None, cx);
                    s.apply_snapshots(active_snap, manage_snap, cx);
                });
                shell.adopt_session = None;
                shell
                    .adopt_sheet_state
                    .update(cx, |d, cx| d.close(window, cx));

                match res {
                    Ok(report) => {
                        let adopted_count = report.adopted.len();
                        let failed_count = report.failed.len();
                        if adopted_count > 0 {
                            let msg = if failed_count > 0 {
                                rust_i18n::t!(
                                    "adopt.done_with_failures_toast",
                                    count = adopted_count,
                                    failed = failed_count
                                )
                                .into_owned()
                            } else {
                                rust_i18n::t!("adopt.done_toast", count = adopted_count)
                                    .into_owned()
                            };
                            shell.show_toast(msg, window, cx);
                        } else if let Some((_, err_msg)) = report.failed.first() {
                            shell.show_toast(err_msg.clone(), window, cx);
                        }

                        if let Some(first_loc) = report.loc_candidates.first() {
                            shell.open_loc_diff_preview_async(
                                first_loc.source_path.clone(),
                                window,
                                cx,
                            );
                        }
                    }
                    Err(err) => {
                        shell.show_toast(format_core_error(&err), window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn enqueue_import_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.import_queue.extend(paths);
        if !self.import_in_flight && self.import_session.is_none() {
            self.process_next_import(window, cx);
        }
    }

    fn process_next_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import_in_flight || self.import_session.is_some() {
            return;
        }
        if self.import_queue.is_empty() {
            return;
        }

        // Single-file drop: sniff staged and flow through standard handler.
        if self.import_queue.len() == 1 {
            let next_path = self.import_queue.pop_front().expect("checked non-empty");
            self.import_in_flight = true;
            self.store.update(cx, |s, cx| {
                s.set_busy_message(Some(rust_i18n::t!("import.sniffing").into_owned()), cx);
            });
            let core = self.store.read(cx).core_handle();

            cx.spawn_in(window, async move |weak, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { sniff_staged_on_core(&core, &next_path) })
                    .await;

                let _ = weak.update_in(cx, |shell, window, cx| {
                    shell.import_in_flight = false;
                    shell.store.update(cx, |s, cx| s.set_busy_message(None, cx));
                    match res {
                        Ok(plan) => shell.handle_sniff_result(plan, window, cx),
                        Err(err) => shell.open_import_error(format_core_error(&err), window, cx),
                    }
                });
            })
            .detach();
            return;
        }

        // Multi-file drop: pop up to 4 paths (matching staging LRU cap), sniff staged on the
        // background thread, batch-commit consecutive non-interactive ready packages in ONE
        // save + ONE surface-scoped reconcile + ONE snapshot rebuild, and stop at any item
        // requiring ImportSheet / Localization Diff Review / error dialog.
        let batch_len = self.import_queue.len().min(4);
        let mut batch_paths: Vec<PathBuf> = (0..batch_len)
            .filter_map(|_| self.import_queue.pop_front())
            .collect();

        self.import_in_flight = true;
        self.store.update(cx, |s, cx| {
            s.set_busy_message(Some(rust_i18n::t!("import.importing").into_owned()), cx);
        });
        let (core, manage_playset_id, target_playset_id, can_enable_target) = {
            let s = self.store.read(cx);
            let manage_id = s.manage_playset_id().map(str::to_owned);
            let (target_id, can_enable) = if s.is_manage_playset_locked() {
                (None, false)
            } else {
                let has = manage_id.is_some();
                (manage_id.clone(), has)
            };
            (s.core_handle(), manage_id, target_id, can_enable)
        };

        cx.spawn_in(window, async move |weak, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let mut auto_items: Vec<(SniffResult, Vec<String>, CommitImportOptions)> =
                        Vec::new();
                    let mut last_auto_kind: Option<ModKind> = None;
                    let mut deferred_result: Option<crate::store::StoreResult<SniffResult>> = None;
                    let mut remaining: Vec<PathBuf> = Vec::new();

                    let mut iter = batch_paths.drain(..);
                    while let Some(path) = iter.next() {
                        match sniff_staged_on_core(&core, &path) {
                            Ok(plan) => {
                                let auto_selection = match &plan.outcome {
                                    SniffOutcome::Ready { kind, variants, .. }
                                        if *kind != ModKind::Localization
                                            && !needs_confirmation_sheet(&plan) =>
                                    {
                                        let selected: Vec<String> = variants
                                            .iter()
                                            .filter(|v| v.selected_by_default)
                                            .map(|v| v.id.clone())
                                            .collect();
                                        Some((*kind, selected))
                                    }
                                    _ => None,
                                };
                                if let Some((kind, selected)) = auto_selection {
                                    let options = CommitImportOptions {
                                        enable_in_active_playset: can_enable_target,
                                        target_playset_id: target_playset_id.clone(),
                                        ..CommitImportOptions::default()
                                    };
                                    last_auto_kind = Some(kind);
                                    auto_items.push((plan, selected, options));
                                } else {
                                    deferred_result = Some(Ok(plan));
                                    remaining.extend(iter);
                                    break;
                                }
                            }
                            Err(err) => {
                                deferred_result = Some(Err(err));
                                remaining.extend(iter);
                                break;
                            }
                        }
                    }

                    let batch_commit = if !auto_items.is_empty() {
                        Some(commit_imports_batch_for_manage_on_core(
                            &core,
                            manage_playset_id,
                            auto_items,
                        ))
                    } else {
                        None
                    };

                    (batch_commit, last_auto_kind, deferred_result, remaining)
                })
                .await;

            let _ = weak.update_in(cx, |shell, window, cx| {
                shell.import_in_flight = false;
                shell.store.update(cx, |s, cx| s.set_busy_message(None, cx));

                let (batch_commit, last_auto_kind, deferred_result, remaining) = outcome;
                for path in remaining.into_iter().rev() {
                    shell.import_queue.push_front(path);
                }

                if let Some((res, active_snap, manage_snap)) = batch_commit {
                    shell
                        .store
                        .update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                    match res {
                        Ok(reports) => {
                            let total_count: usize =
                                reports.iter().map(|r| r.import_report.imported.len()).sum();
                            if total_count > 0 {
                                let msg = if total_count == 1
                                    && let Some(first) = reports
                                        .iter()
                                        .find_map(|r| r.import_report.imported.first())
                                {
                                    rust_i18n::t!(
                                        "import.imported_single",
                                        name = first.display_name()
                                    )
                                    .into_owned()
                                } else {
                                    rust_i18n::t!("import.imported_multi", count = total_count)
                                        .into_owned()
                                };
                                if let Some(kind) = last_auto_kind {
                                    shell.navigate_to_manage(
                                        Some(ManageCategory::from_mod_kind(kind)),
                                        cx,
                                    );
                                }
                                shell.show_toast(msg, window, cx);
                            }
                        }
                        Err(err) => {
                            shell.open_import_error(format_core_error(&err), window, cx);
                            return;
                        }
                    }
                }

                if let Some(next_res) = deferred_result {
                    match next_res {
                        Ok(plan) => shell.handle_sniff_result(plan, window, cx),
                        Err(err) => shell.open_import_error(format_core_error(&err), window, cx),
                    }
                } else {
                    shell.process_next_import(window, cx);
                }
            });
        })
        .detach();
    }

    fn handle_sniff_result(
        &mut self,
        plan: SniffResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &plan.outcome {
            SniffOutcome::Ready { kind, variants, .. } => {
                let kind = *kind;
                if kind == ModKind::Localization {
                    self.open_loc_diff_preview_async(plan.source_path.clone(), window, cx);
                    return;
                }
                let (target_playset_id, can_enable_target) = {
                    let s = self.store.read(cx);
                    if s.is_manage_playset_locked() {
                        (None, false)
                    } else {
                        let id = s.manage_playset_id().map(str::to_owned);
                        let has = id.is_some();
                        (id, has)
                    }
                };

                if needs_confirmation_sheet(&plan) {
                    if let Some(session) = ImportSession::from_ready(plan, can_enable_target) {
                        let init_vehicles = session.initial_sight_vehicles.clone();
                        self.sight_scope_input.update(cx, |input, cx| {
                            input.set_value(init_vehicles, window, cx);
                        });
                        self.import_session = Some(session);
                        self.import_sheet_state
                            .update(cx, |d, cx| d.open(window, cx));
                        cx.notify();
                    }
                } else {
                    let selected: Vec<String> = variants
                        .iter()
                        .filter(|v| v.selected_by_default)
                        .map(|v| v.id.clone())
                        .collect();
                    let options = CommitImportOptions {
                        enable_in_active_playset: can_enable_target,
                        target_playset_id,
                        ..CommitImportOptions::default()
                    };
                    self.commit_import_async(plan, selected, options, kind, window, cx);
                }
            }
            SniffOutcome::Rejected(RejectedReason::ExecutableOnly { executables }) => {
                let msg = rust_i18n::t!("import.rejected_exe_only", files = executables.join(", "))
                    .into_owned();
                self.open_import_error(msg, window, cx);
            }
            SniffOutcome::Rejected(RejectedReason::EmptyArchive) => {
                self.open_import_error(
                    rust_i18n::t!("import.rejected_empty").into_owned(),
                    window,
                    cx,
                );
            }
            SniffOutcome::Unsupported { kind, detail } => {
                let msg = match kind {
                    UnsupportedKind::Hangar => {
                        rust_i18n::t!("import.unsupported_hangar", detail = detail).into_owned()
                    }
                    UnsupportedKind::MissionOrTestDrive => {
                        rust_i18n::t!("import.unsupported_mission", detail = detail).into_owned()
                    }
                };
                self.open_import_error(msg, window, cx);
            }
            SniffOutcome::Incomplete(IncompleteReason::SkinMissingBlk { texture_files }) => {
                let msg = rust_i18n::t!("import.incomplete_skin_blk", count = texture_files.len())
                    .into_owned();
                self.open_import_error(msg, window, cx);
            }
            SniffOutcome::Unrecognized => {
                self.open_import_error(
                    rust_i18n::t!("import.unrecognized").into_owned(),
                    window,
                    cx,
                );
            }
        }
    }

    fn open_loc_diff_preview_async(
        &mut self,
        source_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.import_in_flight = true;
        self.store.update(cx, |s, cx| {
            s.set_busy_message(Some(rust_i18n::t!("import.sniffing").into_owned()), cx);
        });
        let (core, playset_id, default_lang) = {
            let s = self.store.read(cx);
            let preferred = match s.locale() {
                crate::i18n::AppLocale::ZhCn => "Chinese".to_string(),
                crate::i18n::AppLocale::EnUs => "English".to_string(),
            };
            (
                s.core_handle(),
                s.manage_playset_id().map(str::to_owned),
                preferred,
            )
        };

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = core.lock().expect("WingmanCore mutex poisoned");
                    let res = guard
                        .preview_loc_pack_diff_mut(
                            playset_id.as_deref(),
                            &source_path,
                            None,
                            Some(&default_lang),
                            false,
                        )
                        .map_err(Box::new);
                    if res.is_err() {
                        guard.discard_staged_import(&source_path);
                    }
                    res
                })
                .await;

            let _ = weak.update_in(cx, |shell, window, cx| {
                shell.import_in_flight = false;
                shell.store.update(cx, |s, cx| s.set_busy_message(None, cx));
                match res {
                    Ok(preview) => {
                        shell.set_route(SidebarRoute::Manage, cx);
                        shell.manage.update(cx, |m, cx| {
                            m.open_loc_diff_preview(preview, window, cx);
                        });
                    }
                    Err(err) => {
                        shell.open_import_error(format_core_error(&err), window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn open_import_error(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.import_error_message = message.into();
        self.import_error_dialog
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn confirm_import_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.import_session.as_mut() else {
            return;
        };
        if session.committing {
            return;
        }
        let selected = session.ordered_selected_ids();
        if selected.is_empty() {
            return;
        }
        let (target_playset_id, allow_enable) = {
            let s = self.store.read(cx);
            if s.is_manage_playset_locked() {
                (None, false)
            } else {
                let id = s.manage_playset_id().map(str::to_owned);
                let has = id.is_some();
                (id, has)
            }
        };
        let custom_vehicles = self.sight_scope_input.read(cx).value().to_string();
        let options = CommitImportOptions {
            display_name_override: None,
            sight_scope_override: session.resolve_sight_scope_override(&custom_vehicles),
            auto_add_match_exp_class: session.should_auto_add_match_exp_class(),
            loc_languages: None,
            include_unreferenced_loc_csvs: session.include_unreferenced_csvs,
            enable_in_active_playset: allow_enable && session.enable_in_playset,
            target_playset_id,
            replace_existing_id: session.effective_replace_existing_id(),
        };
        let plan = session.plan.clone();
        let kind = session.kind;
        session.committing = true;
        cx.notify();

        self.commit_import_async(plan, selected, options, kind, window, cx);
    }

    fn commit_import_async(
        &mut self,
        plan: SniffResult,
        selected_variants: Vec<String>,
        options: CommitImportOptions,
        kind: ModKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.import_in_flight = true;
        self.store.update(cx, |s, cx| {
            s.set_busy_message(Some(rust_i18n::t!("import.importing").into_owned()), cx);
        });
        let replaced_id = options.replace_existing_id.clone();
        let is_replace = replaced_id.is_some();
        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    commit_import_for_manage_on_core(
                        &core,
                        manage_playset_id,
                        &plan,
                        selected_variants,
                        options,
                    )
                })
                .await;

            let _ = weak.update_in(cx, |shell, window, cx| {
                shell.import_in_flight = false;
                if let Some(ref target_id) = replaced_id {
                    let prev_snap = shell.store.read(cx).snapshot().clone();
                    evict_mod_preview_assets(&prev_snap, &active_snap, kind, target_id, cx);
                }
                shell.store.update(cx, |s, cx| {
                    s.set_busy_message(None, cx);
                    s.apply_snapshots(active_snap, manage_snap, cx);
                });
                shell.import_session = None;
                shell.import_preview_lightbox_open = false;
                shell
                    .import_sheet_state
                    .update(cx, |d, cx| d.close(window, cx));

                match res {
                    Ok(report) => {
                        let count = report.import_report.imported.len();
                        let msg = if is_replace && count == 1 {
                            let name = report.import_report.imported[0].display_name();
                            rust_i18n::t!("import_playset.replaced_single", name = name)
                                .into_owned()
                        } else if count == 1 {
                            let name = report.import_report.imported[0].display_name();
                            rust_i18n::t!("import.imported_single", name = name).into_owned()
                        } else {
                            rust_i18n::t!("import.imported_multi", count = count).into_owned()
                        };
                        let target_kind = report
                            .import_report
                            .imported
                            .first()
                            .map_or(kind, |m| m.kind());
                        shell.navigate_to_manage(
                            Some(ManageCategory::from_mod_kind(target_kind)),
                            cx,
                        );
                        shell.show_toast(msg, window, cx);
                        shell.process_next_import(window, cx);
                    }
                    Err(err) => {
                        shell.open_import_error(format_core_error(&err), window, cx);
                    }
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Shell Chrome Rendering
    // -------------------------------------------------------------------------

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
                img(brand_logo_image())
                    .id("wingman-brand-logo")
                    .size(px(26.))
                    .object_fit(ObjectFit::Contain),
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
                    shell.set_route(route, cx);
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
            .child(div().flex_1())
            .child(self.render_sidebar_item(
                SidebarRoute::Settings,
                rust_i18n::t!("nav.settings").into_owned(),
                Symbol::SETTINGS,
                show_labels,
                window,
                cx,
            ))
    }

    fn render_create_playset_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_submit = cx.entity().downgrade();
        let weak_toggle = cx.entity().downgrade();
        let activate = self.create_playset_activate;
        let game_running = self.store.read(cx).snapshot().overview.game_running;

        let mut field = TextField::outlined(
            "create-playset-name-field",
            rust_i18n::t!("playset.name_label").into_owned(),
            &self.create_playset_input,
        )
        .placeholder(rust_i18n::t!("playset.name_placeholder").into_owned())
        .clearable(true);
        if let Some(err) = &self.create_playset_error {
            field = field.error(err.clone());
        }

        let show_activate_checkbox =
            self.create_playset_origin == CreatePlaysetOrigin::Home && !game_running;
        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pt(px(4.))
            .child(field)
            .when(show_activate_checkbox, |col| {
                col.child(
                    Checkbox::new(
                        "create-playset-activate",
                        rust_i18n::t!("playset.activate_after_create").into_owned(),
                        CheckboxState::from(activate),
                    )
                    .on_change(move |state, _, cx| {
                        let _ = weak_toggle.update(cx, |shell, cx| {
                            shell.create_playset_activate = state.is_checked();
                            cx.notify();
                        });
                    }),
                )
            });

        Dialog::new(
            "create-playset-dialog",
            &self.create_playset_dialog,
            rust_i18n::t!("playset.create_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::LAYERS).size(px(24.)))
        .body(body)
        .confirm(
            rust_i18n::t!("playset.create_confirm").into_owned(),
            move |window, cx| {
                weak_submit
                    .update(cx, |shell, cx| shell.submit_create_playset(window, cx))
                    .unwrap_or(true)
            },
        )
    }

    fn render_rename_playset_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_submit = cx.entity().downgrade();
        let mut field = TextField::outlined(
            "rename-playset-name-field",
            rust_i18n::t!("playset.name_label").into_owned(),
            &self.rename_playset_input,
        )
        .placeholder(rust_i18n::t!("playset.name_placeholder").into_owned())
        .clearable(true);
        if let Some(err) = &self.rename_playset_error {
            field = field.error(err.clone());
        }

        Dialog::new(
            "rename-playset-dialog",
            &self.rename_playset_dialog,
            rust_i18n::t!("playset.rename_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::EDIT).size(px(24.)))
        .body(div().w_full().pt(px(4.)).child(field))
        .confirm(
            rust_i18n::t!("playset.rename_confirm").into_owned(),
            move |window, cx| {
                weak_submit
                    .update(cx, |shell, cx| shell.submit_rename_playset(window, cx))
                    .unwrap_or(true)
            },
        )
    }

    fn render_duplicate_playset_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_submit = cx.entity().downgrade();
        let mut field = TextField::outlined(
            "duplicate-playset-name-field",
            rust_i18n::t!("playset.name_label").into_owned(),
            &self.duplicate_playset_input,
        )
        .placeholder(rust_i18n::t!("playset.name_placeholder").into_owned())
        .clearable(true);
        if let Some(err) = &self.duplicate_playset_error {
            field = field.error(err.clone());
        }

        Dialog::new(
            "duplicate-playset-dialog",
            &self.duplicate_playset_dialog,
            rust_i18n::t!("import_playset.duplicate_dialog_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::CONTENT_COPY).size(px(24.)))
        .body(div().w_full().pt(px(4.)).child(field))
        .confirm(
            rust_i18n::t!("import_playset.duplicate_confirm").into_owned(),
            move |window, cx| {
                weak_submit
                    .update(cx, |shell, cx| shell.submit_duplicate_playset(window, cx))
                    .unwrap_or(true)
            },
        )
    }

    fn render_delete_playset_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .pending_delete_playset
            .as_ref()
            .map(|(_, n)| n.as_str())
            .unwrap_or("");
        let weak = cx.entity().downgrade();

        Dialog::new(
            "delete-playset-dialog",
            &self.delete_playset_dialog,
            rust_i18n::t!("playset.delete_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::DELETE).size(px(24.)))
        .description(rust_i18n::t!("playset.delete_desc", name = name).into_owned())
        .confirm_tone(SemanticTone::Danger)
        .on_confirm(
            rust_i18n::t!("playset.delete_confirm").into_owned(),
            move |window, cx| {
                let _ = weak.update(cx, |shell, cx| shell.confirm_delete_playset(window, cx));
            },
        )
    }

    fn render_delete_mod_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .pending_delete_mod
            .as_ref()
            .map(|(_, _, n)| n.as_str())
            .unwrap_or("");
        let weak = cx.entity().downgrade();

        Dialog::new(
            "delete-mod-dialog",
            &self.delete_mod_dialog,
            rust_i18n::t!("manage.delete_mod_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::DELETE).size(px(24.)))
        .description(rust_i18n::t!("manage.delete_mod_desc", name = name).into_owned())
        .confirm_tone(SemanticTone::Danger)
        .on_confirm(
            rust_i18n::t!("manage.delete_mod_confirm").into_owned(),
            move |window, cx| {
                let _ = weak.update(cx, |shell, cx| shell.confirm_delete_mod(window, cx));
            },
        )
    }

    fn render_import_error_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        Dialog::alert(
            "import-error-dialog",
            &self.import_error_dialog,
            rust_i18n::t!("import.error_title").into_owned(),
            self.import_error_message.clone(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::WARNING).size(px(24.)))
        .on_confirm(rust_i18n::t!("material.confirm").into_owned(), |_, _| {})
        .on_closed(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.process_next_import(window, cx);
            });
        })
    }

    fn render_drag_overlay(&self, window: &Window, cx: &App) -> impl IntoElement {
        let primary = role_color(ColorRole::Primary, window, cx);
        let container = role_color(ColorRole::PrimaryContainer, window, cx);
        let on_container = role_color(ColorRole::OnPrimaryContainer, window, cx);

        div()
            .id("wingman-external-drop-overlay")
            .absolute()
            .inset(px(12.))
            .rounded(px(20.))
            .bg(container.opacity(0.88))
            .border_2()
            .border_dashed()
            .border_color(primary)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(56.))
                    .rounded_full()
                    .bg(primary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        symbol_icon(Symbol::UPLOAD_FILE)
                            .size(px(28.))
                            .color_override(role_color(ColorRole::OnPrimary, window, cx)),
                    ),
            )
            .child(
                Text::title_large(rust_i18n::t!("import.drop_title").into_owned())
                    .color_override(on_container),
            )
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outlet = match self.route {
            SidebarRoute::Home => self.home.clone().into_any_element(),
            SidebarRoute::Manage => self.manage.clone().into_any_element(),
            SidebarRoute::Settings => self.settings.clone().into_any_element(),
        };

        let (busy_msg, import_target_playset_name, adopt_enable_disabled, vehicle_names) = {
            let store = self.store.read(cx);
            let locked = store.is_manage_playset_locked();
            let target_name = if locked {
                None
            } else {
                store.manage_playset_name().map(str::to_owned)
            };
            (
                store.busy_message().map(str::to_owned),
                target_name,
                locked,
                std::sync::Arc::clone(&store.snapshot().overview.vehicle_names),
            )
        };

        let weak_drop = cx.entity().downgrade();
        let primary_border = role_color(ColorRole::Primary, window, cx);
        if !cx.has_active_drag() {
            self.dragging_external_paths = false;
        }
        let dragging_external = cx.has_active_drag() && self.dragging_external_paths;

        let weak_sheet = cx.entity().downgrade();
        let sheet_callbacks = ImportSheetCallbacks {
            on_toggle_variant: {
                let weak = weak_sheet.clone();
                Rc::new(move |id, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.toggle_variant(&id);
                            cx.notify();
                        }
                    });
                })
            },
            on_toggle_all: {
                let weak = weak_sheet.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.toggle_all();
                            cx.notify();
                        }
                    });
                })
            },
            on_toggle_enable: {
                let weak = weak_sheet.clone();
                Rc::new(move |checked, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.enable_in_playset = checked;
                            cx.notify();
                        }
                    });
                })
            },
            on_toggle_unreferenced: {
                let weak = weak_sheet.clone();
                Rc::new(move |checked, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.include_unreferenced_csvs = checked;
                            cx.notify();
                        }
                    });
                })
            },
            on_set_sight_scope_all: {
                let weak = weak_sheet.clone();
                Rc::new(move |all_tanks, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.sight_scope_all_tanks = all_tanks;
                            cx.notify();
                        }
                    });
                })
            },
            on_toggle_auto_match_exp_class: {
                let weak = weak_sheet.clone();
                Rc::new(move |checked, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.auto_add_match_exp_class = checked;
                            cx.notify();
                        }
                    });
                })
            },
            on_sight_canvas_state_change: {
                let weak = weak_sheet.clone();
                Rc::new(move |next_state, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.sight_canvas_state = next_state;
                            cx.notify();
                        }
                    });
                })
            },
            on_set_preview_mode: {
                let weak = weak_sheet.clone();
                Rc::new(move |mode, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.preview_mode = mode;
                            cx.notify();
                        }
                    });
                })
            },
            on_open_preview_lightbox: Some({
                let weak = weak_sheet.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.import_preview_lightbox_open = true;
                        shell.import_lightbox_focus.focus(window, cx);
                        cx.notify();
                    });
                })
            }),
            on_set_replace_existing: {
                let weak = weak_sheet.clone();
                Rc::new(move |replace_id, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.as_mut() {
                            sess.set_replace_existing_id(replace_id);
                            cx.notify();
                        }
                    });
                })
            },
            on_confirm: {
                let weak = weak_sheet.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.confirm_import_sheet(window, cx));
                })
            },
            on_cancel: {
                let weak = weak_sheet.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.import_session.take() {
                            let core = shell.store.read(cx).core_handle();
                            let path = sess.plan.source_path;
                            cx.background_executor()
                                .spawn(async move { discard_staged_on_core(&core, &path) })
                                .detach();
                        }
                        shell.import_preview_lightbox_open = false;
                        shell
                            .import_sheet_state
                            .update(cx, |d, cx| d.close(window, cx));
                        shell.process_next_import(window, cx);
                    });
                })
            },
            on_closed: {
                let weak = weak_sheet;
                Rc::new(move |_, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.import_preview_lightbox_open = false;
                        if shell.import_session.as_ref().is_some_and(|s| !s.committing) {
                            if let Some(sess) = shell.import_session.take() {
                                let core = shell.store.read(cx).core_handle();
                                let path = sess.plan.source_path;
                                cx.background_executor()
                                    .spawn(async move { discard_staged_on_core(&core, &path) })
                                    .detach();
                            }
                            shell.process_next_import(window, cx);
                        }
                    });
                })
            },
        };

        let import_lightbox = if self.import_preview_lightbox_open
            && let Some(source) = self
                .import_session
                .as_ref()
                .and_then(|s| s.preview_source())
        {
            let weak_close = cx.entity().downgrade();
            let mut props = PreviewLightboxProps::new("import-cover-preview", &source);
            props.focus_handle = Some(&self.import_lightbox_focus);
            props.scroll = Some(&self.import_lightbox_scroll);
            props.labels = localized_import_preview_labels();
            Some(render_preview_lightbox(
                props,
                Rc::new(move |_, cx| {
                    let _ = weak_close.update(cx, |shell, cx| {
                        shell.import_preview_lightbox_open = false;
                        cx.notify();
                    });
                }),
                window,
                cx,
            ))
        } else {
            None
        };

        let import_sheet = render_import_sheet(
            &self.import_sheet_state,
            self.import_session.as_ref(),
            import_target_playset_name.as_deref(),
            &vehicle_names,
            &self.sight_scope_input,
            &self.import_sheet_scroll,
            sheet_callbacks,
            window,
            cx,
        );

        let weak_adopt = cx.entity().downgrade();
        let adopt_callbacks = AdoptSheetCallbacks {
            on_toggle_candidate: {
                let weak = weak_adopt.clone();
                Rc::new(move |id, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.adopt_session.as_mut() {
                            sess.toggle_candidate(&id);
                            cx.notify();
                        }
                    });
                })
            },
            on_toggle_all: {
                let weak = weak_adopt.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.adopt_session.as_mut() {
                            sess.toggle_all();
                            cx.notify();
                        }
                    });
                })
            },
            on_toggle_skipped: {
                let weak = weak_adopt.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.adopt_session.as_mut() {
                            sess.show_skipped = !sess.show_skipped;
                            cx.notify();
                        }
                    });
                })
            },
            on_toggle_enable: {
                let weak = weak_adopt.clone();
                Rc::new(move |checked, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(sess) = shell.adopt_session.as_mut() {
                            sess.enable_in_playset = checked;
                            cx.notify();
                        }
                    });
                })
            },
            on_confirm: {
                let weak = weak_adopt.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.confirm_adopt_sheet(window, cx));
                })
            },
            on_cancel: {
                let weak = weak_adopt.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.adopt_session = None;
                        shell
                            .adopt_sheet_state
                            .update(cx, |d, cx| d.close(window, cx));
                        cx.notify();
                    });
                })
            },
            on_closed: {
                let weak = weak_adopt;
                Rc::new(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, _| {
                        if shell.adopt_session.as_ref().is_some_and(|s| !s.committing) {
                            shell.adopt_session = None;
                        }
                    });
                })
            },
        };

        let update_state = self.store.read(cx).update_state().clone();
        let weak_upd = cx.entity().downgrade();
        let update_dialog_callbacks = UpdateDialogCallbacks {
            on_download: {
                let weak = weak_upd.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.download_update(window, cx));
                })
            },
            on_cancel_download: {
                let weak = weak_upd.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.cancel_update_download(cx));
                })
            },
            on_install_now: {
                let weak = weak_upd.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.install_downloaded_update(window, cx);
                    });
                })
            },
            on_open_release_page: {
                let weak = weak_upd.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_update_release_page(window, cx);
                    });
                })
            },
            on_skip_version: {
                let weak = weak_upd.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |shell, cx| shell.skip_current_update(window, cx));
                })
            },
            on_close: {
                let dialog = self.update_dialog_state.clone();
                Rc::new(move |window, cx| {
                    dialog.update(cx, |d, cx| d.close(window, cx));
                })
            },
        };
        let update_dialog = render_update_dialog(
            &self.update_dialog_state,
            &update_state,
            &self.update_dialog_scroll,
            update_dialog_callbacks,
            window,
            cx,
        );

        let adopt_sheet = render_adopt_sheet(
            &self.adopt_sheet_state,
            self.adopt_session.as_ref(),
            import_target_playset_name.as_deref(),
            adopt_enable_disabled,
            &vehicle_names,
            &self.adopt_sheet_scroll,
            adopt_callbacks,
            window,
            cx,
        );

        div()
            .id("wingman-root-drop-zone")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(role_color(ColorRole::Surface, window, cx))
            .on_key_down(cx.listener(|shell, event: &KeyDownEvent, _, cx| {
                let mods = &event.keystroke.modifiers;
                if mods.control && !mods.alt && !mods.shift && !mods.platform {
                    let target = match event.keystroke.key.as_str() {
                        "1" => Some(SidebarRoute::Home),
                        "2" => Some(SidebarRoute::Manage),
                        "3" => Some(SidebarRoute::Settings),
                        _ => None,
                    };
                    if let Some(route) = target
                        && shell.route != route
                    {
                        shell.set_route(route, cx);
                    }
                }
            }))
            .can_drop(|any, _, _| any.is::<ExternalPaths>())
            .on_drag_move::<ExternalPaths>(cx.listener(|shell, _, _, cx| {
                if !shell.dragging_external_paths {
                    shell.dragging_external_paths = true;
                    cx.notify();
                }
            }))
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_2().border_color(primary_border)
            })
            .on_drop::<ExternalPaths>(move |paths, window, cx| {
                let dropped = paths.paths().to_vec();
                let _ = weak_drop.update(cx, |shell, cx| {
                    shell.dragging_external_paths = false;
                    if !dropped.is_empty() {
                        shell.enqueue_import_paths(dropped, window, cx);
                    }
                    cx.notify();
                });
            })
            .child(self.render_title_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .flex()
                    .child(self.render_sidebar(window, cx))
                    .child(
                        div()
                            .id("wingman-main-outlet")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .bg(role_color(ColorRole::Surface, window, cx))
                            .child(outlet),
                    )
                    .when_some(busy_msg, |area, msg| {
                        area.child(
                            div()
                                .id("wingman-busy-progress-overlay")
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .child(
                                    LinearProgress::new("wingman-busy-progress", msg)
                                        .indeterminate(),
                                ),
                        )
                    })
                    .when(dragging_external, |area| {
                        area.child(self.render_drag_overlay(window, cx))
                    }),
            )
            .child(self.render_create_playset_dialog(cx))
            .child(self.render_rename_playset_dialog(cx))
            .child(self.render_duplicate_playset_dialog(cx))
            .child(self.render_delete_playset_dialog(cx))
            .child(self.render_delete_mod_dialog(cx))
            .child(self.render_import_error_dialog(cx))
            .child(update_dialog)
            .child(import_sheet)
            .child(adopt_sheet)
            .when_some(import_lightbox, |root, overlay| root.child(overlay))
            .child(
                div()
                    .id("wingman-snackbar-overlay")
                    .absolute()
                    .bottom(px(SNACKBAR_BOTTOM_OFFSET_PX))
                    .right(px(SNACKBAR_RIGHT_OFFSET_PX))
                    .w(px(SNACKBAR_WIDTH_PX))
                    .child(self.snackbar.clone()),
            )
    }
}
