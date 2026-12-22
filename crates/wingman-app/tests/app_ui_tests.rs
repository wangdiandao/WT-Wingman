//! Unit and GPUI integration tests for `wingman-app`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{
    AppContext as _, Bounds, ElementId, InputEvent as _, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, Role, ScrollDelta, ScrollEvent, SharedString,
    TestAppContext, TouchPhase, WindowAppearance, WindowOptions, point, px, size,
};
use gpui_material::foundation::{
    ReduceMotionPreference, current_material_theme, set_reduce_motion_preference,
};
use gpui_material::test::{
    TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _, painted_quads,
};
use gpui_material::theme::{Appearance, ColorRole, Density};
use gpui_material_symbols::Symbol;
use tempfile::TempDir;
use wingman_app::components::import_sheet::{
    ImportPreviewMode, ImportSession, ImportSheetCallbacks, format_match_reason, mod_kind_label,
    needs_confirmation_sheet, render_import_sheet,
};
use wingman_app::components::playset_menu::PLAYSET_MENU_WIDTH_PX;
use wingman_app::features::home::format_version_badge;
use wingman_app::features::manage::{
    SOUND_ROW_PITCH_PX, apply_live_sound_reorder, compute_sound_slide_offsets,
    resolve_sound_drag_slot,
};
use wingman_app::icons::{symbol_icon, symbol_icon_filled};
use wingman_app::store::{commit_import_on_core, format_bytes, sniff_on_core};
use wingman_app::theme::{
    ACCENT_COLOR_PRESETS, RUNNING_HERO_ACCENT_DARK_ARGB, RUNNING_HERO_ACCENT_LIGHT_ARGB,
    RUNNING_HERO_CONTAINER_DARK_ARGB, RUNNING_HERO_CONTAINER_LIGHT_ARGB,
    RUNNING_HERO_CONTENT_DARK_ARGB, RUNNING_HERO_CONTENT_LIGHT_ARGB, argb_hsla,
    hero_card_idle_color_roles, hero_card_palette, hero_card_palette_for_theme,
};
use wingman_app::{
    AppLocale, AppShell, AppStore, ManageCategory, ManageTab, apply_locale, build_theme,
    build_theme_with, parse_cli_data_dir,
};
use wingman_core::{
    ArchiveFormat, CommitImportOptions, DataPaths, DeployStrategy, DuplicateMatchReason,
    ExistingModMatch, ImportVariant, Language, ModKind, SightGeometry, SightScope, SniffOutcome,
    SniffResult, SniffWarning, SoundDomainTag, ThemeMode, UiDensity, VariantMetadata,
};

#[test]
fn parse_cli_data_dir_handles_both_forms() {
    assert_eq!(parse_cli_data_dir(vec!["wt-wingman".into()]), None);
    assert_eq!(
        parse_cli_data_dir(vec![
            "wt-wingman".into(),
            "--data-dir".into(),
            "D:/wt-data".into()
        ]),
        Some(PathBuf::from("D:/wt-data"))
    );
    assert_eq!(
        parse_cli_data_dir(vec!["wt-wingman".into(), "--data-dir=E:/isolated".into()]),
        Some(PathBuf::from("E:/isolated"))
    );
}

#[test]
fn format_bytes_scales_cleanly() {
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(2048), "2 KB");
    assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
    assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
}

#[test]
fn locale_files_have_identical_keys_and_non_empty_values() {
    let zh_raw = include_str!("../locales/zh-CN.yml");
    let en_raw = include_str!("../locales/en-US.yml");

    let zh_keys = extract_yaml_leaf_keys(zh_raw);
    let en_keys = extract_yaml_leaf_keys(en_raw);

    let missing_in_en: Vec<_> = zh_keys.difference(&en_keys).cloned().collect();
    let missing_in_zh: Vec<_> = en_keys.difference(&zh_keys).cloned().collect();

    assert!(
        missing_in_en.is_empty(),
        "keys present in zh-CN.yml but missing in en-US.yml: {missing_in_en:?}"
    );
    assert!(
        missing_in_zh.is_empty(),
        "keys present in en-US.yml but missing in zh-CN.yml: {missing_in_zh:?}"
    );
    assert!(zh_keys.len() > 80, "expected full locale coverage");
}

fn extract_yaml_leaf_keys(raw: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let mut stack: Vec<(usize, String)> = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("_version:") {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let Some((key, rest)) = trimmed.split_once(':') else {
            continue;
        };
        while stack.last().is_some_and(|(lvl, _)| *lvl >= indent) {
            stack.pop();
        }
        let val = rest.trim();
        if val.is_empty() {
            stack.push((indent, key.trim().to_owned()));
        } else {
            assert!(
                !val.trim_matches('"').is_empty(),
                "empty translation value for key {key}"
            );
            let mut full_path: Vec<&str> = stack.iter().map(|(_, k)| k.as_str()).collect();
            full_path.push(key.trim());
            keys.insert(full_path.join("."));
        }
    }
    keys
}

#[test]
fn import_session_handles_single_exclusive_multi_and_sight_scope() {
    // 1. Clean single-variant skin does NOT need confirmation sheet.
    let single_skin = SniffResult {
        source_path: PathBuf::from("skin.zip"),
        display_name: "J35 Skin".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Skin,
            variants: vec![ImportVariant {
                id: "v1".into(),
                label: "j_35d".into(),
                kind: ModKind::Skin,
                relative_root: PathBuf::new(),
                byte_size: 4096,
                file_count: 3,
                selected_by_default: true,
                metadata: VariantMetadata::Skin {
                    vehicle_ids: vec!["j_35d".into()],
                    blk_files: vec!["j_35d.blk".into()],
                    texture_files: vec!["body.dds".into()],
                    missing_textures: vec![],
                    preview_image: None,
                },
                content_fingerprint: None,
                existing_matches: vec![],
            }],
            mutually_exclusive: false,
        },
        warnings: vec![],
        total_files: 3,
        total_bytes: 4096,
        preview_bytes: None,
        preview_sight_geometry: None,
        existing_matches: vec![],
    };
    assert!(!needs_confirmation_sheet(&single_skin));

    // 2. Multi-variant mutually-exclusive sound pack opens sheet & enforces single radio selection.
    let multi_sound = SniffResult {
        source_path: PathBuf::from("voice.zip"),
        display_name: "Voice Pack".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Sound,
            variants: vec![
                ImportVariant {
                    id: "v20".into(),
                    label: "v2.0".into(),
                    kind: ModKind::Sound,
                    relative_root: PathBuf::from("v2.0"),
                    byte_size: 1000,
                    file_count: 2,
                    selected_by_default: true,
                    metadata: VariantMetadata::Sound {
                        bank_files: vec!["crew.bank".into()],
                        domain_tags: vec![SoundDomainTag::Crew],
                        preview_image: None,
                    },
                    content_fingerprint: None,
                    existing_matches: vec![],
                },
                ImportVariant {
                    id: "v23".into(),
                    label: "v2.3".into(),
                    kind: ModKind::Sound,
                    relative_root: PathBuf::from("v2.3"),
                    byte_size: 1200,
                    file_count: 2,
                    selected_by_default: false,
                    metadata: VariantMetadata::Sound {
                        bank_files: vec!["crew.bank".into()],
                        domain_tags: vec![SoundDomainTag::Crew],
                        preview_image: None,
                    },
                    content_fingerprint: None,
                    existing_matches: vec![],
                },
            ],
            mutually_exclusive: true,
        },
        warnings: vec![],
        total_files: 4,
        total_bytes: 2200,
        preview_bytes: None,
        preview_sight_geometry: None,
        existing_matches: vec![],
    };
    assert!(needs_confirmation_sheet(&multi_sound));
    let mut sess = ImportSession::from_ready(multi_sound, true).unwrap();
    assert_eq!(sess.ordered_selected_ids(), vec!["v20"]);
    sess.toggle_variant("v23");
    assert_eq!(sess.ordered_selected_ids(), vec!["v23"]);

    // 3. Sight missing matchExpClass triggers sheet and resolves custom vehicle scope.
    let bare_sight = SniffResult {
        source_path: PathBuf::from("sight.rar"),
        display_name: "Custom Sight".into(),
        format: ArchiveFormat::Rar,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Sight,
            variants: vec![ImportVariant {
                id: "s1".into(),
                label: "tiger.blk".into(),
                kind: ModKind::Sight,
                relative_root: PathBuf::new(),
                byte_size: 800,
                file_count: 1,
                selected_by_default: true,
                metadata: VariantMetadata::Sight {
                    blk_files: vec!["tiger.blk".into()],
                    suggested_scope: SightScope::AllTanks,
                    has_usersights_structure: false,
                    vehicle_targets: vec![],
                    missing_match_exp_class: true,
                },
                content_fingerprint: None,
                existing_matches: vec![],
            }],
            mutually_exclusive: false,
        },
        warnings: vec![SniffWarning::SightMissingMatchExpClass {
            blk_files: vec!["tiger.blk".into()],
        }],
        total_files: 1,
        total_bytes: 800,
        preview_bytes: None,
        preview_sight_geometry: None,
        existing_matches: vec![],
    };
    assert!(needs_confirmation_sheet(&bare_sight));
    let mut sight_sess = ImportSession::from_ready(bare_sight, false).unwrap();
    assert!(!sight_sess.sight_has_usersights_structure);
    assert!(sight_sess.sight_missing_match_exp_class);
    assert!(sight_sess.should_auto_add_match_exp_class());
    assert_eq!(
        sight_sess.resolve_sight_scope_override(""),
        Some(SightScope::AllTanks)
    );
    sight_sess.sight_scope_all_tanks = false;
    assert!(!sight_sess.should_auto_add_match_exp_class());
    assert_eq!(
        sight_sess.resolve_sight_scope_override("germ_tiger_h1, ussr_t_34_85"),
        Some(SightScope::Vehicles(vec![
            "germ_tiger_h1".into(),
            "ussr_t_34_85".into()
        ]))
    );

    // 4. Structured `UserSights/<target>/` pack preserves its layout read-only and never overrides scope.
    let structured_sight = SniffResult {
        source_path: PathBuf::from("pack.zip"),
        display_name: "Structured Sights".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Sight,
            variants: vec![ImportVariant {
                id: "s0".into(),
                label: "Structured Sights".into(),
                kind: ModKind::Sight,
                relative_root: PathBuf::from("UserSights"),
                byte_size: 2048,
                file_count: 2,
                selected_by_default: true,
                metadata: VariantMetadata::Sight {
                    blk_files: vec![
                        "ussr_t_80u/t80.blk".into(),
                        "germ_leopard_2a7v/leo.blk".into(),
                    ],
                    suggested_scope: SightScope::Vehicles(vec![
                        "germ_leopard_2a7v".into(),
                        "ussr_t_80u".into(),
                    ]),
                    has_usersights_structure: true,
                    vehicle_targets: vec!["germ_leopard_2a7v".into(), "ussr_t_80u".into()],
                    missing_match_exp_class: false,
                },
                content_fingerprint: None,
                existing_matches: vec![],
            }],
            mutually_exclusive: false,
        },
        warnings: vec![SniffWarning::StrippedExecutables {
            files: vec!["installer.exe".into()],
        }],
        total_files: 3,
        total_bytes: 2048,
        preview_bytes: None,
        preview_sight_geometry: None,
        existing_matches: vec![],
    };
    assert!(needs_confirmation_sheet(&structured_sight));
    let struct_sess = ImportSession::from_ready(structured_sight, true).unwrap();
    assert!(struct_sess.sight_has_usersights_structure);
    assert_eq!(
        struct_sess.sight_vehicle_targets,
        vec!["germ_leopard_2a7v", "ussr_t_80u"]
    );
    assert_eq!(struct_sess.resolve_sight_scope_override("ignored"), None);
    assert!(!struct_sess.should_auto_add_match_exp_class());
}

/// Serializes GPUI tests that read/write the process-global `rust_i18n` locale so concurrent
/// `apply_locale(EnUs)` / `apply_locale(ZhCn)` calls cannot flip tab label widths mid-click.
static LOCALE_TEST_LOCK: Mutex<()> = Mutex::new(());

fn lock_locale() -> MutexGuard<'static, ()> {
    LOCALE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn open_idle_store(paths: DataPaths) -> AppStore {
    AppStore::open_paths_with_process_checker(
        paths,
        Arc::new(wingman_sys::MockProcessChecker::idle()),
    )
    .unwrap()
}

#[gpui::test]
fn app_shell_renders_real_store_and_playset_transitions(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    // Verify zero mock data at startup
    assert!(initial_store.snapshot().overview.is_vanilla);
    assert_eq!(initial_store.snapshot().overview.total_skins, 0);
    assert_eq!(initial_store.snapshot().overview.total_sounds, 0);
    assert_eq!(initial_store.snapshot().overview.total_sights, 0);
    assert_eq!(initial_store.snapshot().overview.total_locs, 0);
    assert!(initial_store.snapshot().overview.playsets.is_empty());

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        apply_locale(AppLocale::ZhCn, cx);
        cx.new(|_| initial_store)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // Draw initial frame (Home in Vanilla mode)
    cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
    })
    .unwrap();

    // Create playset, switch to it, change language & deploy strategy, then delete active playset
    cx.update(|cx| {
        let created = store
            .update(cx, |s, cx| s.create_playset("陆战常用", cx))
            .unwrap();
        store
            .update(cx, |s, cx| {
                s.switch_playset_sync(Some(created.id.clone()), cx)
            })
            .unwrap();

        let snap = store.read(cx).snapshot().clone();
        assert!(!snap.overview.is_vanilla);
        assert_eq!(
            snap.overview.active_playset_name.as_deref(),
            Some("陆战常用")
        );
        assert_eq!(snap.overview.playsets.len(), 1);

        store
            .update(cx, |s, cx| s.set_language(Language::EnUs, cx))
            .unwrap();
        apply_locale(AppLocale::EnUs, cx);
        store
            .update(cx, |s, cx| {
                s.set_deploy_strategy(DeployStrategy::AlwaysCopy, cx)
            })
            .unwrap();

        let snap2 = store.read(cx).snapshot().clone();
        assert_eq!(snap2.settings.settings.language, Language::EnUs);
        assert_eq!(
            snap2.settings.settings.deploy_strategy,
            DeployStrategy::AlwaysCopy
        );

        // Deleting active playset returns cleanly to Vanilla
        store
            .update(cx, |s, cx| s.delete_playset_sync(&created.id, cx))
            .unwrap();
        let snap3 = store.read(cx).snapshot().clone();
        assert!(snap3.overview.is_vanilla);
        assert!(snap3.overview.playsets.is_empty());
    });

    // Re-draw after state mutations to verify UI updates without panics
    cx.update_window(handle, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .unwrap();
}

#[gpui::test]
fn interactive_playset_trigger_width_delete_a11y_and_settings_language(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        apply_locale(AppLocale::ZhCn, cx);
        cx.new(|_| initial_store)
    });

    // Seed two real playsets and activate the first one
    let (ps1_id, ps2_id) = cx.update(|cx| {
        let p1 = store
            .update(cx, |s, cx| s.create_playset("陆战全能配置", cx))
            .unwrap();
        let p2 = store
            .update(cx, |s, cx| s.create_playset("空战语音方案", cx))
            .unwrap();
        store
            .update(cx, |s, cx| s.switch_playset_sync(Some(p1.id.clone()), cx))
            .unwrap();
        store.update(cx, |s, cx| s.set_manage_playset_id(Some(p1.id.clone()), cx));
        (p1.id, p2.id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. Home: verify playset trigger pill renders visible non-zero label width (no 0px collapse!)
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let label = window.find("home-playset-menu-trigger-label");
        assert!(
            label.bounds().size.width > px(40.),
            "expected Home playset trigger label width > 40px, got {:?}",
            label.bounds().size.width
        );

        // 2. Navigate to Manage and verify Manage playset trigger label width too
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        let manage_label = window.find("manage-playset-menu-trigger-label");
        assert!(
            manage_label.bounds().size.width > px(40.),
            "expected Manage playset trigger label width > 40px, got {:?}",
            manage_label.bounds().size.width
        );

        // 3. Open Manage Playset dropdown & verify semantic delete button Role::Button on user playset
        //    and NO delete button on Vanilla
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        assert!(window.try_find("manage-playset-menu-vanilla").is_some());
        let del_id = format!("manage-playset-menu-del-{ps2_id}");
        let del_btn = window.find(gpui::SharedString::from(del_id.clone()));
        assert_eq!(del_btn.role(), Some(Role::Button));

        // 4. Click trailing delete button for ps2 -> opens delete dialog WITHOUT switching active playset
        window.click(gpui::SharedString::from(del_id), cx);
        window.render_frame(cx);
        assert!(
            window.try_find("delete-playset-dialog").is_some(),
            "expected delete playset confirm dialog to open"
        );
        assert_eq!(
            store
                .read(cx)
                .snapshot()
                .overview
                .active_playset_id
                .as_deref(),
            Some(ps1_id.as_str()),
            "clicking trailing delete must not switch the active playset"
        );

        // Confirm delete dialog -> background executor deletes ps2 while keeping ps1 active
        window.click("confirm", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            store.read(cx).snapshot().overview.playsets.len(),
            1,
            "ps2 should have been deleted via trailing delete button + confirm dialog"
        );
        assert_eq!(
            store
                .read(cx)
                .snapshot()
                .overview
                .active_playset_id
                .as_deref(),
            Some(ps1_id.as_str())
        );

        // 5. Open Manage playset dropdown and click Vanilla -> switches ONLY Manage editing target,
        //    leaving Home's active_playset_id untouched!
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click("manage-playset-menu-vanilla", cx);
        window.render_frame(cx);
        assert_eq!(
            store.read(cx).manage_playset_id(),
            None,
            "clicking Vanilla in Manage dropdown should set Manage editing target to Vanilla"
        );
        assert_eq!(
            store
                .read(cx)
                .snapshot()
                .overview
                .active_playset_id
                .as_deref(),
            Some(ps1_id.as_str()),
            "Manage dropdown must NOT modify Home's active playset"
        );

        // Switch Home to Vanilla via Home's dropdown -> updates active_playset_id
        window.click("sidebar-item-home", cx);
        window.render_frame(cx);
        window.click("home-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click("home-playset-menu-vanilla", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            store.read(cx).snapshot().overview.is_vanilla,
            "clicking Vanilla item in Home dropdown should switch active playset to Vanilla"
        );

        // 6. Navigate to Settings and switch language zh-CN -> en-US -> zh-CN via ChoiceTile UI
        window.click("sidebar-item-settings", cx);
        window.render_frame(cx);
        window.click("settings-language-tile", cx);
        window.render_frame(cx);
        window.click(
            (gpui::ElementId::from("settings-language-tile"), "en-US"),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            store.read(cx).snapshot().settings.settings.language,
            Language::EnUs
        );

        window.click("settings-language-tile", cx);
        window.render_frame(cx);
        window.click(
            (gpui::ElementId::from("settings-language-tile"), "zh-CN"),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            store.read(cx).snapshot().settings.settings.language,
            Language::ZhCn
        );
    })
    .unwrap();
}

#[test]
fn version_badge_omits_source_prefix_and_empty_versions() {
    assert_eq!(format_version_badge(None), None);
    assert_eq!(format_version_badge(Some("")), None);
    assert_eq!(format_version_badge(Some("   ")), None);
    assert_eq!(
        format_version_badge(Some("2.63.0.21")),
        Some("v2.63.0.21".to_owned())
    );
    assert_eq!(
        format_version_badge(Some("v2.63.0.21")),
        Some("v2.63.0.21".to_owned())
    );
    let badge = format_version_badge(Some("2.63.0.21")).unwrap();
    assert!(!badge.contains("Steam"));
    assert!(!badge.contains("Gaijin"));
    assert!(!badge.contains("Epic"));
    assert!(!badge.contains("手动"));
}

#[test]
fn six_manage_tabs_roundtrip_icons_and_hangar_mission_import_sessions() {
    let all_tabs: [ManageTab; 6] = [
        ManageCategory::Skins,
        ManageCategory::Sounds,
        ManageCategory::Sights,
        ManageCategory::Localization,
        ManageCategory::Hangars,
        ManageCategory::Missions,
    ];
    for tab in all_tabs {
        assert_eq!(ManageCategory::from_id(tab.as_id()), Some(tab));
        assert_eq!(ManageCategory::from_mod_kind(tab.to_mod_kind()), tab);
    }

    // Verify new Material Symbols render cleanly (outlined & filled)
    let _ = symbol_icon(Symbol::WAREHOUSE);
    let _ = symbol_icon_filled(Symbol::WAREHOUSE);
    let _ = symbol_icon(Symbol::FLAG);
    let _ = symbol_icon_filled(Symbol::FLAG);

    // Verify localized labels for all 6 kinds directly from locale YAML without mutating global locale
    let zh_raw = include_str!("../locales/zh-CN.yml");
    let en_raw = include_str!("../locales/en-US.yml");
    for expected in [
        "sounds_title: \"音效\"",
        "hangars_title: \"机库\"",
        "missions_title: \"任务\"",
        "sounds: \"音效\"",
        "localization: \"文本\"",
        "hangars: \"机库\"",
        "missions: \"任务\"",
    ] {
        assert!(
            zh_raw.contains(expected),
            "expected `{expected}` in zh-CN.yml"
        );
    }
    for expected in [
        "sounds_title: \"Audio\"",
        "hangars_title: \"Hangars\"",
        "missions_title: \"Missions\"",
        "sounds: \"Audio\"",
        "localization: \"Text\"",
        "hangars: \"Hangars\"",
        "missions: \"Missions\"",
    ] {
        assert!(
            en_raw.contains(expected),
            "expected `{expected}` in en-US.yml"
        );
    }

    assert!(matches!(
        mod_kind_label(ModKind::Sound).as_str(),
        "音效" | "Audio"
    ));
    assert!(matches!(
        mod_kind_label(ModKind::Hangar).as_str(),
        "机库" | "Hangars"
    ));
    assert!(matches!(
        mod_kind_label(ModKind::Mission).as_str(),
        "任务" | "Missions"
    ));

    // Verify ImportSession handles Hangar & Mission variants cleanly
    let hangar_plan = SniffResult {
        source_path: PathBuf::from("block_island.zip"),
        display_name: "Block Island".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Hangar,
            variants: vec![ImportVariant {
                id: "h1".into(),
                label: "Block Island".into(),
                kind: ModKind::Hangar,
                relative_root: PathBuf::new(),
                byte_size: 2048,
                file_count: 5,
                selected_by_default: true,
                metadata: VariantMetadata::Hangar {
                    entry_blk: "island_block_v2.blk".into(),
                    mission_blk: None,
                    has_custom_content: true,
                    file_count: 5,
                },
                content_fingerprint: None,
                existing_matches: vec![],
            }],
            mutually_exclusive: false,
        },
        warnings: vec![],
        total_files: 5,
        total_bytes: 2048,
        preview_bytes: None,
        preview_sight_geometry: None,
        existing_matches: vec![],
    };
    assert!(!needs_confirmation_sheet(&hangar_plan));
    let hangar_sess = ImportSession::from_ready(hangar_plan, true).unwrap();
    assert_eq!(hangar_sess.kind, ModKind::Hangar);
    assert_eq!(hangar_sess.ordered_selected_ids(), vec!["h1"]);

    let mission_plan = SniffResult {
        source_path: PathBuf::from("TankPolygon.zip"),
        display_name: "Tank Polygon".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Mission,
            variants: vec![ImportVariant {
                id: "m1".into(),
                label: "Tank Polygon".into(),
                kind: ModKind::Mission,
                relative_root: PathBuf::new(),
                byte_size: 8192,
                file_count: 4,
                selected_by_default: true,
                metadata: VariantMetadata::Mission {
                    mission_blks: vec!["a.blk".into(), "b.blk".into(), "c.blk".into()],
                    has_loc_csv: true,
                    has_custom_content: false,
                    file_count: 4,
                },
                content_fingerprint: None,
                existing_matches: vec![],
            }],
            mutually_exclusive: false,
        },
        warnings: vec![],
        total_files: 4,
        total_bytes: 8192,
        preview_bytes: None,
        preview_sight_geometry: None,
        existing_matches: vec![],
    };
    assert!(!needs_confirmation_sheet(&mission_plan));
    let mission_sess = ImportSession::from_ready(mission_plan, true).unwrap();
    assert_eq!(mission_sess.kind, ModKind::Mission);
    assert_eq!(mission_sess.ordered_selected_ids(), vec!["m1"]);
}

