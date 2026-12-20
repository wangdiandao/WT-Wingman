//! Unit and GPUI integration tests for `wingman-app`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext, WindowAppearance, WindowOptions};
use gpui_material::test::TestAppContextExt as _;
use tempfile::TempDir;
use wingman_app::components::import_sheet::{ImportSession, needs_confirmation_sheet};
use wingman_app::store::format_bytes;
use wingman_app::{AppLocale, AppShell, AppStore, apply_locale, build_theme, parse_cli_data_dir};
use wingman_core::{
    ArchiveFormat, DataPaths, DeployStrategy, ImportVariant, Language, ModKind, SightScope,
    SniffOutcome, SniffResult, SniffWarning, SoundDomainTag, VariantMetadata,
};

#[test]
fn parse_cli_data_dir_handles_both_forms() {
    assert_eq!(parse_cli_data_dir(vec!["wingman-app".into()]), None);
    assert_eq!(
        parse_cli_data_dir(vec![
            "wingman-app".into(),
            "--data-dir".into(),
            "D:/wt-data".into()
        ]),
        Some(PathBuf::from("D:/wt-data"))
    );
    assert_eq!(
        parse_cli_data_dir(vec!["wingman-app".into(), "--data-dir=E:/isolated".into()]),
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
            }],
            mutually_exclusive: false,
        },
        warnings: vec![],
        total_files: 3,
        total_bytes: 4096,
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
                },
            ],
            mutually_exclusive: true,
        },
        warnings: vec![],
        total_files: 4,
        total_bytes: 2200,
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
            }],
            mutually_exclusive: false,
        },
        warnings: vec![SniffWarning::SightMissingMatchExpClass {
            blk_files: vec!["tiger.blk".into()],
        }],
        total_files: 1,
        total_bytes: 800,
    };
    assert!(needs_confirmation_sheet(&bare_sight));
    let mut sight_sess = ImportSession::from_ready(bare_sight, false).unwrap();
    assert_eq!(
        sight_sess.resolve_sight_scope_override(""),
        Some(SightScope::AllTanks)
    );
    sight_sess.sight_scope_all_tanks = false;
    assert_eq!(
        sight_sess.resolve_sight_scope_override("germ_tiger_h1, ussr_t_34_85"),
        Some(SightScope::Vehicles(vec![
            "germ_tiger_h1".into(),
            "ussr_t_34_85".into()
        ]))
    );
}

#[gpui::test]
fn app_shell_renders_real_store_and_playset_transitions(cx: &mut TestAppContext) {
    let temp = TempDir::new().unwrap();
    let paths = DataPaths::from_root(temp.path().join("WT-Wingman-Data"));
    let initial_store = AppStore::open_paths(paths).unwrap();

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