fn setup_mock_wt_dir(wt_root: &Path, version: Option<&str>) {
    fs::create_dir_all(wt_root.join("win64")).unwrap();
    fs::create_dir_all(wt_root.join("content")).unwrap();
    fs::write(wt_root.join("win64/aces.exe"), b"MOCK_ACES").unwrap();
    fs::write(
        wt_root.join("config.blk"),
        "sound{\n  enable_mod:b=no\n}\ndebug{\n  testLocalization:b=no\n}\n",
    )
    .unwrap();
    if let Some(ver) = version {
        fs::write(wt_root.join("content/pkg_main.ver"), ver).unwrap();
    }
}

fn write_file(path: &Path, contents: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

#[gpui::test]
fn home_hero_omits_path_shows_version_only_and_renders_3x2_grid(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_with_ver = temp.path().join("SteamLibrary/common/War Thunder");
    setup_mock_wt_dir(&wt_with_ver, Some("2.63.0.21"));

    let wt_no_ver = temp.path().join("NoVersionWT");
    setup_mock_wt_dir(&wt_no_ver, None);

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_with_ver.join("UserSights")), cx);
                s.set_game_dir(wt_with_ver.clone(), cx)
            })
            .unwrap();
        entity
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        // 1. Version pill renders ONLY "v2.63.0.21" (no Steam / Gaijin / Epic / 手动 prefix)
        let ver_node = window.find("home-hero-version-text");
        assert_eq!(ver_node.value(), Some("v2.63.0.21"));
        assert_eq!(ver_node.label(), Some("v2.63.0.21"));

        // 2. Auto-detect / settings buttons hidden once game_dir is set, and NO path shown on Home
        assert!(window.try_find("home-auto-detect-btn").is_none());
        assert!(window.try_find("home-open-settings-btn").is_none());
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                for forbidden in ["SteamLibrary", "Steam ·", "Gaijin ·", "Epic ·", "手动 ·"] {
                    assert!(
                        !txt.contains(forbidden),
                        "Home view must not display `{forbidden}`; found `{txt}`"
                    );
                }
            }
        }

        // 3. All 6 category summary cards exist in a 3x2 grid
        let skins = window.find("home-cat-skins").bounds();
        let sounds = window.find("home-cat-sounds").bounds();
        let sights = window.find("home-cat-sights").bounds();
        let loc = window.find("home-cat-loc").bounds();
        let hangars = window.find("home-cat-hangars").bounds();
        let missions = window.find("home-cat-missions").bounds();

        assert_eq!(skins.origin.y, sounds.origin.y);
        assert_eq!(sounds.origin.y, sights.origin.y);
        assert_eq!(loc.origin.y, hangars.origin.y);
        assert_eq!(hangars.origin.y, missions.origin.y);
        assert!(loc.origin.y > skins.origin.y);

        // 4. Bottom status cards (config.blk & Library) align top and bottom edges
        let flags_card = window.find("home-flags-card").bounds();
        let library_card = window.find("home-library-card").bounds();
        assert_eq!(
            flags_card.origin.y, library_card.origin.y,
            "bottom Home summary cards must align at the top"
        );
        assert_eq!(
            flags_card.size.height, library_card.size.height,
            "bottom Home summary cards must stretch to identical height so bottom edges align"
        );

        // 5. config.blk card includes hangarBlk row (Default when unset, filename when set)
        assert_eq!(
            window.find("home-flag-hangar-label").value(),
            Some("hangarBlk")
        );
        assert!(
            matches!(
                window.find("home-flag-hangar-value").value(),
                Some("默认" | "Default")
            ),
            "expected muted Default/默认 pill when hangarBlk is unset, got {:?}",
            window.find("home-flag-hangar-value").value()
        );

        // Update config.blk with an active hangarBlk -> Home card renders the exact .blk filename
        fs::write(
            wt_with_ver.join("config.blk"),
            "hangarBlk:t=\"island_block_v2.blk\"\nsound{\n  enable_mod:b=no\n}\ndebug{\n  testLocalization:b=no\n}\n",
        )
        .unwrap();
        store.update(cx, |s, cx| s.refresh_environment(cx));
        window.render_frame(cx);
        assert_eq!(
            window.find("home-flag-hangar-value").value(),
            Some("island_block_v2.blk")
        );

        // 6. Clicking Hangars card navigates to Manage on Hangars tab
        window.click("home-cat-hangars", cx);
        window.render_frame(cx);
        let hangar_tab = window.find((ElementId::from("manage-category-group"), "hangars"));
        assert!(
            hangar_tab.checked() == Some(true) || hangar_tab.selected() == Some(true),
            "expected Hangars tab to be active after clicking home-cat-hangars"
        );

        // Switch back to Home and point to a game dir without a version -> pill omitted cleanly
        window.click("sidebar-item-home", cx);
        store
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_no_ver.join("UserSights")), cx);
                s.set_game_dir(wt_no_ver.clone(), cx)
            })
            .unwrap();
        window.render_frame(cx);
        assert!(
            window.try_find("home-hero-version-text").is_none(),
            "version pill must be omitted cleanly when version is None"
        );
    })
    .unwrap();
}

#[gpui::test]
fn manage_six_tabs_hangar_and_mission_cards_and_toggling(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();

    // Build two real Hangar source folders (one basic, one with custom content/pkg_local assets)
    let hangar1_dir = temp.path().join("Testsite");
    write_file(
        &hangar1_dir.join("testsite_hangar.blk"),
        b"hangarMission:t=\"testsite_hangar_mission.blk\"\ncameraPlanes:p2=1,13000\n",
    );
    write_file(
        &hangar1_dir.join("testsite_hangar_mission.blk"),
        b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
    );

    let hangar2_dir = temp.path().join("BlockIsland");
    write_file(
        &hangar2_dir.join("island_block_v2.blk"),
        b"objectSphereDefaultScreenAspectRatio:r=1.77\nadditionalHangarCameraBias:r=0.13\n",
    );
    write_file(
        &hangar2_dir.join("content/pkg_local/levels/island.blk"),
        b"customLevelMap:t=\"levels\\island.jpg\"\n",
    );
    write_file(
        &hangar2_dir.join("content/pkg_local/levels/island.bin"),
        b"LEVELBIN",
    );

    // Build two real Mission source folders (one single .blk, one multi .blk + usr_*.csv loc)
    let mission1_dir = temp.path().join("SoloMission");
    write_file(
        &mission1_dir.join("UserMissions/solo_test.blk"),
        b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
    );

    let mission2_dir = temp.path().join("TankPolygon");
    write_file(
        &mission2_dir.join("TankPolygon/tp_a.blk"),
        b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
    );
    write_file(
        &mission2_dir.join("TankPolygon/tp_b.blk"),
        b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
    );
    write_file(
        &mission2_dir.join("TankPolygon/usr_tp.csv"),
        b"\"<ID|readonly|noverify>\";\"<English>\"\r\n\"missions/tp\";\"Tank Polygon\"\r\n",
    );

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, h1_id, h2_id, m1_id, m2_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);

        let ps = entity
            .update(cx, |s, cx| s.create_playset("陆战机库方案", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));

        let core = entity.read(cx).core_handle();
        let opts = CommitImportOptions {
            enable_in_active_playset: false,
            ..Default::default()
        };

        let p_h1 = sniff_on_core(&core, &hangar1_dir).unwrap();
        let (r_h1, _) = commit_import_on_core(&core, &p_h1, vec![], opts.clone());
        let h1_id = r_h1.unwrap().import_report.imported[0].id().to_owned();

        let p_h2 = sniff_on_core(&core, &hangar2_dir).unwrap();
        let (r_h2, _) = commit_import_on_core(&core, &p_h2, vec![], opts.clone());
        let h2_id = r_h2.unwrap().import_report.imported[0].id().to_owned();

        let p_m1 = sniff_on_core(&core, &mission1_dir).unwrap();
        let (r_m1, _) = commit_import_on_core(&core, &p_m1, vec![], opts.clone());
        let m1_id = r_m1.unwrap().import_report.imported[0].id().to_owned();

        let p_m2 = sniff_on_core(&core, &mission2_dir).unwrap();
        let (r_m2, snap) = commit_import_on_core(&core, &p_m2, vec![], opts);
        let m2_id = r_m2.unwrap().import_report.imported[0].id().to_owned();

        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, h1_id, h2_id, m1_id, m2_id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. Navigate to Manage and verify all 6 tabs exist
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);

        for tab_id in [
            "skins",
            "sounds",
            "sights",
            "localization",
            "hangars",
            "missions",
        ] {
            assert!(
                window
                    .try_find((ElementId::from("manage-category-group"), tab_id))
                    .is_some(),
                "expected Manage tab `{tab_id}` to exist"
            );
        }

        // Switch to Hangars tab & verify both Hangar cards exist
        window.click((ElementId::from("manage-category-group"), "hangars"), cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find(SharedString::from(format!("hangar-card-{h1_id}")))
                .is_some()
        );
        assert!(
            window
                .try_find(SharedString::from(format!("hangar-card-{h2_id}")))
                .is_some()
        );

        // Toggle Hangar 1 ON via its Switch
        window.click(SharedString::from(format!("mod-switch-{h1_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = store.read(cx).snapshot().clone();
        assert_eq!(snap.hangars.enabled_count, 1);
        assert_eq!(
            snap.hangars.active_hangar_id.as_deref(),
            Some(h1_id.as_str())
        );

        // Toggle Hangar 2 ON -> single-active hangar switches cleanly from h1 to h2
        window.click(SharedString::from(format!("mod-switch-{h2_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = store.read(cx).snapshot().clone();
        assert_eq!(snap.hangars.enabled_count, 1);
        assert_eq!(
            snap.hangars.active_hangar_id.as_deref(),
            Some(h2_id.as_str())
        );

        // Navigate back to Home and click Missions category card -> lands on Missions tab
        window.click("sidebar-item-home", cx);
        window.render_frame(cx);
        window.click("home-cat-missions", cx);
        window.render_frame(cx);
        let mission_tab = window.find((ElementId::from("manage-category-group"), "missions"));
        assert!(
            mission_tab.checked() == Some(true) || mission_tab.selected() == Some(true),
            "expected Missions tab to be active after clicking home-cat-missions"
        );
        assert!(
            window
                .try_find(SharedString::from(format!("mission-card-{m1_id}")))
                .is_some()
        );
        assert!(
            window
                .try_find(SharedString::from(format!("mission-card-{m2_id}")))
                .is_some()
        );

        // Toggle Mission 1 ON
        window.click(SharedString::from(format!("mod-switch-{m1_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(store.read(cx).snapshot().missions.enabled_count, 1);

        // Toggle Mission 2 ON (multi-select: both missions enabled simultaneously)
        window.click(SharedString::from(format!("mod-switch-{m2_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = store.read(cx).snapshot().clone();
        assert_eq!(snap.missions.enabled_count, 2);
        assert_eq!(snap.overview.missions_enabled, 2);
        assert_eq!(snap.overview.missions_total, 2);
    })
    .unwrap();
}

#[test]
fn hero_card_palette_distinguishes_light_green_running_and_idle_states() {
    assert_eq!(
        hero_card_idle_color_roles(true),
        (ColorRole::PrimaryContainer, ColorRole::OnPrimaryContainer)
    );
    assert_eq!(
        hero_card_idle_color_roles(false),
        (ColorRole::SurfaceContainerHigh, ColorRole::OnSurface)
    );

    for (appearance, expected_bg_argb, expected_fg_argb, expected_accent_argb, is_dark) in [
        (
            WindowAppearance::Light,
            RUNNING_HERO_CONTAINER_LIGHT_ARGB,
            RUNNING_HERO_CONTENT_LIGHT_ARGB,
            RUNNING_HERO_ACCENT_LIGHT_ARGB,
            false,
        ),
        (
            WindowAppearance::Dark,
            RUNNING_HERO_CONTAINER_DARK_ARGB,
            RUNNING_HERO_CONTENT_DARK_ARGB,
            RUNNING_HERO_ACCENT_DARK_ARGB,
            true,
        ),
    ] {
        let theme = build_theme(appearance);
        let running = hero_card_palette_for_theme(true, true, &theme);
        let idle_configured = hero_card_palette_for_theme(false, true, &theme);
        let idle_unconfigured = hero_card_palette_for_theme(false, false, &theme);

        let expected_bg = argb_hsla(expected_bg_argb);
        let expected_content = argb_hsla(expected_fg_argb);
        let expected_accent = argb_hsla(expected_accent_argb);
        assert_eq!(
            running.container, expected_bg,
            "running hero in {appearance:?} must use the calm sage container"
        );
        assert_eq!(
            running.content, expected_content,
            "running hero in {appearance:?} must use high-contrast foreground"
        );
        assert_eq!(running.version_pill_bg, expected_content.opacity(0.14));
        assert_eq!(running.version_pill_fg, expected_content);
        assert_eq!(running.status_accent, Some(expected_accent));
        assert_eq!(running.border, Some(expected_accent.opacity(0.34)));
        assert_eq!(idle_configured.status_accent, None);
        assert_eq!(idle_configured.border, None);
        if is_dark {
            assert!(
                running.container.l < 0.25,
                "dark-mode running hero must remain glare-free deep slate-teal (l < 0.25), got l={}",
                running.container.l
            );
            assert!(
                running.content.l > 0.78,
                "dark-mode running hero text must stay crisp high-contrast (l > 0.78), got l={}",
                running.content.l
            );
        } else {
            assert!(
                running.container.l > 0.85,
                "light-mode running hero must stay softly tinted frost-teal (l > 0.85), got l={}",
                running.container.l
            );
        }
        assert!(
            running.container.s < 0.55,
            "running hero in {appearance:?} must stay calm and glare-free (s < 0.55), got s={}",
            running.container.s
        );

        let [_, r, g, b] = expected_bg_argb.to_be_bytes();
        assert!(
            g > r && b > r,
            "running hero color in {appearance:?} must be cool slate-teal (g,b > r), got rgb({r},{g},{b})"
        );
        assert_ne!(
            running.container, idle_configured.container,
            "running hero must differ from idle configured"
        );
        assert_ne!(
            running.container, idle_unconfigured.container,
            "running hero must differ from idle unconfigured"
        );
    }
}

fn assert_home_hero_running_state_rendering(cx: &mut TestAppContext, appearance: WindowAppearance) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.63.0.21"));

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(appearance), cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        entity
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        // 1. Force idle state (`game_running == false`) and inspect painted Hero Card background
        store.update(cx, |s, cx| {
            let mut snap = s.snapshot().clone();
            let mut ov = (*snap.overview).clone();
            ov.game_running = false;
            ov.running_processes.clear();
            snap.overview = Arc::new(ov);
            snap.revision += 1;
            s.apply_snapshot(snap, cx);
        });
        window.render_frame(cx);

        assert!(
            window.try_find("home-game-running-banner").is_none(),
            "idle Home must not render a running-game warning banner"
        );
        let idle_expected = hero_card_palette(false, true, window, cx).container;
        let running_expected = hero_card_palette(true, true, window, cx).container;
        assert_ne!(idle_expected, running_expected);

        let hero_idle_bounds = window.find("home-hero-card").bounds();
        let idle_quads = painted_quads(window);
        assert!(
            idle_quads
                .iter()
                .any(|q| q.background == idle_expected.into()),
            "expected idle Hero Card ({hero_idle_bounds:?}) to paint PrimaryContainer in {appearance:?}"
        );
        assert!(
            !idle_quads
                .iter()
                .any(|q| q.background == running_expected.into()),
            "idle Home must not paint light-green running hero background in {appearance:?}"
        );
        assert_ne!(
            window.find("home-playset-menu-trigger").disabled(),
            Some(true),
            "idle Home playset trigger must be enabled"
        );

        // 2. Flip to running state (`game_running == true`) and verify:
        //    - NO warning banner is rendered
        //    - Hero Card switches to fresh light green
        //    - Home Playset dropdown trigger is greyed out / disabled and cannot be opened
        //    - Version pill remains crisp & visible inside the Hero Card
        store.update(cx, |s, cx| {
            let mut snap = s.snapshot().clone();
            let mut ov = (*snap.overview).clone();
            ov.game_running = true;
            ov.running_processes = vec!["aces.exe".into()];
            snap.overview = Arc::new(ov);
            snap.revision += 1;
            s.apply_snapshot(snap, cx);
        });
        window.render_frame(cx);

        assert!(
            window.try_find("home-game-running-banner").is_none(),
            "running Home must NOT render any running-game warning banner"
        );
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("War Thunder 正在运行") && !txt.contains("War Thunder is running"),
                    "Home must not render running warning banner copy; found `{txt}`"
                );
            }
        }

        let running_quads = painted_quads(window);
        assert!(
            running_quads
                .iter()
                .any(|q| q.background == running_expected.into()),
            "expected running Hero Card to paint light-green running background in {appearance:?}"
        );

        let home_trigger = window.find("home-playset-menu-trigger");
        assert_eq!(
            home_trigger.disabled(),
            Some(true),
            "Home playset dropdown trigger must be disabled while War Thunder is running"
        );
        assert!(
            window.try_find("home-playset-menu-vanilla").is_none(),
            "disabled Home playset menu must stay closed"
        );

        assert_eq!(window.find("home-hero-version-text").value(), Some("v2.63.0.21"));
        assert!(
            window
                .find("home-playset-menu-trigger-label")
                .bounds()
                .size
                .width
                > px(30.)
        );
    })
    .unwrap();
}

#[gpui::test]
fn home_hero_reflects_game_running_color_without_warning_banner_light(cx: &mut TestAppContext) {
    assert_home_hero_running_state_rendering(cx, WindowAppearance::Light);
}

#[gpui::test]
fn home_hero_reflects_game_running_color_without_warning_banner_dark(cx: &mut TestAppContext) {
    assert_home_hero_running_state_rendering(cx, WindowAppearance::Dark);
}

#[derive(Clone, Default)]
struct TestToggleProcessChecker {
    running: Arc<Mutex<Vec<String>>>,
}

impl TestToggleProcessChecker {
    fn set_running(&self, procs: &[&str]) {
        *self.running.lock().unwrap() = procs.iter().map(|s| (*s).to_owned()).collect();
    }
}

impl wingman_sys::ProcessChecker for TestToggleProcessChecker {
    fn running_processes_matching(&self, names: &[&str]) -> Vec<wingman_sys::RunningProcess> {
        self.running
            .lock()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, p)| names.iter().any(|n| n.eq_ignore_ascii_case(p)))
            .map(|(idx, p)| wingman_sys::RunningProcess {
                pid: 2000 + idx as u32,
                name: p.clone(),
            })
            .collect()
    }
}

#[gpui::test]
fn manage_locks_active_playset_and_unlocks_other_playsets_while_game_running(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.63.0.21"));

    // Prepare two skins and two conflicting sound mods
    let skin1_dir = temp.path().join("SkinAlpha");
    write_file(
        &skin1_dir.join("j_35d.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
    );
    write_file(&skin1_dir.join("a.dds"), b"SKIN1");

    let skin2_dir = temp.path().join("SkinBeta");
    write_file(
        &skin2_dir.join("f_16a.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"b*\"\n to:t=\"b.dds\"\n}\n",
    );
    write_file(&skin2_dir.join("b.dds"), b"SKIN2");

    let snd1_dir = temp.path().join("SoundOne");
    write_file(&snd1_dir.join("aircraft_gui.bank"), b"SND1_BYTES");
    let snd2_dir = temp.path().join("SoundTwo");
    write_file(&snd2_dir.join("aircraft_gui.bank"), b"SND2_BYTES_LONGER");

    let checker = TestToggleProcessChecker::default();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store =
        AppStore::open_paths_with_process_checker(paths, Arc::new(checker.clone())).unwrap();

    let (store, ps_active_id, ps_other_id, skin1_id, skin2_id, snd1_id, snd2_id) =
        cx.update(|cx| {
            gpui_material::init(build_theme(WindowAppearance::Dark), cx);
            apply_locale(AppLocale::ZhCn, cx);
            let entity = cx.new(|_| initial_store);
            entity
                .update(cx, |s, cx| {
                    s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                    s.set_game_dir(wt_dir.clone(), cx)
                })
                .unwrap();
            entity
                .update(cx, |s, cx| {
                    s.set_deploy_strategy(DeployStrategy::AlwaysCopy, cx)
                })
                .unwrap();

            let p1 = entity
                .update(cx, |s, cx| s.create_playset("陆战主力", cx))
                .unwrap();
            let p2 = entity
                .update(cx, |s, cx| s.create_playset("空战备用", cx))
                .unwrap();
            entity
                .update(cx, |s, cx| s.switch_playset_sync(Some(p1.id.clone()), cx))
                .unwrap();
            entity.update(cx, |s, cx| s.set_manage_playset_id(Some(p1.id.clone()), cx));

            let core = entity.read(cx).core_handle();
            let enable_opts = CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            };
            let lib_only_opts = CommitImportOptions {
                enable_in_active_playset: false,
                ..Default::default()
            };

            let p_s1 = sniff_on_core(&core, &skin1_dir).unwrap();
            let (r_s1, _) = commit_import_on_core(&core, &p_s1, vec![], enable_opts.clone());
            let skin1_id = r_s1.unwrap().import_report.imported[0].id().to_owned();

            let p_s2 = sniff_on_core(&core, &skin2_dir).unwrap();
            let (r_s2, _) = commit_import_on_core(&core, &p_s2, vec![], lib_only_opts);
            let skin2_id = r_s2.unwrap().import_report.imported[0].id().to_owned();

            let p_a1 = sniff_on_core(&core, &snd1_dir).unwrap();
            let (r_a1, _) = commit_import_on_core(&core, &p_a1, vec![], enable_opts.clone());
            let snd1_id = r_a1.unwrap().import_report.imported[0].id().to_owned();

            let p_a2 = sniff_on_core(&core, &snd2_dir).unwrap();
            let (r_a2, snap) = commit_import_on_core(&core, &p_a2, vec![], enable_opts);
            let snd2_id = r_a2.unwrap().import_report.imported[0].id().to_owned();

            entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
            (entity, p1.id, p2.id, skin1_id, skin2_id, snd1_id, snd2_id)
        });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // Simulate War Thunder starting up!
    checker.set_running(&["aces.exe"]);
    cx.update(|cx| {
        store.update(cx, |s, cx| s.refresh_environment(cx));
    });

    // 1. Verify Home playset trigger is disabled, then go to Manage and verify active playset is LOCKED
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("home-playset-menu-trigger").disabled(),
            Some(true),
            "Home playset dropdown must be disabled while running"
        );

        // Navigate to Manage (currently viewing active playset `陆战主力`)
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);

        assert!(
            window
                .try_find("manage-playset-menu-trigger-lock")
                .is_none(),
            "Manage playset trigger must NOT render a lock icon"
        );
        assert_ne!(
            window.find("manage-playset-menu-trigger").disabled(),
            Some(true),
            "Manage playset dropdown must remain selectable while running"
        );

        // All Skins controls on locked active playset are disabled
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-switch-{skin1_id}")))
                .disabled(),
            Some(true)
        );
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-switch-{skin2_id}")))
                .disabled(),
            Some(true)
        );
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-del-{skin1_id}")))
                .disabled(),
            Some(true)
        );
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-del-{skin2_id}")))
                .disabled(),
            Some(true)
        );

        // Sounds tab: switches & delete buttons are disabled on locked playset, no conflict banner
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);
        assert!(window.try_find("sounds-conflict-banner").is_none());
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-switch-{snd1_id}")))
                .disabled(),
            Some(true)
        );
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-del-{snd1_id}")))
                .disabled(),
            Some(true)
        );
        assert!(
            store
                .update(cx, |s, cx| s
                    .reorder_sound_in_manage_playset(&snd2_id, 0, cx))
                .is_err(),
            "reordering sounds on locked active playset must fail while War Thunder runs"
        );

        // Open Manage playset dropdown: active playset has its delete button disabled (no lock
        // icon), while non-active playset remains deletable and selectable!
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find(SharedString::from(format!(
                    "manage-playset-menu-lock-{ps_active_id}"
                )))
                .is_none(),
            "running active playset row must NOT render a lock icon in Manage dropdown"
        );
        let del_active = window.find(SharedString::from(format!(
            "manage-playset-menu-del-{ps_active_id}"
        )));
        let del_other = window.find(SharedString::from(format!(
            "manage-playset-menu-del-{ps_other_id}"
        )));
        assert_eq!(
            del_active.disabled(),
            Some(true),
            "running active playset delete button must be disabled"
        );
        assert_ne!(
            del_other.disabled(),
            Some(true),
            "non-active playset delete button must remain enabled"
        );
        assert_eq!(
            del_active.bounds().size,
            del_other.bounds().size,
            "disabled and enabled trash buttons must have identical dimensions"
        );
        assert_eq!(
            del_active.bounds().origin.x,
            del_other.bounds().origin.x,
            "disabled and enabled trash buttons must align on the exact same vertical axis"
        );

        // Select non-active playset `空战备用` in Manage -> unlocks all editing controls without deploying!
        window.click(
            SharedString::from(format!("manage-playset-menu-ps-{ps_other_id}")),
            cx,
        );
        window.render_frame(cx);

        assert_eq!(
            store.read(cx).manage_playset_id(),
            Some(ps_other_id.as_str())
        );
        assert_eq!(
            store
                .read(cx)
                .snapshot()
                .overview
                .active_playset_id
                .as_deref(),
            Some(ps_active_id.as_str()),
            "deployed active_playset_id must remain unchanged"
        );
        assert_ne!(
            window
                .find(SharedString::from(format!("mod-switch-{snd1_id}")))
                .disabled(),
            Some(true),
            "sound switches must unlock on non-active playset"
        );

        // Enable snd1 in non-active playset `空战备用`
        window.click(SharedString::from(format!("mod-switch-{snd1_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Enable snd2 in non-active playset `空战备用`
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(store.read(cx).manage_snapshot().sounds.enabled_count, 1);
        window.click(SharedString::from(format!("mod-switch-{snd2_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Reorder snd2 up above snd1 in non-active playset `空战备用` -> succeeds while game runs!
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(store.read(cx).manage_snapshot().sounds.enabled_count, 2);
        let rep = store
            .update(cx, |s, cx| {
                s.reorder_sound_in_manage_playset(&snd2_id, 0, cx)
            })
            .unwrap();
        assert!(
            rep.is_none(),
            "reordering sounds on inactive playset must only save settings.toml"
        );
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let m_snap = store.read(cx).manage_snapshot().clone();
        assert_eq!(m_snap.sounds.items[0].record.id, snd2_id);
        assert_eq!(m_snap.sounds.items[0].priority_index, Some(0));

        // Verify <WT_ROOT>/sound/mod/aircraft_gui.bank STILL belongs to active playset's snd1!
        assert_eq!(
            fs::read(wt_dir.join("sound/mod/aircraft_gui.bank")).unwrap(),
            b"SND1_BYTES"
        );

        // Check Skins tab on non-active playset: skin2 (inactive in running playset) has enabled
        // delete button, whereas skin1 (currently deployed in running playset) has disabled delete.
        window.click((ElementId::from("manage-category-group"), "skins"), cx);
        window.render_frame(cx);
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-del-{skin1_id}")))
                .disabled(),
            Some(true)
        );
        assert_ne!(
            window
                .find(SharedString::from(format!("mod-del-{skin2_id}")))
                .disabled(),
            Some(true)
        );
    })
    .unwrap();

    // Game exits (`true -> false`): Manage keeps its independent editing selection (`ps_other_id`),
    // and switching Manage back to `ps_active_id` shows all controls unlocked again!
    checker.set_running(&[]);
    cx.update(|cx| {
        store.update(cx, |s, cx| s.refresh_environment(cx));
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            store.read(cx).manage_playset_id(),
            Some(ps_other_id.as_str()),
            "exiting the game must keep Manage's independent playset selection untouched"
        );
        assert_eq!(
            store
                .read(cx)
                .snapshot()
                .overview
                .active_playset_id
                .as_deref(),
            Some(ps_active_id.as_str())
        );

        // Manually switch Manage back to `ps_active_id` -> controls are now unlocked!
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click(
            SharedString::from(format!("manage-playset-menu-ps-{ps_active_id}")),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            store.read(cx).manage_playset_id(),
            Some(ps_active_id.as_str())
        );
        assert_ne!(
            window
                .find(SharedString::from(format!("mod-switch-{skin1_id}")))
                .disabled(),
            Some(true)
        );

        // Return to Home: playset dropdown is enabled again!
        window.click("sidebar-item-home", cx);
        window.render_frame(cx);
        assert_ne!(
            window.find("home-playset-menu-trigger").disabled(),
            Some(true)
        );
    })
    .unwrap();
}

#[gpui::test]
fn playset_menu_fixed_width_and_edge_alignment_on_home_and_manage(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, long_ps_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        let _short = entity
            .update(cx, |s, cx| s.create_playset("P1", cx))
            .unwrap();
        let long = entity
            .update(cx, |s, cx| {
                s.create_playset("超级无敌非常长的陆战综合语音涂装配置方案名称", cx)
            })
            .unwrap();
        (entity, long.id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    let assert_aligned =
        |trigger: gpui::Bounds<gpui::Pixels>, menu: gpui::Bounds<gpui::Pixels>, ctx: &str| {
            let tw = f32::from(trigger.size.width);
            let mw = f32::from(menu.size.width);
            let tl = f32::from(trigger.left());
            let ml = f32::from(menu.left());
            let tr = f32::from(trigger.right());
            let mr = f32::from(menu.right());

            assert!(
                (tw - PLAYSET_MENU_WIDTH_PX).abs() <= 1.0,
                "{ctx}: expected trigger width ~{PLAYSET_MENU_WIDTH_PX}px, got {tw}px"
            );
            assert!(
                (mw - tw).abs() <= 1.0,
                "{ctx}: expected menu width ({mw}px) == trigger width ({tw}px)"
            );
            assert!(
                (ml - tl).abs() <= 1.0,
                "{ctx}: expected menu left ({ml}px) == trigger left ({tl}px)"
            );
            assert!(
                (mr - tr).abs() <= 1.0,
                "{ctx}: expected menu right ({mr}px) == trigger right ({tr}px)"
            );
        };

    // 1. Home (Vanilla selected)
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("home-playset-menu-trigger", cx);
        window.render_frame(cx);
        let trigger = window.find("home-playset-menu-trigger").bounds();
        let menu = window.find("menu").bounds();
        assert_aligned(trigger, menu, "Home (Vanilla)");

        // Select the extra-long playset name on Home and re-verify alignment
        window.click(
            SharedString::from(format!("home-playset-menu-ps-{long_ps_id}")),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("home-playset-menu-trigger", cx);
        window.render_frame(cx);
        let trigger = window.find("home-playset-menu-trigger").bounds();
        let menu = window.find("menu").bounds();
        assert_aligned(trigger, menu, "Home (long playset name)");

        // Close Home menu before navigating
        window.click("home-playset-menu-trigger", cx);
        window.render_frame(cx);

        // 2. Manage (short & long playset names)
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        let manage_trigger = window.find("manage-playset-menu-trigger").bounds();
        let manage_menu = window.find("menu").bounds();
        assert_aligned(manage_trigger, manage_menu, "Manage (initial)");

        // Select extra-long playset name in Manage and verify trigger & popup stay fixed-width aligned
        window.click(
            SharedString::from(format!("manage-playset-menu-ps-{long_ps_id}")),
            cx,
        );
        window.render_frame(cx);
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        let manage_trigger_long = window.find("manage-playset-menu-trigger").bounds();
        let manage_menu_long = window.find("menu").bounds();
        assert_aligned(
            manage_trigger_long,
            manage_menu_long,
            "Manage (long playset name)",
        );
    })
    .unwrap();
}

#[gpui::test]
fn manage_playset_selection_is_decoupled_from_home_when_idle(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.63.0.21"));

    let skin1_dir = temp.path().join("SkinOne");
    write_file(
        &skin1_dir.join("j_35d.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
    );
    write_file(&skin1_dir.join("a.dds"), b"SKIN1");

    let skin2_dir = temp.path().join("SkinTwo");
    write_file(
        &skin2_dir.join("f_16a.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"b*\"\n to:t=\"b.dds\"\n}\n",
    );
    write_file(&skin2_dir.join("b.dds"), b"SKIN2");

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, ps_a_id, ps_b_id, _skin1_id, skin2_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        entity
            .update(cx, |s, cx| {
                s.set_deploy_strategy(DeployStrategy::AlwaysCopy, cx)
            })
            .unwrap();

        let p_a = entity
            .update(cx, |s, cx| s.create_playset("陆战A", cx))
            .unwrap();
        let p_b = entity
            .update(cx, |s, cx| s.create_playset("空战B", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(p_a.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| {
            s.set_manage_playset_id(Some(p_a.id.clone()), cx)
        });

        let core = entity.read(cx).core_handle();
        let p_s1 = sniff_on_core(&core, &skin1_dir).unwrap();
        let (r_s1, _) = commit_import_on_core(
            &core,
            &p_s1,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        );
        let skin1_id = r_s1.unwrap().import_report.imported[0].id().to_owned();

        let p_s2 = sniff_on_core(&core, &skin2_dir).unwrap();
        let (r_s2, snap) = commit_import_on_core(
            &core,
            &p_s2,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: false,
                ..Default::default()
            },
        );
        let skin2_id = r_s2.unwrap().import_report.imported[0].id().to_owned();
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));

        (entity, p_a.id, p_b.id, skin1_id, skin2_id)
    });

    assert!(wt_dir.join("UserSkins/SkinOne").is_dir());
    assert!(!wt_dir.join("UserSkins/SkinTwo").exists());

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. In Manage (while game is IDLE!), switch dropdown to `空战B` -> instant 0ms switch,
    //    Home's active playset stays `陆战A` and <WT_ROOT> is NOT touched!
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click(
            SharedString::from(format!("manage-playset-menu-ps-{ps_b_id}")),
            cx,
        );
        window.render_frame(cx);

        assert_eq!(store.read(cx).manage_playset_id(), Some(ps_b_id.as_str()));
        assert_eq!(
            store
                .read(cx)
                .snapshot()
                .overview
                .active_playset_id
                .as_deref(),
            Some(ps_a_id.as_str()),
            "Manage switch must NEVER modify Home's active_playset_id even when idle"
        );
        assert!(wt_dir.join("UserSkins/SkinOne").is_dir());

        // Toggle skin2 ON in `空战B` -> mutates settings.toml only, does NOT deploy skin2 to <WT_ROOT>
        window.click(SharedString::from(format!("mod-switch-{skin2_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(store.read(cx).manage_snapshot().skins.enabled_count, 1);
        assert!(wt_dir.join("UserSkins/SkinOne").is_dir());
        assert!(
            !wt_dir.join("UserSkins/SkinTwo").exists(),
            "editing non-active playset in Manage must NOT deploy to <WT_ROOT>"
        );

        // 2. Open "+ New Playset" from Manage -> no auto-activate-on-Home checkbox
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click("manage-playset-menu-new", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("create-playset-dialog").is_some(),
            "expected create playset dialog to open from Manage"
        );
        assert!(
            window.try_find("create-playset-activate").is_none(),
            "Manage's New Playset dialog must omit the activate-on-Home checkbox"
        );
        window.click("cancel", cx);
        window.render_frame(cx);

        // 3. Switch Home to Vanilla -> Home updates active_playset_id to None while Manage
        //    keeps editing `空战B`!
        window.click("sidebar-item-home", cx);
        window.render_frame(cx);
        window.click("home-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click("home-playset-menu-vanilla", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(store.read(cx).snapshot().overview.is_vanilla);
        assert_eq!(
            store.read(cx).manage_playset_id(),
            Some(ps_b_id.as_str()),
            "switching Home to Vanilla must NOT overwrite Manage's editing playset"
        );
    })
    .unwrap();
}

#[gpui::test]
fn sidebar_anchors_settings_at_bottom_in_expanded_and_collapsed_states(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        cx.new(|_| initial_store)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let assert_layout = |window: &gpui::Window, label: &str| {
            let home = window.find("sidebar-item-home").bounds();
            let manage = window.find("sidebar-item-manage").bounds();
            let settings = window.find("sidebar-item-settings").bounds();

            assert!(
                manage.origin.y > home.origin.y,
                "{label}: Manage must appear below Home"
            );
            assert!(
                settings.origin.y > manage.bottom() + px(100.),
                "{label}: Settings ({:?}) must be anchored at the bottom well below Manage ({:?})",
                settings.origin.y,
                manage.bottom()
            );
            assert_eq!(
                settings.origin.x, home.origin.x,
                "{label}: Settings x must match Home x"
            );
            assert_eq!(
                settings.size.width, home.size.width,
                "{label}: Settings width must match Home width"
            );
        };

        // 1. Expanded sidebar
        assert_layout(window, "expanded");

        // 2. Collapse sidebar -> Settings stays bottom-anchored & aligned
        window.click("sidebar-toggle-btn", cx);
        window.render_frame(cx);
        assert_layout(window, "collapsed");
    })
    .unwrap();
}

#[gpui::test]
fn settings_three_sections_and_appearance_persistence_and_live_theme(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let data_root = temp.path().join("WT-Wingman-Data");
    let paths = DataPaths::from_root(data_root.clone());
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        cx.new(|_| initial_store)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    let olive_argb = ACCENT_COLOR_PRESETS
        .iter()
        .find(|p| p.id == "olive_green")
        .expect("olive_green preset")
        .argb;

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-settings", cx);
        window.render_frame(cx);

        // 1. Verify exactly 3 consolidated sections exist
        assert!(window.try_find("settings-directories-section").is_some());
        assert!(window.try_find("settings-appearance-section").is_some());
        assert!(window.try_find("settings-general-section").is_some());
        assert!(window.try_find("settings-game-section").is_none());
        assert!(window.try_find("settings-library-section").is_none());
        assert!(window.try_find("settings-deploy-section").is_none());

        // 2. Switch Theme Mode -> Dark -> verify persistence + live Material theme update
        window.click("settings-theme-mode-tile", cx);
        window.render_frame(cx);
        window.click((ElementId::from("settings-theme-mode-tile"), "dark"), cx);
        window.render_frame(cx);
        assert_eq!(store.read(cx).theme_mode(), ThemeMode::Dark);
        assert_eq!(
            current_material_theme(window, cx).colors.appearance(),
            Appearance::Dark
        );

        // Switch Theme Mode -> Light -> verify live update
        window.click("settings-theme-mode-tile", cx);
        window.render_frame(cx);
        window.click((ElementId::from("settings-theme-mode-tile"), "light"), cx);
        window.render_frame(cx);
        assert_eq!(store.read(cx).theme_mode(), ThemeMode::Light);
        assert_eq!(
            current_material_theme(window, cx).colors.appearance(),
            Appearance::Light
        );

        // 3. Click Olive Green accent swatch -> verify persistence + live Primary color update
        let before_primary = current_material_theme(window, cx)
            .colors
            .color(ColorRole::Primary);
        window.click("settings-accent-olive_green", cx);
        window.render_frame(cx);
        assert_eq!(store.read(cx).theme_seed(), olive_argb);
        let after_primary = current_material_theme(window, cx)
            .colors
            .color(ColorRole::Primary);
        let expected_primary = build_theme_with(
            ThemeMode::Light,
            window.appearance(),
            olive_argb,
            UiDensity::Standard,
        )
        .colors
        .color(ColorRole::Primary);
        assert_ne!(before_primary, after_primary);
        assert_eq!(after_primary, expected_primary);

        // 4. Switch Interface Density -> Compact -> verify persistence + live Material density
        window.click("settings-ui-density-tile", cx);
        window.render_frame(cx);
        window.click((ElementId::from("settings-ui-density-tile"), "compact"), cx);
        window.render_frame(cx);
        assert_eq!(store.read(cx).ui_density(), UiDensity::Compact);
        assert_eq!(
            current_material_theme(window, cx).layout.density,
            Density::Compact
        );
    })
    .unwrap();

    // 5. Reopen a brand-new AppStore on disk and verify all 3 appearance settings persisted!
    let reopened = open_idle_store(DataPaths::from_root(data_root));
    assert_eq!(reopened.theme_mode(), ThemeMode::Light);
    assert_eq!(reopened.theme_seed(), olive_argb);
    assert_eq!(reopened.ui_density(), UiDensity::Compact);
}

#[gpui::test]
fn manage_hides_conflict_and_missing_texture_badges_and_home_audio_shows_size(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();

    // Skin referencing a missing texture file (`missing_wing.dds`)
    let skin_dir = temp.path().join("BrokenTexSkin");
    write_file(
        &skin_dir.join("j_35d.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"present.dds\"\n}\nreplace_tex{\n from:t=\"b*\"\n to:t=\"missing_wing.dds\"\n}\n",
    );
    write_file(&skin_dir.join("present.dds"), b"DDS_OK_PAYLOAD");

    // Two conflicting sound mods sharing `aircraft_gui.bank`
    let snd1_dir = temp.path().join("VoicePackOne");
    write_file(
        &snd1_dir.join("aircraft_gui.bank"),
        b"BANK_ONE_PAYLOAD_12345",
    );
    let snd2_dir = temp.path().join("VoicePackTwo");
    write_file(
        &snd2_dir.join("aircraft_gui.bank"),
        b"BANK_TWO_PAYLOAD_67890",
    );

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);

        let ps = entity
            .update(cx, |s, cx| s.create_playset("陆战测试方案", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));

        let core = entity.read(cx).core_handle();
        let enable_opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };

        let p_skin = sniff_on_core(&core, &skin_dir).unwrap();
        let _ = commit_import_on_core(&core, &p_skin, vec![], enable_opts.clone());

        let p_s1 = sniff_on_core(&core, &snd1_dir).unwrap();
        let _ = commit_import_on_core(&core, &p_s1, vec![], enable_opts.clone());

        let p_s2 = sniff_on_core(&core, &snd2_dir).unwrap();
        let (_, snap) = commit_import_on_core(&core, &p_s2, vec![], enable_opts);
        assert!(
            !snap.sounds.conflicts.is_empty(),
            "test setup expects real .bank conflict in backend snapshot"
        );
        assert!(
            snap.skins.items[0].has_missing_textures,
            "test setup expects real missing_textures in backend snapshot"
        );
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        entity
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        // 1. Home: Audio summary card shows byte size, NEVER red "N 冲突" / "conflicts"
        let sounds_bytes: u64 = store
            .read(cx)
            .snapshot()
            .sounds
            .items
            .iter()
            .map(|i| i.record.byte_size)
            .sum();
        let expected_size = format_bytes(sounds_bytes);
        let audio_meta = window.find("home-cat-sounds-meta");
        assert_eq!(
            audio_meta.value(),
            Some(expected_size.as_str()),
            "Home Audio summary card must render formatted byte size `{expected_size}`"
        );
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("冲突") && !txt.contains("conflicts"),
                    "Home must not render sound conflict badge/text; found `{txt}`"
                );
            }
        }

        // 2. Manage -> Skins: NO missing-texture warning badge
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("缺失") && !txt.contains("missing") && !txt.contains("缺图"),
                    "Skins card must not display missing-texture badge; found `{txt}`"
                );
            }
        }

        // 3. Manage -> Sounds: NO conflict banner and NO per-row conflict badge
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);
        assert!(window.try_find("sounds-conflict-banner").is_none());
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("冲突") && !txt.contains("Conflict"),
                    "Sounds page must not display conflict banner or badges; found `{txt}`"
                );
            }
        }
    })
    .unwrap();
}

#[gpui::test]
fn manage_grid_cards_have_uniform_fixed_height_and_loc_keeps_stable_order(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();

    // Two skins with very different metadata lengths
    let skin_short = temp.path().join("S1");
    write_file(
        &skin_short.join("j_35d.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
    );
    write_file(&skin_short.join("a.dds"), b"S1");

    let skin_long = temp
        .path()
        .join("SuperLongSkinName_With_Very_Many_Characters_2026_Edition");
    write_file(
        &skin_long.join("germ_pzkpfw_VI_ausf_h1_tiger_very_long_vehicle_id_variant.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
    );
    write_file(&skin_long.join("a.dds"), b"S2_LONG");

    // Two localization packs with very different metadata lengths
    let loc1_dir = temp.path().join("LocOne");
    write_file(
        &loc1_dir.join("localization.blk"),
        b"locTable{\r\n file:t=\"%lang/menu.csv\"\r\n file:t=\"%lang/L1/L1_menu.csv\"\r\n}\r\n",
    );
    write_file(
        &loc1_dir.join("L1/L1_menu.csv"),
        "<ID|readonly|noverify>;<Chinese>\r\nmainmenu/one;一\r\n".as_bytes(),
    );

    let loc2_dir = temp
        .path()
        .join("LocTwo_VeryLongLocalizationModTitle_2026_FullRelease");
    write_file(
        &loc2_dir.join("localization.blk"),
        b"locTable{\r\n file:t=\"%lang/menu.csv\"\r\n file:t=\"%lang/L2/L2_menu.csv\"\r\n file:t=\"%lang/L2/L2_units.csv\"\r\n}\r\n",
    );
    write_file(
        &loc2_dir.join("L2/L2_menu.csv"),
        "<ID|readonly|noverify>;<Chinese>\r\nmainmenu/two;二\r\nmainmenu/three;三\r\n".as_bytes(),
    );
    write_file(
        &loc2_dir.join("L2/L2_units.csv"),
        "<ID|readonly|noverify>;<Chinese>\r\nunits/tank;坦克\r\n".as_bytes(),
    );

    // Two hangars: one minimal, one with custom content + multiple files (extra badges)
    let hangar1_dir = temp.path().join("HangarMinimal");
    write_file(
        &hangar1_dir.join("minimal_hangar.blk"),
        b"cameraPlanes:p2=1,13000\n",
    );
    let hangar2_dir = temp
        .path()
        .join("HangarCustomWithManyExtraBadgesAndLongName");
    write_file(
        &hangar2_dir.join("island_custom_very_long_entry_filename.blk"),
        b"objectSphereDefaultScreenAspectRatio:r=1.77\nadditionalHangarCameraBias:r=0.13\n",
    );
    write_file(
        &hangar2_dir.join("content/pkg_local/levels/island.blk"),
        b"customLevelMap:t=\"levels\\island.jpg\"\n",
    );
    write_file(&hangar2_dir.join("content/pkg_local/levels/a.bin"), b"BIN1");
    write_file(&hangar2_dir.join("content/pkg_local/levels/b.bin"), b"BIN2");

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, s1_id, s2_id, l1_id, l2_id, h1_id, h2_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);

        let ps = entity
            .update(cx, |s, cx| s.create_playset("等高与文本顺序测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));

        let core = entity.read(cx).core_handle();
        let opts = CommitImportOptions {
            enable_in_active_playset: false,
            ..Default::default()
        };

        let import_one = |dir: &Path| {
            let plan = sniff_on_core(&core, dir).unwrap();
            let (rep, snap) = commit_import_on_core(&core, &plan, vec![], opts.clone());
            (rep.unwrap().import_report.imported[0].id().to_owned(), snap)
        };

        let (s1_id, _) = import_one(&skin_short);
        let (s2_id, _) = import_one(&skin_long);
        let (l1_id, _) = import_one(&loc1_dir);
        let (l2_id, _) = import_one(&loc2_dir);
        let (h1_id, _) = import_one(&hangar1_dir);
        let (h2_id, snap) = import_one(&hangar2_dir);
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));

        (entity, s1_id, s2_id, l1_id, l2_id, h1_id, h2_id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    let (left_id, left_before, right_id, right_before) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("sidebar-item-manage", cx);
            window.render_frame(cx);

            // 1. Skins: short vs long cards have 100% identical height
            let skin1_h = window
                .find(SharedString::from(format!("skin-card-{s1_id}")))
                .bounds()
                .size
                .height;
            let skin2_h = window
                .find(SharedString::from(format!("skin-card-{s2_id}")))
                .bounds()
                .size
                .height;
            assert_eq!(
                skin1_h, skin2_h,
                "Skin cards with different metadata lengths must have identical height"
            );

            // 2. Hangars: minimal vs multi-badge custom-content cards have identical height (matching Skins!)
            window.click((ElementId::from("manage-category-group"), "hangars"), cx);
            window.render_frame(cx);
            let hangar1_h = window
                .find(SharedString::from(format!("hangar-card-{h1_id}")))
                .bounds()
                .size
                .height;
            let hangar2_h = window
                .find(SharedString::from(format!("hangar-card-{h2_id}")))
                .bounds()
                .size
                .height;
            assert_eq!(
                hangar1_h, hangar2_h,
                "Hangar cards with different badge counts must have identical height"
            );
            assert_eq!(
                hangar1_h, skin1_h,
                "All grid card categories must share the exact same uniform fixed height"
            );

            // 3. Skins: toggling the visually 2nd skin card ON keeps its exact in-place slot (no
            //    jumping left/up), regardless of whether imports crossed a 1-second `imported_at`
            //    boundary under default `ImportedDesc` sort.
            window.click((ElementId::from("manage-category-group"), "skins"), cx);
            window.render_frame(cx);
            let s1_before = window
                .find(SharedString::from(format!("skin-card-{s1_id}")))
                .bounds();
            let s2_before = window
                .find(SharedString::from(format!("skin-card-{s2_id}")))
                .bounds();
            assert_ne!(
                s1_before.origin.x, s2_before.origin.x,
                "expected two skin cards to occupy distinct columns in row 0"
            );
            let (left_id, left_before, right_id, right_before) =
                if s2_before.origin.x > s1_before.origin.x {
                    (s1_id.clone(), s1_before, s2_id.clone(), s2_before)
                } else {
                    (s2_id.clone(), s2_before, s1_id.clone(), s1_before)
                };
            window.click(SharedString::from(format!("mod-switch-{right_id}")), cx);
            window.render_frame(cx);
            (left_id, left_before, right_id, right_before)
        })
        .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = store.read(cx).manage_snapshot().clone();
        assert_eq!(snap.skins.items[0].record.id, s1_id);
        assert_eq!(snap.skins.items[1].record.id, s2_id);
        let left_item = snap
            .skins
            .items
            .iter()
            .find(|i| i.record.id == left_id)
            .unwrap();
        let right_item = snap
            .skins
            .items
            .iter()
            .find(|i| i.record.id == right_id)
            .unwrap();
        assert!(!left_item.enabled);
        assert!(right_item.enabled);

        let left_after = window
            .find(SharedString::from(format!("skin-card-{left_id}")))
            .bounds();
        let right_after = window
            .find(SharedString::from(format!("skin-card-{right_id}")))
            .bounds();
        assert!(
            right_after.origin.x > left_after.origin.x,
            "toggling 2nd skin card ON must keep it in its exact in-place slot (not jump left/up ahead of 1st card)"
        );
        assert_eq!(
            (left_after.origin, right_after.origin),
            (left_before.origin, right_before.origin),
            "toggling 2nd skin card ON must not shift either card's grid coordinates"
        );

        // Switching to Localization renders direct CSV empty state (no legacy loc-card-* grid).
        window.click(
            (ElementId::from("manage-category-group"), "localization"),
            cx,
        );
        window.render_frame(cx);
        assert!(
            window
                .try_find(SharedString::from(format!("loc-card-{l1_id}")))
                .is_none(),
            "legacy loc pack cards must no longer render on Manage -> Localization"
        );
        assert!(
            window.try_find("loc-empty-no-game").is_some(),
            "expected direct CSV empty-no-game view when game_dir is unset"
        );
        let _ = l2_id;
    })
    .unwrap();
}

#[gpui::test]
fn manage_sounds_renders_compact_single_column_list_with_enabled_above_disabled(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();

    let snd1_dir = temp.path().join("SoundAlpha");
    write_file(&snd1_dir.join("aircraft_gui.bank"), b"SND1_GUI");
    let snd2_dir = temp.path().join("SoundBeta");
    write_file(&snd2_dir.join("_crew_dialogs_ground_zh.bank"), b"SND2_CREW");
    let snd3_dir = temp.path().join("SoundGammaDisabled");
    write_file(&snd3_dir.join("aircraft_engines.bank"), b"SND3_ENGINE");

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, snd1_id, snd2_id, snd3_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);

        let ps = entity
            .update(cx, |s, cx| s.create_playset("音效排序方案", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));

        let core = entity.read(cx).core_handle();
        let enable_opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };
        let disabled_opts = CommitImportOptions {
            enable_in_active_playset: false,
            ..Default::default()
        };

        let p1 = sniff_on_core(&core, &snd1_dir).unwrap();
        let (r1, _) = commit_import_on_core(&core, &p1, vec![], enable_opts.clone());
        let snd1_id = r1.unwrap().import_report.imported[0].id().to_owned();

        let p2 = sniff_on_core(&core, &snd2_dir).unwrap();
        let (r2, _) = commit_import_on_core(&core, &p2, vec![], enable_opts);
        let snd2_id = r2.unwrap().import_report.imported[0].id().to_owned();

        let p3 = sniff_on_core(&core, &snd3_dir).unwrap();
        let (r3, snap) = commit_import_on_core(&core, &p3, vec![], disabled_opts);
        let snd3_id = r3.unwrap().import_report.imported[0].id().to_owned();

        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, snd1_id, snd2_id, snd3_id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);

        let r1 = window
            .find(SharedString::from(format!("sound-row-{snd1_id}")))
            .bounds();
        let r2 = window
            .find(SharedString::from(format!("sound-row-{snd2_id}")))
            .bounds();
        let r3 = window
            .find(SharedString::from(format!("sound-row-{snd3_id}")))
            .bounds();

        // 1. Single-column vertical list: identical X, full equal width, strictly stacked Y
        assert_eq!(r1.origin.x, r2.origin.x);
        assert_eq!(r2.origin.x, r3.origin.x);
        assert_eq!(r1.size.width, r2.size.width);
        assert_eq!(r2.size.width, r3.size.width);
        assert!(
            r1.origin.y < r2.origin.y && r2.origin.y < r3.origin.y,
            "enabled rows ({:?}, {:?}) must stack above disabled row ({:?})",
            r1.origin.y,
            r2.origin.y,
            r3.origin.y
        );

        // 2. Compact uniform row height (`64px`) with NO 6-dot drag handle and NO `#1`/`#2` rank pills
        assert_eq!(r1.size.height, r2.size.height);
        assert_eq!(r2.size.height, r3.size.height);
        assert!(
            r1.size.height <= px(64.),
            "sound row must be compact (<= 64px), got {:?}",
            r1.size.height
        );
        for id in [&snd1_id, &snd2_id, &snd3_id] {
            assert!(
                window
                    .try_find(SharedString::from(format!("sound-drag-handle-{id}")))
                    .is_none(),
                "sound row must NOT render a 6-dot drag handle"
            );
            assert!(
                window
                    .try_find(SharedString::from(format!("sound-rank-{id}")))
                    .is_none(),
                "sound row must NOT render a #1/#2 priority number badge"
            );
        }
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    txt != "#1" && txt != "#2" && txt != "#3",
                    "Sounds list must communicate priority via order alone, not `{txt}`"
                );
            }
        }

        // 3. Dragging snd2 up over snd1 via GPUI pointer events:
        //    - While dragging (BEFORE mouse release): snd2 lifts into a 64px placeholder AND
        //      immediately moves into slot 0 above snd1 in real time, WITHOUT writing to store yet
        //      and WITHOUT triggering the external-file drop overlay!
        //    - On mouse release: commits the reorder ONCE!
        let from = r2.center();
        let to = r1.center();
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: from,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: from,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.render_frame(cx);

        for step in 1..=6 {
            let fraction = step as f32 / 6.0;
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(
                        from.x + (to.x - from.x) * fraction,
                        from.y + (to.y - from.y) * fraction,
                    ),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
            window.render_frame(cx);
        }

        // Mid-drag assertions (BEFORE releasing mouse!):
        // - Dragged card snd2 is lifted out of the list (replaced by its 64px dashed slot)
        // - Neighboring card snd1 IMMEDIATELY shifted down from slot 0 (r1.origin.y) into slot 1 (r2.origin.y)!
        // - Store/disk is NOT mutated yet during hover
        // - External-file drop overlay is NOT shown
        assert!(
            window
                .try_find(SharedString::from(format!("sound-row-{snd2_id}")))
                .is_none(),
            "dragged sound card must be lifted out of its row into a placeholder while dragging"
        );
        let snd1_shifted_bounds = window
            .find(SharedString::from(format!("sound-row-{snd1_id}")))
            .bounds();
        assert_eq!(
            snd1_shifted_bounds.origin.y, r2.origin.y,
            "live reorder must shift snd1 down from slot 0 ({:?}) to slot 1 ({:?}) BEFORE mouse release!",
            r1.origin.y, r2.origin.y
        );
        assert_eq!(
            store.read(cx).manage_snapshot().sounds.items[0].record.id,
            snd1_id,
            "store/disk must NOT be mutated while still hovering mid-drag"
        );
        assert!(
            window.try_find("wingman-external-drop-overlay").is_none(),
            "dragging an internal sound card must NEVER trigger the external-file drop overlay"
        );

        // Release mouse over slot 0 -> commits reorder once!
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: to,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = store.read(cx).manage_snapshot().clone();
        assert_eq!(
            snap.sounds.items[0].record.id, snd2_id,
            "dragging enabled snd2 onto enabled snd1 must reorder snd2 to top priority"
        );
        assert_eq!(snap.sounds.items[0].priority_index, Some(0));
        assert_eq!(snap.sounds.items[1].record.id, snd1_id);
        assert_eq!(snap.sounds.items[1].priority_index, Some(1));
        assert_eq!(snap.sounds.items[2].record.id, snd3_id);
        assert_eq!(snap.sounds.items[2].priority_index, None);

        // No stuck placeholder after drag finishes
        assert!(
            window
                .try_find(SharedString::from(format!("sound-placeholder-{snd2_id}")))
                .is_none(),
            "lifted placeholder must clear cleanly after drop"
        );

        // 4. Attempting to drag disabled snd3 onto enabled snd2 must do NOTHING!
        let r_top = window
            .find(SharedString::from(format!("sound-row-{snd2_id}")))
            .bounds();
        let r_disabled = window
            .find(SharedString::from(format!("sound-row-{snd3_id}")))
            .bounds();
        window.drag(r_disabled.center(), r_top.center(), cx);
        window.render_frame(cx);

        // 5. Attempting to drag enabled snd2 onto disabled snd3 must do NOTHING!
        window.drag(r_top.center(), r_disabled.center(), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = store.read(cx).manage_snapshot().clone();
        assert_eq!(snap.sounds.items[0].record.id, snd2_id);
        assert_eq!(snap.sounds.items[1].record.id, snd1_id);
        assert_eq!(snap.sounds.items[2].record.id, snd3_id);
        assert!(!snap.sounds.items[2].enabled);

        // 6. Right-side Switch control still toggles normally without starting a drag
        window.click(SharedString::from(format!("mod-switch-{snd2_id}")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = store.read(cx).manage_snapshot().clone();
        assert_eq!(
            snap.sounds.enabled_count, 1,
            "clicking Switch on a draggable sound row must still toggle normally"
        );
    })
    .unwrap();
}

#[test]
fn live_sound_reorder_helper_moves_enabled_only_and_rejects_disabled_zone() {
    let mut order = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];

    // Moving enabled item immediately shifts preview order
    assert!(apply_live_sound_reorder(&mut order, "c", 0));
    assert_eq!(order, vec!["c", "a", "b"]);

    // No-op when already in target slot
    assert!(!apply_live_sound_reorder(&mut order, "c", 0));
    assert_eq!(order, vec!["c", "a", "b"]);

    // Clamps target index to last enabled slot
    assert!(apply_live_sound_reorder(&mut order, "c", 99));
    assert_eq!(order, vec!["a", "b", "c"]);

    // Disabled ID (not in enabled preview order) is never moved
    assert!(!apply_live_sound_reorder(&mut order, "disabled_d", 0));
    assert_eq!(order, vec!["a", "b", "c"]);

    // Slot resolution maps Y coordinates accurately across enabled rows and rejects disabled zone
    let bounds = vec![
        Bounds::new(point(px(0.), px(100.)), size(px(600.), px(64.))),
        Bounds::new(point(px(0.), px(172.)), size(px(600.), px(64.))),
        Bounds::new(point(px(0.), px(244.)), size(px(600.), px(64.))),
    ];
    assert_eq!(resolve_sound_drag_slot(&bounds, px(80.), true), Some(0));
    assert_eq!(resolve_sound_drag_slot(&bounds, px(130.), true), Some(0));
    assert_eq!(resolve_sound_drag_slot(&bounds, px(200.), true), Some(1));
    assert_eq!(resolve_sound_drag_slot(&bounds, px(280.), true), Some(2));
    // Below last enabled row (bottom = 308) with disabled section present -> rejected (None)
    assert_eq!(resolve_sound_drag_slot(&bounds, px(340.), true), None);
    // Without disabled section -> clamps gently to last enabled slot
    assert_eq!(resolve_sound_drag_slot(&bounds, px(340.), false), Some(2));
}

#[test]
fn sound_reorder_slide_offsets_assign_exact_pitch_to_displaced_neighbors_only() {
    assert_eq!(SOUND_ROW_PITCH_PX, 72.0);

    // Dragging item "a" downward from slot 0 -> slot 2 displaces "b" (1->0) and "c" (2->1) upward
    // by +1 row pitch (+72px start_dy -> slides to 0px), leaving untouched "d" and dragged "a" out.
    let old_order = vec![
        "a".to_owned(),
        "b".to_owned(),
        "c".to_owned(),
        "d".to_owned(),
    ];
    let mut new_order = old_order.clone();
    assert!(apply_live_sound_reorder(&mut new_order, "a", 2));
    assert_eq!(new_order, vec!["b", "c", "a", "d"]);

    let offsets_down = compute_sound_slide_offsets(&old_order, &new_order, "a");
    assert_eq!(offsets_down.get("b"), Some(&SOUND_ROW_PITCH_PX));
    assert_eq!(offsets_down.get("c"), Some(&SOUND_ROW_PITCH_PX));
    assert_eq!(offsets_down.get("d"), None);
    assert_eq!(offsets_down.get("a"), None);

    // Dragging item "c" upward from slot 2 -> slot 0 displaces "a" (0->1) and "b" (1->2) downward
    // by -1 row pitch (-72px start_dy -> slides down to 0px), leaving dragged "c" out.
    let before_up = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
    let mut after_up = before_up.clone();
    assert!(apply_live_sound_reorder(&mut after_up, "c", 0));
    assert_eq!(after_up, vec!["c", "a", "b"]);

    let offsets_up = compute_sound_slide_offsets(&before_up, &after_up, "c");
    assert_eq!(offsets_up.get("a"), Some(&-SOUND_ROW_PITCH_PX));
    assert_eq!(offsets_up.get("b"), Some(&-SOUND_ROW_PITCH_PX));
    assert_eq!(offsets_up.get("c"), None);

    // Reverting preview back to original order (e.g. cursor moved into disabled section) glides
    // displaced non-dragged neighbors back cleanly too.
    let revert_offsets = compute_sound_slide_offsets(&new_order, &old_order, "a");
    assert_eq!(revert_offsets.get("b"), Some(&-SOUND_ROW_PITCH_PX));
    assert_eq!(revert_offsets.get("c"), Some(&-SOUND_ROW_PITCH_PX));
    assert_eq!(revert_offsets.get("d"), None);
    assert_eq!(revert_offsets.get("a"), None);
}

#[gpui::test]
fn manage_vanilla_mode_is_pure_read_only_without_guard_toast(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();

    let skin_dir = temp.path().join("VanillaReadOnlySkin");
    write_file(
        &skin_dir.join("j_35d.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
    );
    write_file(&skin_dir.join("a.dds"), b"SKIN_DATA");

    let snd_dir = temp.path().join("VanillaReadOnlySound");
    write_file(&snd_dir.join("aircraft_gui.bank"), b"SOUND_DATA");

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, skin_id, snd_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);

        // Stay in Vanilla (`manage_playset_id == None`) and import mods into the library
        assert_eq!(entity.read(cx).manage_playset_id(), None);
        let core = entity.read(cx).core_handle();
        let opts = CommitImportOptions {
            enable_in_active_playset: false,
            ..Default::default()
        };

        let p_skin = sniff_on_core(&core, &skin_dir).unwrap();
        let (r_skin, _) = commit_import_on_core(&core, &p_skin, vec![], opts.clone());
        let skin_id = r_skin.unwrap().import_report.imported[0].id().to_owned();

        let p_snd = sniff_on_core(&core, &snd_dir).unwrap();
        let (r_snd, snap) = commit_import_on_core(&core, &p_snd, vec![], opts);
        let snd_id = r_snd.unwrap().import_report.imported[0].id().to_owned();

        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, skin_id, snd_id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);

        assert_eq!(store.read(cx).manage_playset_id(), None);

        // 1. Skins in Vanilla: Switch & Delete are disabled; Reveal & Import remain enabled
        let skin_switch = window.find(SharedString::from(format!("mod-switch-{skin_id}")));
        let skin_del = window.find(SharedString::from(format!("mod-del-{skin_id}")));
        let skin_reveal = window.find(SharedString::from(format!("mod-reveal-{skin_id}")));
        let import_split = window.find("manage-import-split");

        assert_eq!(
            skin_switch.disabled(),
            Some(true),
            "Vanilla mode must disable mod Switch toggles"
        );
        assert_eq!(
            skin_del.disabled(),
            Some(true),
            "Vanilla mode must disable mod Delete buttons"
        );
        assert_ne!(
            skin_reveal.disabled(),
            Some(true),
            "Reveal in Explorer must remain enabled in Vanilla mode"
        );
        assert_ne!(
            import_split.disabled(),
            Some(true),
            "Import controls must remain available in Vanilla mode"
        );

        // Clicking disabled Switch & Delete must NOT show any snackbar toast, dialog, or state change
        window.click(SharedString::from(format!("mod-switch-{skin_id}")), cx);
        window.click(SharedString::from(format!("mod-del-{skin_id}")), cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(("snackbar", 1usize)).is_none(),
            "clicking a disabled Switch in Vanilla mode must NOT trigger a guard snackbar toast"
        );
        assert!(
            window.try_find("delete-mod-dialog").is_none(),
            "clicking a disabled Delete button in Vanilla mode must NOT open delete dialog"
        );
        assert_eq!(store.read(cx).manage_snapshot().skins.enabled_count, 0);

        // 2. Sounds in Vanilla: Switch & Delete are disabled; Reveal stays enabled; click produces no toast
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);

        assert_eq!(
            window
                .find(SharedString::from(format!("mod-switch-{snd_id}")))
                .disabled(),
            Some(true),
            "Vanilla mode must disable sound Switch toggles"
        );
        assert_eq!(
            window
                .find(SharedString::from(format!("mod-del-{snd_id}")))
                .disabled(),
            Some(true),
            "Vanilla mode must disable sound Delete buttons"
        );
        assert_ne!(
            window
                .find(SharedString::from(format!("mod-reveal-{snd_id}")))
                .disabled(),
            Some(true),
            "Reveal in Explorer must remain enabled for sounds in Vanilla mode"
        );

        window.click(SharedString::from(format!("mod-switch-{snd_id}")), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find(("snackbar", 1usize)).is_none(),
            "clicking a disabled sound Switch in Vanilla mode must NOT trigger a toast"
        );
        assert_eq!(store.read(cx).manage_snapshot().sounds.enabled_count, 0);
    })
    .unwrap();
}

#[gpui::test]
fn manage_and_home_cards_declutter_sights_loc_hangars_and_missions(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();

    // 1a. Universal Sight (all_tanks)
    let sight_dir = temp.path().join("UniversalSight");
    write_file(
        &sight_dir.join("all_tanks/clean_reticle.blk"),
        b"crosshairHorVertSize:p2=3,2\nrangefinderProgressBarColor1:c=0,255,0,64\nmatchExpClass{\n  exp_tank:b=yes\n}\n",
    );

    // 1b. Two-vehicle Sight (1..=2 vehicles)
    let twin_sight_dir = temp.path().join("TwinVehicleSight");
    for (veh, file) in [("ussr_t_80bvm", "t1.blk"), ("ussr_t_90m", "t2.blk")] {
        write_file(
            &twin_sight_dir.join(format!("UserSights/{veh}/{file}")),
            b"crosshairHorVertSize:p2=3,2\nrangefinderProgressBarColor1:c=0,255,0,64\n",
        );
    }

    // 1c. Multi-vehicle, multi-.blk Sight (>2 vehicles, >1 .blk)
    let multi_sight_dir = temp.path().join("MultiVehicleSight");
    for (veh, file) in [
        ("ussr_t_80bvm", "s1.blk"),
        ("ussr_t_90m", "s2.blk"),
        ("ussr_t_72b3", "s3.blk"),
    ] {
        write_file(
            &multi_sight_dir.join(format!("UserSights/{veh}/{file}")),
            b"crosshairHorVertSize:p2=3,2\nrangefinderProgressBarColor1:c=0,255,0,64\n",
        );
    }

    // 1d. Sound mod with multiple .bank files
    let sound_dir = temp.path().join("CleanSoundPack");
    write_file(&sound_dir.join("aircraft_gui.bank"), b"BANK_GUI_BYTES");
    write_file(&sound_dir.join("aircraft_engines.bank"), b"BANK_ENG_BYTES");

    // 2. Localization pack with CSVs and entries
    let loc_dir = temp.path().join("CleanLocPack");
    write_file(
        &loc_dir.join("localization.blk"),
        b"locTable{\r\n file:t=\"%lang/menu.csv\"\r\n file:t=\"%lang/CL/CL_menu.csv\"\r\n}\r\n",
    );
    write_file(
        &loc_dir.join("CL/CL_menu.csv"),
        "<ID|readonly|noverify>;<Chinese>\r\nmainmenu/one;一\r\nmainmenu/two;二\r\n".as_bytes(),
    );

    // 3. Hangar with multiple files & custom content
    let hangar_dir = temp.path().join("CleanHangar");
    write_file(
        &hangar_dir.join("clean_island.blk"),
        b"objectSphereDefaultScreenAspectRatio:r=1.77\nadditionalHangarCameraBias:r=0.13\n",
    );
    write_file(
        &hangar_dir.join("content/pkg_local/levels/island.blk"),
        b"customLevelMap:t=\"levels\\island.jpg\"\n",
    );
    write_file(
        &hangar_dir.join("content/pkg_local/levels/island.bin"),
        b"BIN_PAYLOAD",
    );

    // 4. Mission with multiple .blk files and bundled usr_*.csv localization
    let mission_dir = temp.path().join("CleanMission");
    write_file(
        &mission_dir.join("UserMissions/clean_test.blk"),
        b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
    );
    write_file(
        &mission_dir.join("UserMissions/clean_test_2.blk"),
        b"selected_tag:t=\"\"\nmission_settings{\n  mission{\n    type:t=\"singleMission\"\n  }\n}\n",
    );
    write_file(
        &mission_dir.join("UserMissions/usr_clean.csv"),
        b"\"<ID|readonly|noverify>\";\"<English>\"\r\n\"missions/clean\";\"Clean Mission\"\r\n",
    );

    let wt_root = temp.path().join("SimulatedWT");
    write_file(
        &wt_root.join("config.blk"),
        b"debug{\n  testLocalization:b=yes\n}\n",
    );
    write_file(
        &wt_root.join("lang/localization.blk"),
        b"locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n}\r\n",
    );
    write_file(
        &wt_root.join("lang/menu.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\"mainmenu/one\";\"One\";\"原一\"\r\n"
            .as_bytes(),
    );

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);

        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_root.join("UserSights")), cx);
                s.set_game_dir(wt_root.clone(), cx)
            })
            .unwrap();

        let ps = entity
            .update(cx, |s, cx| s.create_playset("界面精简测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));

        let core = entity.read(cx).core_handle();
        let opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };

        for dir in [
            &sight_dir,
            &twin_sight_dir,
            &multi_sight_dir,
            &sound_dir,
            &loc_dir,
            &hangar_dir,
            &mission_dir,
        ] {
            let plan = sniff_on_core(&core, dir).unwrap();
            let (_, snap) = commit_import_on_core(&core, &plan, vec![], opts.clone());
            entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        }

        // Apply one real workspace edit so Home Localization summary reflects real file count.
        {
            let mut guard = core.lock().unwrap();
            guard
                .set_loc_entry(
                    &ps.id,
                    "menu.csv",
                    "mainmenu/one",
                    "Chinese",
                    "改一".to_string(),
                    "手动编辑",
                )
                .unwrap();
            let snap = guard.snapshot();
            entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        }
        entity
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        // 1. Home Localization summary card shows modified file count in meta slot
        let loc_meta = window.find("home-cat-loc-meta");
        assert!(
            matches!(loc_meta.value(), Some("1 文件" | "1 files")),
            "Home Localization summary card must display modified file count, got {:?}",
            loc_meta.value()
        );

        // 2a. Manage -> Sounds: NO `.bank` file count (`N .bank`) and NO domain tags
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);
        let sound_id = store.read(cx).manage_snapshot().sounds.items[0]
            .record
            .id
            .clone();
        assert!(
            window
                .try_find(SharedString::from(format!("sound-row-{sound_id}")))
                .is_some(),
            "expected sound row to render"
        );
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains(" .bank")
                        && !txt.contains("界面音效")
                        && !txt.contains("引擎音效")
                        && !txt.contains("车组语音")
                        && txt != "UI"
                        && txt != "Engines"
                        && txt != "Crew",
                    "Sounds row must not display `.bank` count or domain tags; found `{txt}`"
                );
            }
        }

        // 2b. Manage -> Sights: NO scope badge at all (no `全载具` / `All vehicles`,
        // no 1..=2 vehicle IDs, no `N 载具` / `N vehicles`), and NO `.blk` count subtitle
        window.click((ElementId::from("manage-category-group"), "sights"), cx);
        window.render_frame(cx);
        let sight_items = store.read(cx).manage_snapshot().sights.items.clone();
        assert_eq!(sight_items.len(), 3, "expected 3 imported sight fixtures");
        for item in &sight_items {
            let sid = &item.record.id;
            assert!(
                window
                    .try_find(SharedString::from(format!("sight-card-{sid}")))
                    .is_some(),
                "expected sight card `{sid}` to render"
            );
            assert!(
                window
                    .try_find(SharedString::from(format!("sight-scope-{sid}")))
                    .is_none(),
                "Sight card `{sid}` must not render any scope/vehicle badge"
            );
            assert!(
                window
                    .try_find(SharedString::from(format!("sight-size-{sid}")))
                    .is_some(),
                "Sight card `{sid}` must keep byte size pill"
            );
            assert!(
                window
                    .try_find(SharedString::from(format!("sight-detail-btn-{sid}")))
                    .is_none(),
                "Sight card `{sid}` must not render legacy TUNE detail button"
            );
        }
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("(all_tanks)")
                        && !txt.contains(" .blk")
                        && !txt.contains(" 载具")
                        && !txt.contains(" vehicles"),
                    "Sights card must not display redundant `.blk`/vehicle count badges; found `{txt}`"
                );
            }
        }

        // Verify both locale files define clean labels without removed card keys
        let zh_raw = include_str!("../locales/zh-CN.yml");
        let en_raw = include_str!("../locales/en-US.yml");
        assert!(zh_raw.contains("sight_scope_all: \"全载具\""));
        assert!(en_raw.contains("sight_scope_all: \"All vehicles\""));
        for removed in [
            "entries_count:",
            "entries_badge:",
            "csv_count:",
            "has_loc:",
            "blk_count:",
            "banks_count:",
            "vehicles_count:",
            "all_tanks:",
            "domain:",
            "custom_assets:",
            "(all_tanks)",
        ] {
            assert!(
                !zh_raw.contains(removed) && !en_raw.contains(removed),
                "removed/clutter token `{removed}` must not appear in locale files"
            );
        }

        // 3. Manage -> Localization: renders direct CSV workspace instead of legacy pack cards
        window.click(
            (ElementId::from("manage-category-group"), "localization"),
            cx,
        );
        window.render_frame(cx);
        assert!(
            window.try_find("loc-scope-all").is_some(),
            "expected collapsible CSV file sidebar to render on Manage -> Localization"
        );
        assert!(
            window.try_find("loc-search-input").is_some(),
            "expected cross-file fuzzy search input to render"
        );

        // 4. Manage -> Hangars: NO file count (`N 文件` / `N files`) and NO custom-assets tag
        window.click((ElementId::from("manage-category-group"), "hangars"), cx);
        window.render_frame(cx);
        let hangar_id = store.read(cx).manage_snapshot().hangars.items[0]
            .record
            .id
            .clone();
        assert!(
            window
                .try_find(SharedString::from(format!("hangar-card-{hangar_id}")))
                .is_some(),
            "expected hangar card to render"
        );
        assert!(
            window
                .try_find(SharedString::from(format!("hangar-custom-{hangar_id}")))
                .is_none(),
            "Hangars card must not render custom-assets badge"
        );
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains(" 文件")
                        && !txt.contains(" files")
                        && !txt.contains("自定义地图")
                        && !txt.contains("Custom assets"),
                    "Hangars card must not display file count or custom-assets badge; found `{txt}`"
                );
            }
        }

        // 5. Manage -> Missions: NO `.blk` count subtitle and NO `含本地化` / `Localized` badge
        window.click((ElementId::from("manage-category-group"), "missions"), cx);
        window.render_frame(cx);
        let mission_id = store.read(cx).manage_snapshot().missions.items[0]
            .record
            .id
            .clone();
        assert!(
            window
                .try_find(SharedString::from(format!("mission-card-{mission_id}")))
                .is_some(),
            "expected mission card to render"
        );
        assert!(
            window
                .try_find(SharedString::from(format!("mission-detail-btn-{mission_id}")))
                .is_none(),
            "Mission card must not render legacy TUNE detail button"
        );
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("含本地化") && !txt.contains("Localized") && !txt.contains(" .blk"),
                    "Missions card must not display localization badge or `.blk` count; found `{txt}`"
                );
            }
        }
    })
    .unwrap();
}

#[gpui::test]
fn snackbar_anchors_bottom_right_without_shifting_sidebar_settings(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        cx.new(|_| initial_store)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        // Render initial frame so SnackbarHost measures its compact bottom-right container width
        window.render_frame(cx);
        window.render_frame(cx);

        let settings_before = window.find("sidebar-item-settings").bounds();
        let viewport = window.viewport_size();

        // Trigger a real Snackbar via Settings -> Accent swatch click
        window.click("sidebar-item-settings", cx);
        window.render_frame(cx);
        window.click("settings-accent-olive_green", cx);
        window.render_frame(cx);
        window.render_frame(cx);

        // 1. Sidebar Settings button Y coordinate must NOT shift at all (diff == 0px)!
        let settings_after = window.find("sidebar-item-settings").bounds();
        assert_eq!(
            settings_after.origin.y, settings_before.origin.y,
            "showing a Snackbar must NOT shift sidebar Settings vertically (before={:?}, after={:?})",
            settings_before.origin.y, settings_after.origin.y
        );
        assert_eq!(
            settings_after.size.height, settings_before.size.height,
            "showing a Snackbar must NOT resize sidebar Settings"
        );

        // 2. Visible Snackbar sits cleanly in the bottom-right quadrant of the window!
        let snackbar = window.find(("snackbar", 1usize)).bounds();
        assert!(
            snackbar.origin.x > viewport.width * 0.5,
            "Snackbar origin.x ({:?}) must be in the right half of viewport ({:?})",
            snackbar.origin.x,
            viewport.width
        );
        assert!(
            snackbar.origin.y > viewport.height * 0.5,
            "Snackbar origin.y ({:?}) must be in the bottom half of viewport ({:?})",
            snackbar.origin.y,
            viewport.height
        );
        assert!(
            viewport.width - snackbar.right() <= px(40.),
            "Snackbar right edge ({:?}) must be anchored near viewport right ({:?})",
            snackbar.right(),
            viewport.width
        );
        assert!(
            viewport.height - snackbar.bottom() <= px(40.),
            "Snackbar bottom edge ({:?}) must be anchored near viewport bottom ({:?})",
            snackbar.bottom(),
            viewport.height
        );
    })
    .unwrap();
}

#[gpui::test]
fn sight_detail_sheet_inspects_structured_pack_and_edits_bare_sight(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_root = temp.path().join("War Thunder");
    fs::create_dir_all(wt_root.join("UserSights")).unwrap();
    fs::write(wt_root.join("config.blk"), "sound{\n  enable_mod:b=no\n}\n").unwrap();
    fs::write(wt_root.join("aces.exe"), b"").unwrap();
    write_file(
        &wt_root.join("lang/units.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\
         \"ussr_t_80u_shop\";\"T-80U\";\"T-80U\"\r\n\
         \"germ_leopard_2a7v_shop\";\"Leopard 2A7V\";\"豹 2A7V\"\r\n\
         \"us_m4a3_75_shop\";\"M4A3 (75) W\";\"M4A3 (75) W\"\r\n"
            .as_bytes(),
    );
    let sights_root = wt_root.join("UserSights");

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    // Prepare 1 structured UserSights pack and 1 bare `.blk` sight lacking `matchExpClass`.
    let pack_dir = temp.path().join("PackSights");
    fs::create_dir_all(pack_dir.join("UserSights/ussr_t_80u")).unwrap();
    fs::create_dir_all(pack_dir.join("UserSights/germ_leopard_2a7v")).unwrap();
    fs::write(
        pack_dir.join("UserSights/ussr_t_80u/t80.blk"),
        "thousandth:t=\"ussr\"\nlineSizeMult:r=1.0\n",
    )
    .unwrap();
    fs::write(
        pack_dir.join("UserSights/germ_leopard_2a7v/leo.blk"),
        "thousandth:t=\"nato\"\nlineSizeMult:r=1.0\n",
    )
    .unwrap();

    let bare_blk = temp.path().join("bare_reticle.blk");
    fs::write(&bare_blk, "thousandth:t=\"real\"\nlineSizeMult:r=1.0\n").unwrap();

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        cx.new(|_| initial_store)
    });

    // Configure simulated game dir, create & activate playset, and import both sights.
    let (pack_id, bare_id) = store.update(cx, |s, cx| {
        s.set_game_dir(wt_root.clone(), cx).unwrap();
        s.set_user_sights_dir(Some(sights_root.clone()), cx);
        s.set_deploy_strategy(DeployStrategy::AlwaysCopy, cx)
            .unwrap();
        let ps = s.create_playset("Ground RB", cx).unwrap();
        s.switch_playset_sync(Some(ps.id), cx).unwrap();

        let core = s.core_handle();
        let plan_pack = sniff_on_core(&core, &pack_dir).unwrap();
        let (res_pack, snap1) = commit_import_on_core(
            &core,
            &plan_pack,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..CommitImportOptions::default()
            },
        );
        let pid = res_pack.unwrap().import_report.imported[0].id().to_string();
        s.apply_snapshot(snap1, cx);

        let plan_bare = sniff_on_core(&core, &bare_blk).unwrap();
        let (res_bare, snap2) = commit_import_on_core(
            &core,
            &plan_bare,
            vec![],
            CommitImportOptions {
                sight_scope_override: Some(SightScope::Vehicles(vec!["us_m4a3_75".into()])),
                auto_add_match_exp_class: false,
                enable_in_active_playset: true,
                ..CommitImportOptions::default()
            },
        );
        let bid = res_bare.unwrap().import_report.imported[0].id().to_string();
        s.apply_snapshot(snap2, cx);
        (pid, bid)
    });
    assert!(sights_root.join("us_m4a3_75/bare_reticle.blk").is_file());

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. Structured pack: search dropdown shows ONLY supported vehicles (translated names),
    //    clicking applies immediately, clicking capsule removes immediately!
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "sights"), cx);
        window.render_frame(cx);

        assert!(
            window
                .try_find(SharedString::from(format!("sight-detail-btn-{pack_id}")))
                .is_none(),
            "Sight card must not render legacy TUNE detail button"
        );
        window.click(SharedString::from(format!("sight-card-{pack_id}-body")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("wingman-sight-detail-sheet").is_some());
        assert!(window.try_find("sight-target-pill-all-supported").is_some());
        window.click("sight-detail-target-search", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.simulate_input(handle, "豹");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("sight-target-option-germ_leopard_2a7v")
                .is_some(),
            "dropdown should show supported vehicle `豹 2A7V`"
        );
        assert!(
            window.try_find("sight-target-option-us_m4a3_75").is_none(),
            "dropdown must NEVER list unsupported vehicles"
        );
        window.click("sight-target-option-germ_leopard_2a7v", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(sights_root.join("germ_leopard_2a7v/leo.blk").is_file());
    assert!(!sights_root.join("ussr_t_80u/t80.blk").exists());

    // Click applied capsule to un-apply it!
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("sight-target-pill-germ_leopard_2a7v")
                .is_some()
        );
        window.click("sight-target-pill-germ_leopard_2a7v", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!sights_root.join("germ_leopard_2a7v/leo.blk").exists());

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sight-detail-close", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 2. Bare sight: remove `us_m4a3_75` capsule, search & apply `全载具` -> deploys to `all_tanks/`
    //    AND auto-patches `matchExpClass`!
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(SharedString::from(format!("sight-card-{bare_id}-body")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("sight-target-pill-us_m4a3_75").is_some());
        window.click("sight-target-pill-us_m4a3_75", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!sights_root.join("us_m4a3_75/bare_reticle.blk").exists());

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sight-detail-target-search", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.simulate_input(handle, "全载具");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("sight-target-option-all_tanks").is_some());
        window.click("sight-target-option-all_tanks", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let deployed_all = sights_root.join("all_tanks/bare_reticle.blk");
    assert!(deployed_all.is_file());
    let content = fs::read_to_string(&deployed_all).unwrap();
    assert!(
        content.contains("matchExpClass") && content.contains("exp_tank:b=yes"),
        "expected applied all_tanks sight to auto-patch matchExpClass, got:\n{content}"
    );
}

fn synthetic_dxt5_header(width: u32, height: u32) -> Vec<u8> {
    let mut buf = vec![0u8; 128];
    buf[0..4].copy_from_slice(b"DDS ");
    buf[4..8].copy_from_slice(&124u32.to_le_bytes());
    buf[12..16].copy_from_slice(&height.to_le_bytes());
    buf[16..20].copy_from_slice(&width.to_le_bytes());
    buf[76..80].copy_from_slice(&32u32.to_le_bytes());
    buf[80..84].copy_from_slice(&0x4u32.to_le_bytes());
    buf[84..88].copy_from_slice(b"DXT5");
    buf
}

#[gpui::test]
fn manage_search_and_skin_detail_sheet_fix_extensions_and_rename(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.41.0.18"));
    write_file(
        &wt_dir.join("lang/units.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\"su_27_shop\";\"Su-27\";\"\u{200B}苏-27\"\r\n".as_bytes(),
    );

    let skin1_dir = temp.path().join("Su27_Azure");
    write_file(
        &skin1_dir.join("su_27.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"su_27_c*\"\n to:t=\"su_27_c.tga\"\n}\n",
    );
    write_file(
        &skin1_dir.join("su_27_c.dds"),
        &synthetic_dxt5_header(4096, 4096),
    );

    let skin2_dir = temp.path().join("F16_Demo");
    write_file(
        &skin2_dir.join("f_16a.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"f16*\"\n to:t=\"f16.dds\"\n}\n",
    );
    write_file(
        &skin2_dir.join("f16.dds"),
        &synthetic_dxt5_header(2048, 2048),
    );

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, skin1_id, skin2_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        entity
            .update(cx, |s, cx| {
                s.set_deploy_strategy(DeployStrategy::AlwaysCopy, cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("Air RB", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id), cx));

        let core = entity.read(cx).core_handle();
        let enable_opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };
        let (r1, _) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &skin1_dir).unwrap(),
            vec![],
            enable_opts.clone(),
        );
        let s1 = r1.unwrap().import_report.imported[0].id().to_owned();
        let (r2, snap) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &skin2_dir).unwrap(),
            vec![],
            enable_opts,
        );
        let s2 = r2.unwrap().import_report.imported[0].id().to_owned();
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, s1, s2)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. Live search by localized `units.csv` vehicle name (`苏-27`) filters to Su27_Azure only
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find(SharedString::from(format!("skin-card-{skin1_id}")))
                .is_some()
        );
        assert!(
            window
                .try_find(SharedString::from(format!("skin-card-{skin2_id}")))
                .is_some()
        );

        window.click("manage-search-input", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.simulate_input(handle, "苏-27");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(SharedString::from(format!("skin-card-{skin1_id}")))
                .is_some(),
            "localized units.csv query `苏-27` should match Su27_Azure"
        );
        assert!(
            window
                .try_find(SharedString::from(format!("skin-card-{skin2_id}")))
                .is_none(),
            "F16_Demo should be filtered out by `苏-27`"
        );

        // Open Skin Detail sheet for Su27_Azure by clicking the whole vertical card
        assert!(
            window
                .try_find(SharedString::from(format!("skin-detail-btn-{skin1_id}")))
                .is_none(),
            "Skin card must not render legacy TUNE detail button"
        );
        window.click(SharedString::from(format!("skin-card-{skin1_id}-body")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 2. Verify DDS mismatch banner + one-click fix + rename
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("wingman-skin-detail-sheet").is_some());
        assert!(window.try_find("skin-detail-mismatch-banner").is_some());
        assert_eq!(
            window.find("skin-detail-deploy-folder").value(),
            Some("UserSkins/Su27_Azure")
        );
        // Verify Skin card subtitle shows localized vehicle name (`苏-27`) and Skin Detail hides raw ID & file lists
        assert_eq!(
            window
                .find(SharedString::from(format!("skin-card-{skin1_id}-subtitle")))
                .value(),
            Some("苏-27")
        );
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    txt != "su_27" && !txt.contains("4096×4096"),
                    "Skin Detail must show translated vehicle names only and no DDS file list; found `{txt}`"
                );
            }
        }
        window.click("skin-detail-fix-ext", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("skin-detail-mismatch-banner").is_none(),
            "mismatch banner should vanish after lossless one-click fix"
        );
        let blk = fs::read_to_string(wt_dir.join("UserSkins/Su27_Azure/su_27.blk")).unwrap();
        assert!(blk.contains("to:t=\"su_27_c.dds\""));

        // Focus rename input and append Chinese + space remark -> leaves UserSkins/Su27_Azure untouched!
        window.click("skin-detail-rename-input", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.simulate_input(handle, " 蓝色侧卫");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("skin-detail-rename-save", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(wt_dir.join("UserSkins/Su27_Azure").is_dir());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("skin-detail-deploy-folder").value(),
            Some("UserSkins/Su27_Azure")
        );
        assert!(
            window
                .try_find("skin-detail-deploy-folder-non-ascii-banner")
                .is_none(),
            "ASCII deploy folder should not show non-ASCII warning"
        );

        // Open inline deploy folder editor and type non-ASCII -> warning banner appears
        window.click("skin-detail-deploy-folder-edit", cx);
        window.render_frame(cx);
        window.click("skin-detail-deploy-folder-input", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.simulate_input(handle, "_中文");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("skin-detail-deploy-folder-non-ascii-banner")
                .is_some(),
            "non-ASCII deploy folder draft should show compatibility warning banner"
        );
        // Cancel restores ASCII folder and hides warning
        window.click("skin-detail-deploy-folder-cancel", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("skin-detail-deploy-folder-non-ascii-banner")
                .is_none()
        );

        // Edit deploy folder to ASCII "_V2" and save -> moves UserSkins/Su27_Azure -> Su27_Azure_V2
        window.click("skin-detail-deploy-folder-edit", cx);
        window.render_frame(cx);
        window.click("skin-detail-deploy-folder-input", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.simulate_input(handle, "_V2");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("skin-detail-deploy-folder-save", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(wt_dir.join("UserSkins/Su27_Azure_V2").is_dir());
    assert!(!wt_dir.join("UserSkins/Su27_Azure").exists());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("skin-detail-deploy-folder").value(),
            Some("UserSkins/Su27_Azure_V2")
        );
    })
    .unwrap();
}

#[gpui::test]
fn sound_detail_sheet_per_bank_toggle_effective_map_and_staleness_verify(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.41.0.18"));

    let snd1_dir = temp.path().join("PackAlpha");
    write_file(&snd1_dir.join("aircraft_gui.bank"), b"ALPHA_BANK");
    let snd2_dir = temp.path().join("PackBeta");
    write_file(&snd2_dir.join("aircraft_gui.bank"), b"BETA_BANK_LONGER");
    let snd3_dir = temp.path().join("PackDisabled");
    write_file(&snd3_dir.join("aircraft_gui.bank"), b"DISABLED_BANK");

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, snd1_id, snd2_id, snd3_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("AudioMix", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id), cx));

        let core = entity.read(cx).core_handle();
        let opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };
        let (r1, _) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &snd1_dir).unwrap(),
            vec![],
            opts.clone(),
        );
        let id1 = r1.unwrap().import_report.imported[0].id().to_owned();
        let (r2, _) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &snd2_dir).unwrap(),
            vec![],
            opts,
        );
        let id2 = r2.unwrap().import_report.imported[0].id().to_owned();
        let (r3, snap) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &snd3_dir).unwrap(),
            vec![],
            CommitImportOptions {
                enable_in_active_playset: false,
                ..Default::default()
            },
        );
        let id3 = r3.unwrap().import_report.imported[0].id().to_owned();
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));

        // Bump WT major.minor version -> sound packs become stale!
        write_file(&wt_dir.join("content/pkg_main.ver"), b"2.43.0.10\n");
        entity.update(cx, |s, cx| s.refresh_environment(cx));

        (entity, id1, id2, id3)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);

        assert!(
            window.try_find("manage-sounds-stale-banner").is_some(),
            "stale sound banner should render when major.minor game version advances"
        );

        // Open Effective sound/mod Map sheet
        window.click("manage-sound-effective-map", cx);
        window.render_frame(cx);
        assert!(window.try_find("wingman-sound-effective-sheet").is_some());
        window.click("sound-effective-close", cx);
        window.render_frame(cx);

        // Open Sound Detail sheet for PackAlpha by clicking the row body
        assert!(
            window
                .try_find(SharedString::from(format!("sound-detail-btn-{snd1_id}")))
                .is_none(),
            "Sound row must not render legacy TUNE detail button"
        );
        window.click(SharedString::from(format!("sound-row-body-{snd1_id}")), cx);
        window.render_frame(cx);
        assert!(window.try_find("wingman-sound-detail-sheet").is_some());
        assert!(window.try_find("sound-detail-stale-banner").is_some());
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains(" 文件") && !txt.contains(" files"),
                    "sound detail sheet must omit file count pill; found `{txt}`"
                );
            }
        }

        // Mark compatible -> clears staleness for PackAlpha
        window.click("sound-detail-verify-btn", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("sound-detail-stale-banner").is_none(),
            "staleness banner should vanish after marking sound compatible"
        );

        // Toggle `aircraft_gui.bank` OFF on PackAlpha -> PackBeta wins it and conflict clears!
        window.click("sound-bank-switch-aircraft_gui.bank", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let sounds = &store.read(cx).manage_snapshot().sounds;
        assert!(
            sounds.conflicts.is_empty(),
            "disabling conflicting .bank on PackAlpha should resolve conflict"
        );
        assert_eq!(sounds.effective_banks.len(), 1);
        assert_eq!(sounds.effective_banks[0].winner_mod_id, snd2_id);

        // Close PackAlpha sheet and inspect DISABLED PackDisabled: must NEVER claim "被 ... 覆盖"!
        window.click("sound-detail-close", cx);
        window.render_frame(cx);
        window.click(SharedString::from(format!("sound-row-body-{snd3_id}")), cx);
        window.render_frame(cx);
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("覆盖") && !txt.contains("Overridden"),
                    "disabled sound mod must never claim to be overridden; found `{txt}`"
                );
            }
        }
    })
    .unwrap();
}

#[gpui::test]
fn hangar_mission_detail_sheet_overlaps_and_playset_clone_rename(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.41.0.18"));

    let hangar_dir = temp.path().join("OverlapHangar");
    write_file(
        &hangar_dir.join("my_hangar.blk"),
        b"hangarMission:t=\"my_hangar_m.blk\"\ncameraPlanes:p2=1,1000\n",
    );
    write_file(&hangar_dir.join("my_hangar_m.blk"), b"mission_settings{}\n");
    write_file(
        &hangar_dir.join("content/pkg_local/shared_asset.blk"),
        b"v:i=1\n",
    );

    let mission_dir = temp.path().join("OverlapMission");
    write_file(
        &mission_dir.join("UserMissions/test_drive.blk"),
        b"mission_settings{ mission{ name:t=\"td\" } }\n",
    );
    write_file(
        &mission_dir.join("content/pkg_local/shared_asset.blk"),
        b"v:i=2\n",
    );

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, hangar_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("BaseSet", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id), cx));

        let core = entity.read(cx).core_handle();
        let opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };
        let (rh, _) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &hangar_dir).unwrap(),
            vec![],
            opts.clone(),
        );
        let hid = rh.unwrap().import_report.imported[0].id().to_owned();
        let (_, snap) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &mission_dir).unwrap(),
            vec![],
            opts,
        );
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, hid)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. Open Hangar detail sheet -> verify overlap banner
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "hangars"), cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find(SharedString::from(format!("hangar-detail-btn-{hangar_id}")))
                .is_none(),
            "Hangar card must not render legacy TUNE detail button"
        );
        window.click(
            SharedString::from(format!("hangar-card-{hangar_id}-body")),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("wingman-resource-detail-sheet").is_some());
        assert!(
            window.try_find("resource-detail-overlap-banner").is_some(),
            "expected content/ overlap warning banner between enabled hangar and mission"
        );
        window.click("resource-detail-close", cx);
        window.render_frame(cx);

        // 2. Clone playset from Manage dropdown -> switches Manage to cloned copy!
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        assert!(window.try_find("manage-playset-menu-clone").is_some());
        assert!(window.try_find("manage-playset-menu-rename").is_some());
        window.click("manage-playset-menu-clone", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let ov = &store.read(cx).snapshot().overview;
        assert_eq!(ov.playsets.len(), 2);
        assert_eq!(store.read(cx).manage_playset_name(), Some("BaseSet (副本)"));

        // 3. Rename cloned playset via Rename Playset dialog
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click("manage-playset-menu-rename", cx);
        window.render_frame(cx);
        assert!(window.try_find("rename-playset-dialog").is_some());
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("rename-playset-name-field", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.simulate_input(handle, "2");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("confirm", cx);
        window.render_frame(cx);
        let renamed = store.read(cx).manage_playset_name().unwrap().to_owned();
        assert_ne!(renamed, "BaseSet (副本)");
        assert!(
            renamed.contains("BaseSet") && renamed.contains('2'),
            "expected renamed playset to include typed character, got `{renamed}`"
        );
    })
    .unwrap();
}

fn setup_simulated_loc_wt_dir(root: &Path) {
    write_file(
        &root.join("config.blk"),
        b"debug{\n  testLocalization:b=yes\n}\n",
    );
    write_file(
        &root.join("lang/localization.blk"),
        b"locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/units.csv\"\r\n}\r\n",
    );
    write_file(
        &root.join("lang/menu.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\"exp_reasons/kill\";\"Target Destroyed {player}\";\"目标已摧毁 {player}\"\r\n\"mainmenu/btnBattle\";\"To Battle!\";\"加入战斗\"\r\n"
            .as_bytes(),
    );
    write_file(
        &root.join("lang/units.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\r\n\"germ_pzkpfw_VI_ausf_h1_tiger_shop\";\"Tiger H1\";\"虎式 H1\"\r\n"
            .as_bytes(),
    );
}

#[gpui::test]
fn loc_csv_editor_sidebar_fuzzy_search_detail_sheet_raw_csv_and_reset(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_root = temp.path().join("WT");
    setup_simulated_loc_wt_dir(&wt_root);
    let orig_menu = fs::read_to_string(wt_root.join("lang/menu.csv")).unwrap();

    let paths = DataPaths::from_root(temp.path().join("Data"));
    let initial_store = open_idle_store(paths);

    let (store, ps_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_root.join("UserSights")), cx);
                s.set_game_dir(wt_root.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("文本编辑测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));
        (entity, ps.id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click(
            (ElementId::from("manage-category-group"), "localization"),
            cx,
        );
        window.render_frame(cx);

        // Sidebar scopes and file entries render
        assert!(window.try_find("loc-scope-all").is_some());
        assert!(window.try_find("loc-scope-modified").is_some());
        assert!(window.try_find("loc-scope-favorites").is_some());
        assert!(window.try_find("loc-scope-kill").is_none());
        assert!(window.try_find("loc-file-menu.csv").is_some());
        assert!(window.try_find("loc-file-units.csv").is_some());
        assert!(window.try_find("loc-cell-current-0").is_some());
        assert!(
            window.try_find("loc-det-btn-0").is_none(),
            "Detail SideSheet button must be removed"
        );
        assert!(
            window.try_find("loc-fav-btn-0").is_some(),
            "Favorite star button must replace the detail button"
        );

        // Toggle favorite on row 0, then verify Favorites smart view shows only that row
        window.click("loc-fav-btn-0", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("loc-scope-favorites", cx);
        window.render_frame(cx);
        assert!(window.try_find("loc-cell-current-0").is_some());
        assert!(window.try_find("loc-cell-current-1").is_none());

        // Switch to menu.csv and test Raw CSV view toggle
        window.click("loc-file-menu.csv", cx);
        window.render_frame(cx);
        window.click((ElementId::from("loc-mode-csv"), "activate"), cx);
        window.render_frame(cx);
        assert!(window.try_find("loc-cell-current-0").is_none());
        window.click((ElementId::from("loc-mode-table"), "activate"), cx);
        window.render_frame(cx);
        assert!(window.try_find("loc-cell-current-0").is_some());
    })
    .unwrap();

    // Perform an instant edit through core, verify single-row reset & global reset dialog appear
    cx.update(|cx| {
        let core = store.read(cx).core_handle();
        let snap = {
            let mut guard = core.lock().unwrap();
            guard
                .set_loc_entry(
                    &ps_id,
                    "menu.csv",
                    "exp_reasons/kill",
                    "Chinese",
                    "重创敌军 {player}".to_string(),
                    "手动编辑",
                )
                .unwrap();
            guard.snapshot()
        };
        store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
    });

    // Official menu.csv must remain untouched!
    assert_eq!(
        fs::read_to_string(wt_root.join("lang/menu.csv")).unwrap(),
        orig_menu,
        "official lang/menu.csv must never be mutated"
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("loc-scope-modified", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("loc-rev-btn-0").is_some(),
            "modified row must show single-row reset button"
        );
        // Open global reset confirmation dialog
        window.click("loc-reset-all-btn", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("loc-reset-all-dialog").is_some(),
            "clicking Reset All must open confirmation dialog"
        );
    })
    .unwrap();
}

#[gpui::test]
fn loc_pack_import_diff_review_and_apply_workspace(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_root = temp.path().join("WT");
    setup_simulated_loc_wt_dir(&wt_root);

    // Build a community localization pack with 1 conflict + 1 clean override
    let pack_dir = temp.path().join("CommunityKillPack");
    write_file(
        &pack_dir.join("localization.blk"),
        b"locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/pack/pack_menu.csv\"\r\n}\r\n",
    );
    write_file(
        &pack_dir.join("pack/pack_menu.csv"),
        "\"<ID|readonly|noverify>\";\"<Chinese>\"\r\n\"exp_reasons/kill\";\"社区击毁 {player}\"\r\n\"mainmenu/btnBattle\";\"立即出击\"\r\n"
            .as_bytes(),
    );

    let paths = DataPaths::from_root(temp.path().join("Data"));
    let initial_store = open_idle_store(paths.clone());

    let (store, ps_id, preview) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_root.join("UserSights")), cx);
                s.set_game_dir(wt_root.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("差异审阅测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));

        let core = entity.read(cx).core_handle();
        let (preview, snap) = {
            let mut guard = core.lock().unwrap();
            // Create a manual edit on exp_reasons/kill so importing the pack produces a Conflict
            guard
                .set_loc_entry(
                    &ps.id,
                    "menu.csv",
                    "exp_reasons/kill",
                    "Chinese",
                    "我的手动击杀 {player}".to_string(),
                    "手动编辑",
                )
                .unwrap();
            let preview = guard
                .preview_loc_pack_diff(Some(&ps.id), &pack_dir, None, Some("Chinese"), false)
                .unwrap();
            (preview, guard.snapshot())
        };
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, ps.id, preview)
    });

    assert_eq!(preview.plan.conflict_count, 1);
    assert_eq!(preview.plan.clean_count, 1);

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // Drop the pack onto the window's external drop flow via core + LocalizationView diff API
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click(
            (ElementId::from("manage-category-group"), "localization"),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();

    // Verify applying selected diff items updates workspace & deploys clean CSV without metadata
    let ws_file = paths.loc_workspace_file(&ps_id);
    cx.update(|cx| {
        let core = store.read(cx).core_handle();
        let snap = {
            let mut guard = core.lock().unwrap();
            let items: Vec<wingman_core::LocDiffApplyItem> = preview
                .plan
                .entries
                .iter()
                .map(|e| wingman_core::LocDiffApplyItem {
                    target_csv: e.target_csv.clone(),
                    key: e.key.clone(),
                    language: e.language.clone(),
                    value: e.incoming_value.clone(),
                    base_value: e.base_value.clone(),
                })
                .collect();
            guard
                .apply_loc_pack_diff(
                    &ps_id,
                    &preview.plan.pack_name,
                    preview.plan.paradigm,
                    &items,
                )
                .unwrap();
            guard.snapshot()
        };
        store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
    });

    assert!(
        ws_file.exists(),
        "workspace JSON must exist at <data_root>/loc_workspaces/"
    );
    assert!(
        !paths.loc_overlays_dir().exists()
            && !paths.loc_base_dir().exists()
            && !paths.legacy_loc_workspaces_dir().exists(),
        "library/ must not contain any legacy custom localization subdirectories"
    );
    let wt_wingman_dir = wt_root.join("lang/wt_wingman");
    let mut deployed_csvs = Vec::new();
    for entry in fs::read_dir(&wt_wingman_dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            for sub in fs::read_dir(&p).unwrap() {
                let sp = sub.unwrap().path();
                if sp.extension().and_then(|e| e.to_str()) == Some("csv") {
                    deployed_csvs.push(sp);
                }
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some("csv") {
            deployed_csvs.push(p);
        }
    }
    assert!(
        !deployed_csvs.is_empty(),
        "compiled pure CSV must be deployed under lang/wt_wingman/"
    );
    let combined_raw: String = deployed_csvs
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(combined_raw.contains("社区击毁 {player}"));
    assert!(combined_raw.contains("立即出击"));
    assert!(
        !combined_raw.contains("source") && !combined_raw.contains("CommunityKillPack"),
        "compiled game CSV must never contain private origin source metadata"
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("loc-sources-trigger").is_some(),
            "Sources menu trigger must be visible with active origin batches"
        );
    })
    .unwrap();
}

#[gpui::test]
fn loc_diff_review_ui_renders_conflicts_bulk_actions_and_applies_via_button(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_root = temp.path().join("WT");
    setup_simulated_loc_wt_dir(&wt_root);

    let pack_dir = temp.path().join("DiffUiPack");
    write_file(
        &pack_dir.join("localization.blk"),
        b"locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n  file:t=\"%lang/dp/dp_menu.csv\"\r\n}\r\n",
    );
    write_file(
        &pack_dir.join("dp/dp_menu.csv"),
        "\"<ID|readonly|noverify>\";\"<Chinese>\"\r\n\"exp_reasons/kill\";\"新包击毁 {player}\"\r\n\"mainmenu/btnBattle\";\"立即开战\"\r\n"
            .as_bytes(),
    );

    let paths = DataPaths::from_root(temp.path().join("Data"));
    let initial_store = open_idle_store(paths);

    let (store, preview) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        wingman_editor::init(cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_root.join("UserSights")), cx);
                s.set_game_dir(wt_root.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("Diff按钮测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));

        let core = entity.read(cx).core_handle();
        let (preview, snap) = {
            let mut guard = core.lock().unwrap();
            guard
                .set_loc_entry(
                    &ps.id,
                    "menu.csv",
                    "exp_reasons/kill",
                    "Chinese",
                    "旧手动击杀 {player}".to_string(),
                    "手动编辑",
                )
                .unwrap();
            let preview = guard
                .preview_loc_pack_diff(Some(&ps.id), &pack_dir, None, Some("Chinese"), false)
                .unwrap();
            (preview, guard.snapshot())
        };
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, preview)
    });

    let store_for_window = store.clone();
    let preview_for_window = preview.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        let callbacks = wingman_app::features::localization::LocalizationCallbacks {
            on_import_files: std::rc::Rc::new(|_, _| {}),
            on_import_folder: std::rc::Rc::new(|_, _| {}),
            on_adopt_loc: std::rc::Rc::new(|_, _| {}),
            on_toast: std::rc::Rc::new(|_, _, _| {}),
        };
        let view = cx.new(|cx| {
            wingman_app::features::localization::LocalizationView::new(
                store_for_window,
                callbacks,
                window,
                cx,
            )
        });
        view.update(cx, |v, cx| {
            v.open_diff_preview(preview_for_window, window, cx);
        });
        view
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let _ = window.find((ElementId::from("loc-diff-tab-conflicts"), "activate"));
        let _ = window.find((ElementId::from("loc-diff-tab-clean"), "activate"));
        let _ = window.find("loc-diff-use-all");

        // Select incoming for all conflicts and click Apply
        window.click("loc-diff-use-all", cx);
        window.render_frame(cx);
        window.click("loc-diff-apply-btn", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("loc-diff-apply-btn").is_none(),
            "Diff Review must close after applying changes"
        );
        assert!(
            window.try_find("loc-scope-all").is_some(),
            "Workspace must return to CSV table after applying diff"
        );
        let snap = store.read(cx).snapshot().clone();
        assert_eq!(snap.overview.loc_modified_entries, 2);
        assert_eq!(snap.overview.loc_modified_files, 1);
    })
    .unwrap();
}

#[gpui::test]
fn manage_localization_top_bar_and_container_align_with_other_tabs(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_root = temp.path().join("WT");
    setup_simulated_loc_wt_dir(&wt_root);

    let paths = DataPaths::from_root(temp.path().join("Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        wingman_editor::init(cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_root.join("UserSights")), cx);
                s.set_game_dir(wt_root.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("布局对齐测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id.clone()), cx));
        entity
    });

    // Use a wide window (> 1120px + sidebar) so max_w(1120px) + mx_auto actively centers content.
    let wide_options = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1600.), px(900.)),
        ))),
        ..Default::default()
    };
    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(wide_options, move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);

        let skins_tab_on_skins = window
            .find((ElementId::from("manage-category-group"), "skins"))
            .bounds();
        let playset_on_skins = window.find("manage-playset-menu-trigger").bounds();
        let skins_filter_left = window.find("filter-all").bounds().origin.x;
        let skins_import_bounds = window.find("manage-import-split").bounds();

        // Switch to Localization tab
        window.click(
            (ElementId::from("manage-category-group"), "localization"),
            cx,
        );
        window.render_frame(cx);

        let skins_tab_on_loc = window
            .find((ElementId::from("manage-category-group"), "skins"))
            .bounds();
        let playset_on_loc = window.find("manage-playset-menu-trigger").bounds();

        assert_eq!(
            skins_tab_on_skins, skins_tab_on_loc,
            "Manage category switcher must stay at the exact same position on Localization tab"
        );
        assert_eq!(
            playset_on_skins, playset_on_loc,
            "Manage playset menu must stay at the exact same position on Localization tab"
        );

        // Verify the Localization workspace container is constrained to the exact same 1120px column
        // as the other Manage tabs (both left edge and right edge align flush).
        let loc_scope_bounds = window.find("loc-scope-all").bounds();
        let loc_import_bounds = window.find("loc-import-split").bounds();
        // `loc-scope-all` sits inside the sidebar's `p(px(8.))`, whose outer edge aligns with `filter-all`.
        assert_eq!(
            loc_scope_bounds.origin.x,
            skins_filter_left + px(8.),
            "Localization workspace left edge must align flush with Skins content left edge"
        );
        assert_eq!(
            loc_import_bounds.right(),
            skins_import_bounds.right(),
            "Localization workspace right edge must align flush with Skins content right edge"
        );
        assert_eq!(
            loc_import_bounds.right(),
            playset_on_loc.right(),
            "Localization workspace right edge must align flush with Manage top bar right edge"
        );
    })
    .unwrap();
}

#[gpui::test]
fn home_settings_and_manage_pages_scroll_vertically_on_wheel(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("WT");
    setup_mock_wt_dir(&wt_dir, Some("2.63.0.21"));

    // Create 10 real skins (5 grid rows × 136px > 520px window height) so Manage overflows cleanly.
    let mut skin_dirs = Vec::new();
    for i in 0..10 {
        let dir = temp.path().join(format!("Skin_Scroll_{i:02}"));
        write_file(
            &dir.join(format!("plane_{i:02}.blk")),
            format!(
                "name:t=\"user\"\nreplace_tex{{\n from:t=\"p{i:02}*\"\n to:t=\"p{i:02}.dds\"\n}}\n"
            )
            .as_bytes(),
        );
        write_file(
            &dir.join(format!("p{i:02}.dds")),
            &synthetic_dxt5_header(512, 512),
        );
        skin_dirs.push(dir);
    }

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, top_skin_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        wingman_editor::init(cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        entity
            .update(cx, |s, cx| {
                s.set_deploy_strategy(DeployStrategy::AlwaysCopy, cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("滚动测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id), cx));

        let core = entity.read(cx).core_handle();
        let enable_opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };
        let mut last_snap = None;
        for dir in &skin_dirs {
            let (res, snap) = commit_import_on_core(
                &core,
                &sniff_on_core(&core, dir).unwrap(),
                vec![],
                enable_opts.clone(),
            );
            res.unwrap();
            last_snap = Some(snap);
        }
        let snap = last_snap.expect("expected 10 imported skins");
        // Default Manage sort is `SortOrder::ImportedDesc` (`imported_at DESC`, then lowercase
        // display_name ASC). Derive the top-row card ID from actual timestamps so crossing a
        // 1-second wall-clock boundary mid-loop never virtualizes the queried card out of row 0.
        let top_skin_id = snap
            .skins
            .items
            .iter()
            .min_by(|a, b| {
                b.record
                    .imported_at
                    .cmp(&a.record.imported_at)
                    .then_with(|| {
                        a.record
                            .display_name
                            .to_lowercase()
                            .cmp(&b.record.display_name.to_lowercase())
                    })
            })
            .expect("expected imported skin items")
            .record
            .id
            .clone();
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, top_skin_id)
    });

    // Use a short window (1000x520) so Home, Settings, and Manage all overflow vertically.
    let short_options = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1000.), px(520.)),
        ))),
        ..Default::default()
    };
    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(short_options, move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.activate_window();
        window.render_frame(cx);

        // 1. Home page scrolls on mouse wheel when viewport is shorter than dashboard content.
        let hero_before = window.find("home-hero-card").bounds();
        window.dispatch_event(
            ScrollEvent {
                position: point(px(600.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                touch_phase: TouchPhase::Moved,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        let hero_after = window.find("home-hero-card").bounds();
        assert!(
            hero_after.origin.y < hero_before.origin.y,
            "Home page must scroll vertically on wheel: before={:?}, after={:?}",
            hero_before.origin.y,
            hero_after.origin.y
        );

        // 2. Settings page scrolls on mouse wheel when viewport is shorter than settings sections.
        window.click("sidebar-item-settings", cx);
        window.render_frame(cx);
        let game_row_before = window.find("settings-game-dir-row").bounds();
        window.dispatch_event(
            ScrollEvent {
                position: point(px(600.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                touch_phase: TouchPhase::Moved,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        let game_row_after = window.find("settings-game-dir-row").bounds();
        assert!(
            game_row_after.origin.y < game_row_before.origin.y,
            "Settings page must scroll vertically on wheel: before={:?}, after={:?}",
            game_row_before.origin.y,
            game_row_after.origin.y
        );

        // 3. Manage (Skins / non-Localization tabs) scrolls on mouse wheel and constrains its viewport.
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        let top_card_id = SharedString::from(format!("skin-card-{top_skin_id}"));
        let card_before = window.find(top_card_id.clone()).bounds();
        window.dispatch_event(
            ScrollEvent {
                position: point(px(600.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
                touch_phase: TouchPhase::Moved,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        let card_after = window.find(top_card_id.clone()).bounds();
        assert!(
            card_after.origin.y < card_before.origin.y - px(50.),
            "Manage Skins page must scroll vertically on wheel: before={:?}, after={:?}",
            card_before.origin.y,
            card_after.origin.y
        );

        // Switching category resets scroll offset back to the top.
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "skins"), cx);
        window.render_frame(cx);
        let card_reset = window.find(top_card_id).bounds();
        assert_eq!(
            card_reset.origin.y, card_before.origin.y,
            "Switching Manage category must reset scroll offset back to top"
        );
    })
    .unwrap();
}

#[gpui::test]
fn plan_a_expressive_ui_refresh_toolbar_alignment_audio_buttons_and_volume_pill(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.63.0.21"));

    // Prepare 2 conflicting sound packs and 1 real UserSight `.blk` with drawLines & drawCircles.
    let snd1_dir = temp.path().join("snd_pack_a");
    fs::create_dir_all(&snd1_dir).unwrap();
    fs::write(snd1_dir.join("tanks_effects.bank"), b"RIFF_A_1234").unwrap();
    let snd2_dir = temp.path().join("snd_pack_b");
    fs::create_dir_all(&snd2_dir).unwrap();
    fs::write(snd2_dir.join("tanks_effects.bank"), b"RIFF_B_5678").unwrap();

    let sight_dir = temp.path().join("sight_sosna");
    fs::create_dir_all(&sight_dir).unwrap();
    fs::write(
        sight_dir.join("sosna_1g46.blk"),
        r#"
crosshairHorVertSize:p2=3, 2
thousandth:t="ussr"
crosshairColor:c=0, 0, 0, 255
crosshairLightColor:c=80, 230, 130, 255
drawCentralLineVert:b=yes
drawCentralLineHorz:b=yes
matchExpClass {
  exp_tank:b=yes
}
crosshair_distances {
  distance:p3=400, 4, 0.02
  distance:p3=800, 8, 0.02
}
crosshair_hor_ranges {
  range:p2=-16, 16
  range:p2=16, 16
}
drawLines {
  line { line:p4=-8, 0, 0, 6; thousandth:b=yes }
  line { line:p4=0, 6, 8, 0; thousandth:b=yes }
}
drawCircles {
  circle { pos:p2=0, 0; diameter:r=10; size:r=1.5; thousandth:b=yes }
}
"#,
    )
    .unwrap();

    fs::create_dir_all(wt_dir.join("lang")).unwrap();
    fs::write(
        wt_dir.join("lang").join("menu.csv"),
        "\"<ID|readonly|noverify>\";\"<English>\";\"<Chinese>\"\n\"ui/play\";\"Play\";\"开始游戏\"\n",
    )
    .unwrap();

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, snd1_id, snd2_id, sight_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("Plan A", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        let core = entity.read(cx).core_handle();

        for (src, name) in [
            (&snd1_dir, "Sound Pack A"),
            (&snd2_dir, "Sound Pack B"),
            (&sight_dir, "Sosna-U 1G46"),
        ] {
            let plan = sniff_on_core(&core, src).unwrap();
            let (res, snap) = commit_import_on_core(
                &core,
                &plan,
                vec![],
                CommitImportOptions {
                    display_name_override: Some(name.into()),
                    enable_in_active_playset: true,
                    target_playset_id: Some(ps.id.clone()),
                    ..Default::default()
                },
            );
            res.unwrap();
            entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        }

        let snap = entity.read(cx).snapshot().clone();
        let snd1_id = snap
            .sounds
            .items
            .iter()
            .find(|i| i.record.display_name == "Sound Pack A")
            .unwrap()
            .record
            .id
            .clone();
        let snd2_id = snap
            .sounds
            .items
            .iter()
            .find(|i| i.record.display_name == "Sound Pack B")
            .unwrap()
            .record
            .id
            .clone();
        let sight_id = snap.sights.items[0].record.id.clone();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id), cx));
        (entity, snd1_id, snd2_id, sight_id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. Home: Audio conflict warning dot + running status bar/dot when game runs
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("home-cat-sounds-warn-dot").is_some(),
            "Home Audio card must display conflict dot when conflicting .bank files are active"
        );
        assert!(
            window.try_find("home-hero-running-bar").is_none(),
            "Idle Home Hero must not render running status accent bar"
        );

        // Settings: Library row omits redundant same/cross-volume status pill
        window.click("sidebar-item-settings", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("settings-backup-volume-pill").is_none(),
            "Settings Library row must not render same/cross-volume status pill"
        );

        // Manage -> Audio: conflict dot + WCAG 2.2 AA Move Up button reorders snd2 above snd1
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);

        assert!(
            window
                .try_find(SharedString::from(format!("sound-conflict-dot-{snd1_id}")))
                .is_some(),
            "Conflicting enabled sound row must display calm conflict indicator dot"
        );
        let move_up_id = SharedString::from(format!("sound-move-up-{snd2_id}"));
        assert!(
            window.try_find(move_up_id.clone()).is_some(),
            "Unlocked enabled sound row must provide accessible Move Up button"
        );
        window.click(move_up_id, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Verify snd2 moved to priority index 0, verify Manage toolbar height alignment and zero
    // search-box height stretch on typing.
    let manage_search_before = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let snap = store.read(cx).manage_snapshot().clone();
            let snd2 = snap
                .sounds
                .items
                .iter()
                .find(|i| i.record.id == snd2_id)
                .unwrap();
            assert_eq!(
                snd2.priority_index,
                Some(0),
                "Clicking sound-move-up must move snd2 to priority 0"
            );

            let search_bounds = window.find("manage-search-input").bounds();
            assert!(
                (f32::from(search_bounds.size.height) - 32.0).abs() <= 0.5,
                "Manage search field must stay at exact 32px height, got {:?}",
                search_bounds.size.height
            );
            window.click("manage-search-input", cx);
            window.render_frame(cx);
            search_bounds
        })
        .unwrap();

    cx.simulate_input(handle, "1");

    let loc_search_before = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find("manage-search-clear").is_some(),
                "Manage search field must show compact clear button after typing"
            );
            let manage_search_after = window.find("manage-search-input").bounds();
            assert_eq!(
                manage_search_before.size.height, manage_search_after.size.height,
                "Typing in Manage search field must not stretch its height"
            );
            window.click("manage-search-clear", cx);
            window.render_frame(cx);

            // Localization toolbar: removed `loc-modified-only-chip` + locked 32px search box height
            window.click(
                (ElementId::from("manage-category-group"), "localization"),
                cx,
            );
            window.render_frame(cx);
            assert!(
                window.try_find("loc-modified-only-chip").is_none(),
                "Localization top toolbar must not render redundant Modified-only chip"
            );
            let loc_bounds = window.find("loc-search-input").bounds();
            assert!(
                (f32::from(loc_bounds.size.height) - 32.0).abs() <= 0.5,
                "Localization search field must stay at exact 32px height, got {:?}",
                loc_bounds.size.height
            );
            window.click("loc-search-input", cx);
            window.render_frame(cx);
            loc_bounds
        })
        .unwrap();

    cx.simulate_input(handle, "1");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("loc-search-clear").is_some(),
            "Localization search field must show compact clear button after typing"
        );
        let loc_search_after = window.find("loc-search-input").bounds();
        assert_eq!(
            loc_search_before.size.height, loc_search_after.size.height,
            "Typing in Localization search field must not stretch its height"
        );
        window.click("loc-search-clear", cx);
        window.render_frame(cx);

        // Open Sight Detail Sheet and verify reticle preview is removed
        window.click((ElementId::from("manage-category-group"), "sights"), cx);
        window.render_frame(cx);
        window.click(
            SharedString::from(format!("sight-card-{sight_id}-body")),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("sight-detail-canvas-preview").is_none(),
            "Sight Detail SideSheet must not render removed reticle canvas preview"
        );
        assert!(
            window.try_find("sight-detail-rename-input").is_some(),
            "Sight Detail SideSheet must still render rename controls"
        );
    })
    .unwrap();
}

#[test]
fn import_session_existing_matches_and_dual_preview_state() {
    let _locale_guard = lock_locale();
    let png_bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE,
    ];

    // 1. Clean single-variant skin with an existing match MUST trigger confirmation sheet.
    let matching_skin = SniffResult {
        source_path: PathBuf::from("tiger_v2.zip"),
        display_name: "Tiger Skin".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Skin,
            variants: vec![ImportVariant {
                id: "v1".into(),
                label: "tiger".into(),
                kind: ModKind::Skin,
                relative_root: PathBuf::new(),
                byte_size: 2048,
                file_count: 2,
                selected_by_default: true,
                metadata: VariantMetadata::Skin {
                    vehicle_ids: vec!["germ_pzkpfw_VI_ausf_h1_tiger".into()],
                    blk_files: vec!["tiger.blk".into()],
                    texture_files: vec!["body.dds".into()],
                    missing_textures: vec![],
                    preview_image: None,
                },
                content_fingerprint: None,
                existing_matches: vec![],
            }],
            mutually_exclusive: false,
        },
        warnings: vec![],
        total_files: 2,
        total_bytes: 2048,
        preview_bytes: Some(png_bytes.clone()),
        preview_sight_geometry: None,
        existing_matches: vec![ExistingModMatch {
            mod_id: "skin_existing_1".into(),
            display_name: "Tiger Skin".into(),
            reason: DuplicateMatchReason::SameDeployFolder,
        }],
    };
    assert!(
        needs_confirmation_sheet(&matching_skin),
        "non-empty existing_matches must open confirmation sheet even for clean single variant"
    );

    let mut skin_sess = ImportSession::from_ready(matching_skin, true).unwrap();
    assert_eq!(skin_sess.replace_existing_id, None);
    assert!(skin_sess.preview_source().is_some());
    assert!(!skin_sess.has_dual_preview());
    skin_sess.set_replace_existing_id(Some("skin_existing_1".into()));
    assert_eq!(
        skin_sess.effective_replace_existing_id().as_deref(),
        Some("skin_existing_1")
    );

    // 2. Multi-variant sight with BOTH reticle geometry & screenshot clears replacement when >1 selected.
    let dual_sight = SniffResult {
        source_path: PathBuf::from("dual_sight.zip"),
        display_name: "Dual Sight".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Sight,
            variants: vec![
                ImportVariant {
                    id: "s1".into(),
                    label: "sight_a.blk".into(),
                    kind: ModKind::Sight,
                    relative_root: PathBuf::new(),
                    byte_size: 600,
                    file_count: 1,
                    selected_by_default: true,
                    metadata: VariantMetadata::Sight {
                        blk_files: vec!["sight_a.blk".into()],
                        suggested_scope: SightScope::AllTanks,
                        has_usersights_structure: false,
                        vehicle_targets: vec![],
                        missing_match_exp_class: false,
                    },
                    content_fingerprint: None,
                    existing_matches: vec![],
                },
                ImportVariant {
                    id: "s2".into(),
                    label: "sight_b.blk".into(),
                    kind: ModKind::Sight,
                    relative_root: PathBuf::new(),
                    byte_size: 700,
                    file_count: 1,
                    selected_by_default: false,
                    metadata: VariantMetadata::Sight {
                        blk_files: vec!["sight_b.blk".into()],
                        suggested_scope: SightScope::AllTanks,
                        has_usersights_structure: false,
                        vehicle_targets: vec![],
                        missing_match_exp_class: false,
                    },
                    content_fingerprint: None,
                    existing_matches: vec![],
                },
            ],
            mutually_exclusive: false,
        },
        warnings: vec![],
        total_files: 2,
        total_bytes: 1300,
        preview_bytes: Some(png_bytes),
        preview_sight_geometry: Some(SightGeometry::default()),
        existing_matches: vec![ExistingModMatch {
            mod_id: "sight_old".into(),
            display_name: "Dual Sight".into(),
            reason: DuplicateMatchReason::SameSightBlk,
        }],
    };
    let mut sight_sess = ImportSession::from_ready(dual_sight, false).unwrap();
    assert!(sight_sess.has_dual_preview());
    assert_eq!(sight_sess.preview_mode, ImportPreviewMode::Reticle);
    sight_sess.set_replace_existing_id(Some("sight_old".into()));
    assert_eq!(
        sight_sess.effective_replace_existing_id().as_deref(),
        Some("sight_old")
    );
    // Selecting a 2nd variant automatically clears replace_existing_id.
    sight_sess.toggle_variant("s2");
    assert_eq!(sight_sess.selected_ids.len(), 2);
    assert_eq!(sight_sess.replace_existing_id, None);
    assert_eq!(sight_sess.effective_replace_existing_id(), None);

    // 3. All 7 DuplicateMatchReason variants produce concise non-empty localized labels.
    let reasons = [
        DuplicateMatchReason::SameDisplayName,
        DuplicateMatchReason::SameDeployFolder,
        DuplicateMatchReason::SameVehicleAndSimilarName,
        DuplicateMatchReason::SameHangarEntryBlk,
        DuplicateMatchReason::HighBankOverlap {
            shared_banks: 3,
            total_incoming_banks: 4,
        },
        DuplicateMatchReason::SameMissionBlk,
        DuplicateMatchReason::SameSightBlk,
    ];
    for reason in &reasons {
        let label = format_match_reason(reason);
        assert!(
            !label.trim().is_empty(),
            "expected non-empty label for {reason:?}"
        );
    }
    let overlap_label = format_match_reason(&DuplicateMatchReason::HighBankOverlap {
        shared_banks: 3,
        total_incoming_banks: 4,
    });
    assert!(
        overlap_label.contains("3/4"),
        "expected overlap ratio in label, got `{overlap_label}`"
    );
}

#[gpui::test]
fn playset_menu_per_row_duplicate_dialog_clones_and_selects_without_selecting_source(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.63.0.21"));

    let skin_dir = temp.path().join("TigerSkin");
    write_file(
        &skin_dir.join("tiger.blk"),
        b"name:t=\"user\"\nreplace_tex{\n from:t=\"a*\"\n to:t=\"a.dds\"\n}\n",
    );
    write_file(&skin_dir.join("a.dds"), b"DDS_DATA");

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, ps1_id, ps2_id, skin_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        let p1 = entity
            .update(cx, |s, cx| s.create_playset("主方案", cx))
            .unwrap();
        let p2 = entity
            .update(cx, |s, cx| s.create_playset("陆战测试", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(p1.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(p1.id.clone()), cx));

        // Import and enable skin inside p2 only
        let core = entity.read(cx).core_handle();
        let plan = sniff_on_core(&core, &skin_dir).unwrap();
        let (res, snap) = commit_import_on_core(
            &core,
            &plan,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                target_playset_id: Some(p2.id.clone()),
                ..Default::default()
            },
        );
        let sid = res.unwrap().import_report.imported[0].id().to_owned();
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, p1.id, p2.id, sid)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);

        // Open Manage playset dropdown
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        assert!(window.try_find("manage-playset-menu-vanilla").is_some());
        assert!(
            window.try_find("manage-playset-menu-dup-vanilla").is_none(),
            "Vanilla row must never render a duplicate button"
        );

        let dup_id = format!("manage-playset-menu-dup-{ps2_id}");
        let dup_btn = window.find(SharedString::from(dup_id.clone()));
        assert_eq!(dup_btn.role(), Some(Role::Button));

        // Click per-row duplicate button on ps2 -> opens Duplicate Playset dialog WITHOUT selecting ps2!
        window.click(SharedString::from(dup_id), cx);
        window.render_frame(cx);

        assert!(
            window.try_find("duplicate-playset-dialog").is_some(),
            "clicking per-row duplicate button must open Duplicate Playset dialog"
        );
        assert_eq!(
            store.read(cx).manage_playset_id(),
            Some(ps1_id.as_str()),
            "clicking per-row duplicate button must stop propagation and NOT select source playset"
        );
        assert_eq!(
            store
                .read(cx)
                .snapshot()
                .overview
                .active_playset_id
                .as_deref(),
            Some(ps1_id.as_str()),
            "Home active playset must stay untouched"
        );

        // Confirm dialog with suggested pre-filled name ("陆战测试 (副本)")
        window.click("confirm", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let ov = &store.read(cx).snapshot().overview;
        assert_eq!(
            ov.playsets.len(),
            3,
            "expected 3 playsets after duplication"
        );
        assert_eq!(
            store.read(cx).manage_playset_name(),
            Some("陆战测试 (副本)"),
            "Manage must immediately select the duplicated playset"
        );
        assert_eq!(
            ov.active_playset_id.as_deref(),
            Some(ps1_id.as_str()),
            "Manage duplication must leave Home active playset untouched"
        );

        // Verify duplicated playset inherited ps2's enabled skin!
        let manage_snap = store.read(cx).manage_snapshot();
        let dup_skin = manage_snap
            .skins
            .items
            .iter()
            .find(|item| item.record.id == skin_id)
            .expect("skin should exist in duplicated playset snapshot");
        assert!(
            dup_skin.enabled,
            "duplicated playset must inherit enabled mods from source playset"
        );
    })
    .unwrap();
}

#[gpui::test]
fn import_sheet_renders_preview_sight_canvas_toggle_and_replaces_existing_mod(
    cx: &mut TestAppContext,
) {
    use std::collections::BTreeMap;
    use std::rc::Rc;

    use gpui::{Context, IntoElement, ParentElement, Render, ScrollHandle, Styled, Window, div};
    use gpui_material::{DialogState, TextFieldState};

    let _locale_guard = lock_locale();

    // Minimal valid 1x1 PNG bytes
    let png_bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];

    let plan = SniffResult {
        source_path: PathBuf::from("leopard_sight_v2.zip"),
        display_name: "Leopard 2A7 Sight".into(),
        format: ArchiveFormat::Zip,
        outcome: SniffOutcome::Ready {
            kind: ModKind::Sight,
            variants: vec![ImportVariant {
                id: "v1".into(),
                label: "leo2a7.blk".into(),
                kind: ModKind::Sight,
                relative_root: PathBuf::new(),
                byte_size: 1024,
                file_count: 1,
                selected_by_default: true,
                metadata: VariantMetadata::Sight {
                    blk_files: vec!["leo2a7.blk".into()],
                    suggested_scope: SightScope::AllTanks,
                    has_usersights_structure: false,
                    vehicle_targets: vec![],
                    missing_match_exp_class: false,
                },
                content_fingerprint: None,
                existing_matches: vec![],
            }],
            mutually_exclusive: false,
        },
        warnings: vec![],
        total_files: 2,
        total_bytes: 2048,
        preview_bytes: Some(png_bytes),
        preview_sight_geometry: Some(SightGeometry::default()),
        existing_matches: vec![ExistingModMatch {
            mod_id: "sight_existing_42".into(),
            display_name: "Leopard 2A7 Sight".into(),
            reason: DuplicateMatchReason::SameSightBlk,
        }],
    };

    struct ImportSheetHost {
        sheet_state: gpui::Entity<DialogState>,
        sight_input: gpui::Entity<TextFieldState>,
        scroll: ScrollHandle,
        session: ImportSession,
        confirmed_replace_id: Option<Option<String>>,
        lightbox_opened: bool,
    }

    impl Render for ImportSheetHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let weak = cx.entity().downgrade();
            let callbacks = ImportSheetCallbacks {
                on_toggle_variant: Rc::new({
                    let weak = weak.clone();
                    move |id, _, cx| {
                        let _ = weak.update(cx, |host, cx| {
                            host.session.toggle_variant(&id);
                            cx.notify();
                        });
                    }
                }),
                on_toggle_all: Rc::new(|_, _| {}),
                on_toggle_enable: Rc::new(|_, _, _| {}),
                on_toggle_unreferenced: Rc::new(|_, _, _| {}),
                on_set_sight_scope_all: Rc::new(|_, _, _| {}),
                on_toggle_auto_match_exp_class: Rc::new(|_, _, _| {}),
                on_sight_canvas_state_change: Rc::new({
                    let weak = weak.clone();
                    move |state, _, cx| {
                        let _ = weak.update(cx, |host, cx| {
                            host.session.sight_canvas_state = state;
                            cx.notify();
                        });
                    }
                }),
                on_set_preview_mode: Rc::new({
                    let weak = weak.clone();
                    move |mode, _, cx| {
                        let _ = weak.update(cx, |host, cx| {
                            host.session.preview_mode = mode;
                            cx.notify();
                        });
                    }
                }),
                on_open_preview_lightbox: Some(Rc::new({
                    let weak = weak.clone();
                    move |_, cx| {
                        let _ = weak.update(cx, |host, cx| {
                            host.lightbox_opened = true;
                            cx.notify();
                        });
                    }
                })),
                on_set_replace_existing: Rc::new({
                    let weak = weak.clone();
                    move |id, _, cx| {
                        let _ = weak.update(cx, |host, cx| {
                            host.session.set_replace_existing_id(id);
                            cx.notify();
                        });
                    }
                }),
                on_confirm: Rc::new({
                    let weak = weak.clone();
                    move |_, cx| {
                        let _ = weak.update(cx, |host, cx| {
                            host.confirmed_replace_id =
                                Some(host.session.effective_replace_existing_id());
                            cx.notify();
                        });
                    }
                }),
                on_cancel: Rc::new(|_, _| {}),
                on_closed: Rc::new(|_, _, _| {}),
            };
            let vehicles = BTreeMap::new();
            div().size_full().child(render_import_sheet(
                &self.sheet_state,
                Some(&self.session),
                Some("主方案"),
                &vehicles,
                &self.sight_input,
                &self.scroll,
                callbacks,
                window,
                cx,
            ))
        }
    }

    cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
    });

    let session = ImportSession::from_ready(plan, true).unwrap();
    let opts = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1120.), px(960.)),
        ))),
        ..WindowOptions::default()
    };
    let (handle, host) = cx.open_material_window(opts, move |window, cx| {
        let sheet_state = cx.new(DialogState::new);
        sheet_state.update(cx, |d, cx| d.open(window, cx));
        let sight_input = cx.new(|cx| TextFieldState::new(window, cx));
        cx.new(|_| ImportSheetHost {
            sheet_state,
            sight_input,
            scroll: ScrollHandle::new(),
            session,
            confirmed_replace_id: None,
            lightbox_opened: false,
        })
    });
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        // 1. Dual preview renders toggle + live Sight Canvas initially
        assert!(window.try_find("import-preview-section").is_some());
        assert!(window.try_find("import-preview-mode-toggle").is_some());
        assert!(
            window
                .try_find("import-sight-preview-canvas-frame")
                .is_some()
        );
        assert!(window.try_find("import-cover-preview-frame").is_none());

        // Toggle day/night + illumination controls on the pre-import sight canvas
        window.click("import-sight-preview-toggle-bg", cx);
        window.render_frame(cx);
        window.click("import-sight-preview-toggle-illum", cx);
        window.render_frame(cx);
        let state = host.read(cx).session.sight_canvas_state;
        assert!(
            state.night_bg,
            "expected night backdrop toggle to update session"
        );
        assert!(
            state.illuminated,
            "expected illumination toggle to update session"
        );

        // Switch segmented toggle to Preview (`预览图`) -> renders read-only PreviewPane + Lightbox trigger
        let import_switcher_bounds = window.find("import-preview-mode-toggle").bounds();
        assert!(
            f32::from(import_switcher_bounds.size.width) < 240.0,
            "ImportSheet Preview/Sight switcher must stay compact fit-content; got {:?}",
            import_switcher_bounds.size.width
        );
        assert!(
            f32::from(import_switcher_bounds.size.height) <= 36.0,
            "ImportSheet Preview/Sight switcher must stay tight (~34px); got {:?}",
            import_switcher_bounds.size.height
        );
        window.click("import-preview-mode-screenshot", cx);
        window.render_frame(cx);
        assert!(window.try_find("import-cover-preview-frame").is_some());
        assert!(
            window
                .try_find("import-sight-preview-canvas-frame")
                .is_none()
        );
        window.click("import-cover-preview-action-zoom", cx);
        window.render_frame(cx);
        assert!(host.read(cx).lightbox_opened);

        // Scroll sheet down past the 480px 4:5 portrait preview so replacement rows are in view
        host.read(cx)
            .scroll
            .set_offset(gpui::point(px(0.), px(-360.)));
        window.render_frame(cx);

        // 2. Existing match replacement section renders & updates replace_existing_id + CTA label
        assert!(window.try_find("import-existing-matches-section").is_some());
        assert!(window.try_find("import-replace-none").is_some());
        assert!(
            window
                .try_find("import-replace-row-sight_existing_42")
                .is_some()
        );
        assert_eq!(host.read(cx).session.replace_existing_id, None);
        assert_eq!(window.find("import-sheet-confirm").label(), Some("导入"));

        window.click("import-replace-row-sight_existing_42", cx);
        window.render_frame(cx);
        assert_eq!(
            host.read(cx).session.replace_existing_id.as_deref(),
            Some("sight_existing_42")
        );
        assert_eq!(
            window.find("import-sheet-confirm").label(),
            Some("覆盖更新")
        );

        // Confirm sends replace_existing_id = Some("sight_existing_42")
        window.click("import-sheet-confirm", cx);
        window.render_frame(cx);
        assert_eq!(
            host.read(cx).confirmed_replace_id,
            Some(Some("sight_existing_42".to_owned()))
        );

        // Switching back to "Import as new" clears replace_existing_id
        window.click("import-replace-none", cx);
        window.render_frame(cx);
        assert_eq!(host.read(cx).session.replace_existing_id, None);
        assert_eq!(window.find("import-sheet-confirm").label(), Some("导入"));
    })
    .unwrap();
}

#[gpui::test]
fn manage_vertical_cards_favorite_sight_stacked_lightbox_and_optimistic_sound_switch(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let wt_dir = temp.path().join("War Thunder");
    setup_mock_wt_dir(&wt_dir, Some("2.41.0.18"));

    // Skin with DDS texture
    let skin_dir = temp.path().join("SkinCardDemo");
    write_file(
        &skin_dir.join("su_27.blk"),
        b"name:t=\"user\"\nreplace_tex{\n  from:t=\"su_27_c*\"\n  to:t=\"su_27_c.dds\"\n}\n",
    );
    write_file(&skin_dir.join("su_27_c.dds"), b"DDS dummy");

    // Sound mod with 2 .bank files
    let sound_dir = temp.path().join("SoundCardDemo");
    write_file(&sound_dir.join("aircraft_gui.bank"), b"BANK1");
    write_file(&sound_dir.join("tanks_engines.bank"), b"BANK2");

    // Multi-.blk Sight: 01_bad.blk is unparseable garbage, 02_good.blk is valid reticle geometry
    let sight_dir = temp.path().join("SightCardDemo");
    write_file(
        &sight_dir.join("01_bad.blk"),
        b"\x00\x01\xFF\xFEnot a valid blk file {{{",
    );
    write_file(
        &sight_dir.join("02_good.blk"),
        b"crosshairHorVertSize:p2=3,2\nthousandth:t=\"ussr\"\ndrawCentralLineVert:b=yes\ndrawCentralLineHorz:b=yes\ncrosshair_distances{ distance:p3=400,4,0 }\n",
    );

    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let (store, skin_id, sound_id, sight_id) = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
        apply_locale(AppLocale::ZhCn, cx);
        let entity = cx.new(|_| initial_store);
        entity
            .update(cx, |s, cx| {
                s.set_user_sights_dir(Some(wt_dir.join("UserSights")), cx);
                s.set_game_dir(wt_dir.clone(), cx)
            })
            .unwrap();
        let ps = entity
            .update(cx, |s, cx| s.create_playset("UxTest", cx))
            .unwrap();
        entity
            .update(cx, |s, cx| s.switch_playset_sync(Some(ps.id.clone()), cx))
            .unwrap();
        entity.update(cx, |s, cx| s.set_manage_playset_id(Some(ps.id), cx));

        let core = entity.read(cx).core_handle();
        let opts = CommitImportOptions {
            enable_in_active_playset: true,
            ..Default::default()
        };
        let (r_skin, _) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &skin_dir).unwrap(),
            vec![],
            opts.clone(),
        );
        let skin_id = r_skin.unwrap().import_report.imported[0].id().to_owned();

        let (r_sound, _) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &sound_dir).unwrap(),
            vec![],
            opts.clone(),
        );
        let sound_id = r_sound.unwrap().import_report.imported[0].id().to_owned();

        let (r_sight, _) = commit_import_on_core(
            &core,
            &sniff_on_core(&core, &sight_dir).unwrap(),
            vec![],
            opts,
        );
        let sight_id = r_sight.unwrap().import_report.imported[0].id().to_owned();
        // Attach a valid 80x100 (exact 4:5) 24-bit BMP preview cover to the Skin so both Card and SideSheet render populated 4:5 frames
        let (bmp_w, bmp_h): (u32, u32) = (80, 100);
        let pixel_bytes = bmp_w * bmp_h * 3;
        let file_size = 54 + pixel_bytes;
        let mut sample_bmp = Vec::with_capacity(file_size as usize);
        sample_bmp.extend_from_slice(b"BM");
        sample_bmp.extend_from_slice(&file_size.to_le_bytes());
        sample_bmp.extend_from_slice(&0u32.to_le_bytes());
        sample_bmp.extend_from_slice(&54u32.to_le_bytes());
        sample_bmp.extend_from_slice(&40u32.to_le_bytes());
        sample_bmp.extend_from_slice(&bmp_w.to_le_bytes());
        sample_bmp.extend_from_slice(&bmp_h.to_le_bytes());
        sample_bmp.extend_from_slice(&1u16.to_le_bytes());
        sample_bmp.extend_from_slice(&24u16.to_le_bytes());
        sample_bmp.extend_from_slice(&0u32.to_le_bytes());
        sample_bmp.extend_from_slice(&pixel_bytes.to_le_bytes());
        sample_bmp.extend_from_slice(&2835u32.to_le_bytes());
        sample_bmp.extend_from_slice(&2835u32.to_le_bytes());
        sample_bmp.extend_from_slice(&0u32.to_le_bytes());
        sample_bmp.extend_from_slice(&0u32.to_le_bytes());
        sample_bmp.resize(file_size as usize, 0x42);
        let (r_prev, snap) = wingman_app::store::set_mod_preview_bytes_on_core(
            &core,
            ModKind::Skin,
            &skin_id,
            &sample_bmp,
        );
        r_prev.unwrap();
        entity.update(cx, |s, cx| s.apply_snapshot(snap, cx));
        (entity, skin_id, sound_id, sight_id)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| AppShell::new(store_for_window, window, cx))
    });

    // 1. Skins: clicking quick favorite star toggles favorite WITHOUT opening SideSheet
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sidebar-item-manage", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find(SharedString::from(format!("skin-card-{skin_id}-fav")))
                .is_some(),
            "Vertical skin card must render quick favorite star button"
        );
        window.click(SharedString::from(format!("skin-card-{skin_id}-fav")), cx);
        window.render_frame(cx);
        assert!(
            window.try_find("wingman-skin-detail-sheet").is_none(),
            "Clicking card favorite star must NOT open detail SideSheet"
        );
    })
    .unwrap();
    cx.run_until_parked();

    let card_preview_ratio = std::rc::Rc::new(std::cell::Cell::new(0.0f32));
    let card_preview_ratio_write = std::rc::Rc::clone(&card_preview_ratio);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            store.read(cx).manage_snapshot().skins.items[0]
                .record
                .favorite,
            "Card favorite star click must persist favorite = true"
        );

        // Clicking whole card (accessible Role::Button trigger) opens Skin Detail Sheet, and NO DDS resolution/format pill exists
        // Render one extra frame so measured_grid_width settles to exact 4:5 poster proportions
        window.render_frame(cx);
        let card_bounds = window
            .find(SharedString::from(format!("skin-card-{skin_id}")))
            .bounds();
        let preview_bounds = window
            .find(SharedString::from(format!("skin-card-{skin_id}-open")))
            .bounds();
        assert!(
            card_bounds.size.height > card_bounds.size.width,
            "WT Live portrait poster card must be taller than wide; got {:?}",
            card_bounds.size
        );
        let preview_ratio =
            f32::from(preview_bounds.size.width) / f32::from(preview_bounds.size.height);
        assert!(
            (preview_ratio - 0.80).abs() < 0.015,
            "WT Live poster card preview must have exact 4:5 (0.80) ratio; got {:.4} ({:?})",
            preview_ratio,
            preview_bounds.size
        );
        card_preview_ratio_write.set(preview_ratio);
        window.click(SharedString::from(format!("skin-card-{skin_id}-open")), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("wingman-skin-detail-sheet").is_some());
        let sheet_preview_bounds = window.find("skin-detail-preview-frame").bounds();
        let sheet_ratio = f32::from(sheet_preview_bounds.size.width)
            / f32::from(sheet_preview_bounds.size.height);
        let card_ratio = card_preview_ratio.get();
        assert!(
            (sheet_ratio - 0.80).abs() < 0.015,
            "SideSheet preview frame must have exact 4:5 (0.80) ratio; got {:.4} ({:?})",
            sheet_ratio,
            sheet_preview_bounds.size
        );
        assert!(
            (card_ratio - sheet_ratio).abs() < 0.01,
            "Grid card preview ratio ({:.4}) and SideSheet preview ratio ({:.4}) must match within 0.01",
            card_ratio,
            sheet_ratio
        );
        for el in window.elements() {
            for txt in [el.label(), el.value()].into_iter().flatten() {
                assert!(
                    !txt.contains("DXT") && !txt.contains("BC7"),
                    "Skin Detail must not render technical DDS format/resolution pill; found `{txt}`"
                );
            }
        }
        window.click("skin-detail-close", cx);
        window.render_frame(cx);

        // 2. Sounds: quick favorite star works without opening sheet; whole-row click opens sheet;
        //    clicking a .bank switch updates optimistically without ever disabling the switch
        window.click((ElementId::from("manage-category-group"), "sounds"), cx);
        window.render_frame(cx);
        window.click(SharedString::from(format!("sound-fav-{sound_id}")), cx);
        window.render_frame(cx);
        assert!(
            window.try_find("wingman-sound-detail-sheet").is_none(),
            "Clicking sound row favorite star must NOT open Sound Detail SideSheet"
        );
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            store.read(cx).manage_snapshot().sounds.items[0]
                .record
                .favorite
        );
        assert!(
            window
                .try_find(SharedString::from(format!("sound-row-open-{sound_id}")))
                .is_some(),
            "Sound row must expose accessible Role::Button open trigger"
        );
        window.click(SharedString::from(format!("sound-row-open-{sound_id}")), cx);
        window.render_frame(cx);
        assert!(window.try_find("wingman-sound-detail-sheet").is_some());
        window.click("sound-bank-switch-aircraft_gui.bank", cx);
        window.render_frame(cx);
        // Immediate next frame (while async write is in flight): switch MUST stay enabled (no grey flicker)
        assert_ne!(
            window
                .find("sound-bank-switch-aircraft_gui.bank")
                .disabled(),
            Some(true),
            "Sound .bank switch must never become disabled while saving"
        );
    })
    .unwrap();
    cx.run_until_parked();

    // 3. Sights: instant optimistic open, top Preview/Sight segmented switcher (defaults to Sight
    //    when no cover exists), graceful error frame with always-visible .blk switcher, and Reticle Lightbox
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("sound-detail-close", cx);
        window.render_frame(cx);
        window.click((ElementId::from("manage-category-group"), "sights"), cx);
        window.render_frame(cx);

        window.click(
            SharedString::from(format!("sight-card-{sight_id}-open")),
            cx,
        );
        window.render_frame(cx);
        // Opens immediately before background executor finishes
        assert!(
            window.try_find("wingman-sight-detail-sheet").is_some(),
            "Sight Detail SideSheet must open immediately without waiting on disk I/O"
        );
        // No cover yet -> defaults to Sight (Reticle) tab, top switcher stays tight 34px fit-content,
        // and initial fast parse suppresses any "正在解析炮镜" loading flash!
        let sight_switcher_bounds = window.find("sight-detail-preview-mode").bounds();
        assert!(
            f32::from(sight_switcher_bounds.size.width) < 240.0,
            "SightDetailSheet Preview/Sight switcher must stay compact fit-content; got {:?}",
            sight_switcher_bounds.size.width
        );
        assert!(
            f32::from(sight_switcher_bounds.size.height) <= 36.0,
            "SightDetailSheet Preview/Sight switcher must stay tight (~34px); got {:?}",
            sight_switcher_bounds.size.height
        );
        assert!(
            window
                .try_find("sight-detail-canvas-canvas-frame")
                .is_some(),
            "Sight Detail without cover must default to Sight (reticle) tab"
        );
        assert!(
            window.try_find("sight-detail-canvas-loading-bar").is_none(),
            "Initial fast Sight parse must suppress loading bar/text flash during 180ms debounce"
        );
        assert!(
            window
                .try_find("sight-detail-preview-empty-strip")
                .is_none(),
            "Preview pane must stay hidden while Sight tab is active"
        );
        // Switch top segmented control to Preview (`预览图`) -> shows cover pane / add-cover strip
        window.click("sight-detail-preview-tab-preview", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("sight-detail-preview-empty-strip")
                .is_some(),
            "Preview tab must display cover preview / add-cover strip"
        );
        assert!(
            window
                .try_find("sight-detail-canvas-canvas-frame")
                .is_none(),
            "Sight canvas must hide when Preview tab is active"
        );
        // Switch back to Sight (`炮镜`)
        window.click("sight-detail-preview-tab-reticle", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("sight-detail-canvas-canvas-frame")
                .is_some()
        );
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // 01_bad.blk fails to parse, yet optics frame keeps full 260px height AND .blk switcher stays live!
        let err_frame = window.find("sight-detail-canvas-canvas-frame").bounds();
        assert!(
            (f32::from(err_frame.size.height) - 260.0).abs() <= 2.0,
            "Unparseable .blk must keep full 260px optics frame; got {:?}",
            err_frame.size.height
        );
        assert!(
            window.try_find("sight-detail-canvas-blk-next").is_some(),
            "Multi-.blk switcher must remain visible and clickable even on parse error"
        );
        // Switch to 02_good.blk
        window.click("sight-detail-canvas-blk-next", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("sight-detail-canvas-zoom").is_some(),
            "Valid reticle must expose zoom button for Reticle Lightbox"
        );
        // Open full-window Reticle Lightbox
        window.click("sight-detail-canvas-zoom", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("manage-sight-reticle-lightbox-backdrop")
                .is_some(),
            "Clicking reticle zoom button must open full-window Reticle Lightbox"
        );
        // Close Lightbox via close button
        window.click("manage-sight-reticle-lightbox-close", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("manage-sight-reticle-lightbox-backdrop")
                .is_none(),
            "Closing Reticle Lightbox must dismiss overlay"
        );
        assert!(
            window.try_find("wingman-sight-detail-sheet").is_some(),
            "Closing Reticle Lightbox must keep Sight Detail SideSheet open"
        );
        window.click("sight-detail-close", cx);
        window.render_frame(cx);

        // 4. Widened New Playset dialog (>= 420px desktop modal width)
        window.click("manage-playset-menu-trigger", cx);
        window.render_frame(cx);
        window.click("manage-playset-menu-new", cx);
        window.render_frame(cx);
        let dlg_bounds = window.find("create-playset-dialog").bounds();
        assert!(
            f32::from(dlg_bounds.size.width) >= 420.0,
            "New Playset modal dialog must render at widened ~440px desktop width; got {:?}",
            dlg_bounds.size.width
        );
    })
    .unwrap();
}

#[gpui::test]
fn busy_progress_overlay_does_not_shift_shell_layout(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let temp = TempDir::new().unwrap();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = open_idle_store(paths);

    let store = cx.update(|cx| {
        gpui_material::init(build_theme(WindowAppearance::Light), cx);
        apply_locale(AppLocale::ZhCn, cx);
        cx.new(|_| initial_store)
    });

    let store_for_window = store.clone();
    let (handle, _) = cx.open_material_window(
        WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(1200.), px(800.)),
            ))),
            ..WindowOptions::default()
        },
        move |window, cx| cx.new(|cx| AppShell::new(store_for_window, window, cx)),
    );

    let (title_bar_bounds, sidebar_item_before, hero_before) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("wingman-busy-progress").is_none());
            (
                window.find("wingman-title-bar").bounds(),
                window.find("sidebar-item-home").bounds(),
                window.find("home-hero-card").bounds(),
            )
        })
        .unwrap();

    // Activate busy state (as Scan & Adopt / Import does) and verify zero layout shift.
    cx.update(|cx| {
        store.update(cx, |s, cx| {
            s.set_busy_message(Some("Scanning local surfaces…".to_owned()), cx);
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let progress_bounds = window.find("wingman-busy-progress").bounds();
        let sidebar_item_during = window.find("sidebar-item-home").bounds();
        let hero_during = window.find("home-hero-card").bounds();

        assert_eq!(
            sidebar_item_during, sidebar_item_before,
            "Showing busy progress must not shift the sidebar"
        );
        assert_eq!(
            hero_during, hero_before,
            "Showing busy progress must not shift or shrink the main content"
        );
        assert_eq!(
            progress_bounds.origin.y,
            title_bar_bounds.bottom(),
            "Busy progress overlay must anchor cleanly at the top edge below the title bar"
        );
    })
    .unwrap();

    // Clear busy state and verify layout stays identical and overlay disappears.
    cx.update(|cx| {
        store.update(cx, |s, cx| s.set_busy_message(None, cx));
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("wingman-busy-progress").is_none());
        assert_eq!(
            window.find("sidebar-item-home").bounds(),
            sidebar_item_before
        );
        assert_eq!(window.find("home-hero-card").bounds(), hero_before);
    })
    .unwrap();
}
