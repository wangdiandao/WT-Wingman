use std::path::PathBuf;

use wingman_config::{LocParadigm, SightScope, SoundDomainTag};
use wingman_mods::{
    ArchiveFormat, IncompleteReason, ModKind, RejectedReason, SniffOutcome, SniffWarning,
    VariantMetadata, sniff_path,
};

const SAMPLES_ROOT: &str = r"C:\Users\Lenovo\.gemini\antigravity\brain\4d613b45-2b46-4dbe-be17-8053a3808021\scratch\samples";

fn sample_path(rel: &str) -> Option<PathBuf> {
    let root = PathBuf::from(SAMPLES_ROOT);
    if !root.is_dir() {
        return None;
    }
    let full = root.join(rel);
    assert!(
        full.is_file(),
        "expected real sample to exist: {}",
        full.display()
    );
    Some(full)
}

#[test]
fn real_samples_all_23_classified_accurately() {
    let Some(root) = PathBuf::from(SAMPLES_ROOT)
        .is_dir()
        .then(|| PathBuf::from(SAMPLES_ROOT))
    else {
        eprintln!("skipping real_samples_all_23: samples dir not present in CI");
        return;
    };
    let _ = root;

    // 1. #67: Mudrock_ddsversion.zip -> Ready(Skin), flat single skin
    {
        let path = sample_path("skins/67/Mudrock_ddsversion.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        assert_eq!(res.format, ArchiveFormat::Zip);
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Skin,
                variants,
                mutually_exclusive,
            } => {
                assert!(!mutually_exclusive);
                assert_eq!(variants.len(), 1);
                match &variants[0].metadata {
                    VariantMetadata::Skin {
                        vehicle_ids,
                        blk_files,
                        missing_textures,
                        ..
                    } => {
                        assert_eq!(vehicle_ids, &vec!["ussr_t_72av_turms".to_string()]);
                        assert_eq!(blk_files, &vec!["ussr_t_72av_turms.blk".to_string()]);
                        // Real community skin #67 genuinely omits 2 textures referenced in its .blk!
                        assert_eq!(
                            missing_textures,
                            &vec![
                                "mg_nsvt_mount.tga".to_string(),
                                "t_72av_turms_gun.tga".to_string()
                            ]
                        );
                    }
                    other => panic!("#67 expected Skin metadata, got {other:?}"),
                }
            }
            other => panic!("#67 expected Ready(Skin), got {other:?}"),
        }
    }

    // 2. #9751: 安洁丽娜J35.zip -> Ready(Skin), wrapped single dir
    {
        let path = sample_path("skins/9751/安洁丽娜J35.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Skin,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                match &variants[0].metadata {
                    VariantMetadata::Skin {
                        vehicle_ids,
                        blk_files,
                        missing_textures,
                        ..
                    } => {
                        assert_eq!(vehicle_ids, &vec!["j_35".to_string()]);
                        assert_eq!(blk_files, &vec!["j_35.blk".to_string()]);
                        assert!(missing_textures.is_empty());
                    }
                    other => panic!("#9751 expected Skin metadata, got {other:?}"),
                }
            }
            other => panic!("#9751 expected Ready(Skin), got {other:?}"),
        }
    }

    // 3. #9753: yak_3_cockpit.zip -> Incomplete(SkinMissingBlk)
    {
        let path = sample_path("skins/9753/yak_3_cockpit.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Incomplete(IncompleteReason::SkinMissingBlk { texture_files }) => {
                assert!(texture_files.iter().any(|t| t.ends_with(".dds")));
            }
            other => panic!("#9753 expected Incomplete(SkinMissingBlk), got {other:?}"),
        }
    }

    // 4. #8539: 屠龙全系.zip -> Ready(Skin), 5 separate ki-45* vehicle variants!
    {
        let path = sample_path("skins_pack/8539/屠龙全系.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Skin,
                variants,
                mutually_exclusive,
            } => {
                assert!(!mutually_exclusive);
                assert_eq!(
                    variants.len(),
                    5,
                    "#8539 expected 5 ki-45 variants, got {variants:?}"
                );
                assert!(variants.iter().all(|v| v.selected_by_default));
                assert!(variants.iter().any(|v| v.label.contains("甲型")));
                assert!(variants.iter().any(|v| v.label.contains("冲系")));
            }
            other => panic!("#8539 expected Ready(Skin) 5 variants, got {other:?}"),
        }
    }

    // 5. #4684: PLA风格语音包.zip -> Ready(Sound), Crew domain
    {
        let path = sample_path("voice/4684/PLA风格语音包.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sound,
                variants,
                mutually_exclusive,
            } => {
                assert!(!mutually_exclusive);
                assert_eq!(variants.len(), 1);
                match &variants[0].metadata {
                    VariantMetadata::Sound {
                        bank_files,
                        domain_tags,
                        ..
                    } => {
                        assert_eq!(bank_files.len(), 2);
                        assert!(domain_tags.contains(&SoundDomainTag::Crew));
                    }
                    other => panic!("#4684 expected Sound metadata, got {other:?}"),
                }
            }
            other => panic!("#4684 expected Ready(Sound), got {other:?}"),
        }
    }

    // 6. #2080: voice/2080/mod.rar (RAR5!) -> Ready(Sound)
    {
        let path = sample_path("voice/2080/mod.rar").unwrap();
        let res = sniff_path(&path).unwrap();
        assert_eq!(res.format, ArchiveFormat::Rar);
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sound,
                variants,
                ..
            } => {
                assert!(!variants.is_empty());
                match &variants[0].metadata {
                    VariantMetadata::Sound { bank_files, .. } => {
                        assert!(!bank_files.is_empty(), "#2080 expected .bank files");
                    }
                    other => panic!("#2080 expected Sound metadata, got {other:?}"),
                }
            }
            other => panic!("#2080 expected Ready(Sound), got {other:?}"),
        }
    }

    // 7. #7790: Chisa YamatamaruVWS -> Ready(Sound), 2 mutually exclusive version variants!
    {
        let path = sample_path("voice/7790/Chisa YamatamaruVWS空中语音告警 -.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sound,
                variants,
                mutually_exclusive,
            } => {
                assert!(
                    *mutually_exclusive,
                    "#7790 must detect mutually exclusive duplicate .bank versions!"
                );
                assert_eq!(variants.len(), 2, "#7790 expected v2.0 + v2.3 variants");
                assert!(variants.iter().any(|v| v.label.contains("v2.0")));
                assert!(variants.iter().any(|v| v.label.contains("v2.3")));
                for v in variants {
                    if let VariantMetadata::Sound {
                        bank_files,
                        domain_tags,
                        ..
                    } = &v.metadata
                    {
                        assert!(bank_files.iter().any(|b| b == "aircraft_gui.bank"));
                        assert!(domain_tags.contains(&SoundDomainTag::Ui));
                    } else {
                        panic!("#7790 expected Sound metadata");
                    }
                }
            }
            other => panic!("#7790 expected Ready(Sound) multi-variant, got {other:?}"),
        }
    }

    // 8. #9382: Animals_kill_sfx.zip -> Ready(Sound), aircraft_gui (Ui)
    {
        let path = sample_path("sfx/9382/Animals_kill_sfx.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sound,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Sound {
                    bank_files,
                    domain_tags,
                    ..
                } = &variants[0].metadata
                {
                    assert_eq!(bank_files.len(), 2);
                    assert!(domain_tags.contains(&SoundDomainTag::Ui));
                } else {
                    panic!("#9382 expected Sound metadata");
                }
            }
            other => panic!("#9382 expected Ready(Sound), got {other:?}"),
        }
    }

    // 9. #3562: sights/3562/sight22.rar (RAR5!) -> Ready(Sight)
    {
        let path = sample_path("sights/3562/sight22.rar").unwrap();
        let res = sniff_path(&path).unwrap();
        assert_eq!(res.format, ArchiveFormat::Rar);
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sight,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Sight {
                    suggested_scope, ..
                } = &variants[0].metadata
                {
                    assert_eq!(*suggested_scope, SightScope::AllTanks);
                } else {
                    panic!("#3562 expected Sight metadata");
                }
            }
            other => panic!("#3562 expected Ready(Sight), got {other:?}"),
        }
    }

    // 10. #9661: sights/9661/SHORT_US_75.rar (RAR5!) -> Ready(Sight)
    {
        let path = sample_path("sights/9661/SHORT_US_75.rar").unwrap();
        let res = sniff_path(&path).unwrap();
        assert_eq!(res.format, ArchiveFormat::Rar);
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sight,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Sight {
                    suggested_scope, ..
                } = &variants[0].metadata
                {
                    assert_eq!(*suggested_scope, SightScope::AllTanks);
                } else {
                    panic!("#9661 expected Sight metadata");
                }
            }
            other => panic!("#9661 expected Ready(Sight), got {other:?}"),
        }
    }

    // 11. #9726: sights/9726/联动.zip -> Ready(Sight), bare .blk WITH populated matchExpClass
    {
        let path = sample_path("sights/9726/联动.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sight,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Sight {
                    suggested_scope,
                    missing_match_exp_class,
                    ..
                } = &variants[0].metadata
                {
                    assert_eq!(*suggested_scope, SightScope::AllTanks);
                    assert!(
                        !*missing_match_exp_class,
                        "#9726 has matchExpClass and should NOT warn"
                    );
                } else {
                    panic!("#9726 expected Sight metadata");
                }
            }
            other => panic!("#9726 expected Ready(Sight), got {other:?}"),
        }
    }

    // 12. #2035: sights/2035/UserSights.zip -> Ready(Sight), UserSights/<target>/ structure
    {
        let path = sample_path("sights/2035/UserSights.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sight,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Sight {
                    has_usersights_structure,
                    vehicle_targets,
                    blk_files,
                    ..
                } = &variants[0].metadata
                {
                    assert!(*has_usersights_structure);
                    assert!(vehicle_targets.len() > 10);
                    assert!(blk_files.len() > 50);
                } else {
                    panic!("#2035 expected Sight metadata");
                }
            }
            other => panic!("#2035 expected Ready(Sight), got {other:?}"),
        }
    }

    // 13. #7706: 松松的瞄具2026.10.23.rar -> RAR4 Solid! 4103 .blks + stripped `点我安装.exe`!
    {
        let path = sample_path("sights/7706/松松的瞄具2026.10.23.rar").unwrap();
        let res = sniff_path(&path).unwrap();
        assert_eq!(res.format, ArchiveFormat::Rar);
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Sight,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Sight {
                    has_usersights_structure,
                    blk_files,
                    ..
                } = &variants[0].metadata
                {
                    assert!(
                        *has_usersights_structure,
                        "#7706 uses Usersights/ structure"
                    );
                    assert!(
                        blk_files.len() >= 4000,
                        "#7706 expected ~4103 .blks, got {}",
                        blk_files.len()
                    );
                } else {
                    panic!("#7706 expected Sight metadata");
                }
            }
            other => panic!("#7706 expected Ready(Sight), got {other:?}"),
        }
        assert!(
            res.warnings.iter().any(|w| matches!(
                w,
                SniffWarning::StrippedExecutables { files }
                    if files.iter().any(|f| f.ends_with(".exe"))
            )),
            "#7706 must strip and warn about 点我安装.exe, got warnings={:?}",
            res.warnings
        );
    }

    // 14. #7701: 现实名称新改进汉化2.59.0.73.zip -> Ready(Localization), Paradigm A
    {
        let path = sample_path("loc_ui/7701/现实名称新改进汉化2.59.0.73.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Localization,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Localization {
                    paradigm,
                    modular_blk_files,
                    ..
                } = &variants[0].metadata
                {
                    assert_eq!(*paradigm, LocParadigm::ModularBlkOverlay);
                    assert_eq!(modular_blk_files.len(), 14);
                } else {
                    panic!("#7701 expected Localization metadata");
                }
            }
            other => panic!("#7701 expected Ready(Localization), got {other:?}"),
        }
    }

    // 15. #8730: 2026.11.17.zip -> Ready(Localization), Paradigm A + unreferenced CSV warning
    {
        let path = sample_path("loc_ui/8730/2026.11.17.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Localization,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Localization {
                    paradigm,
                    modular_blk_files,
                    ..
                } = &variants[0].metadata
                {
                    assert_eq!(*paradigm, LocParadigm::ModularBlkOverlay);
                    assert_eq!(modular_blk_files.len(), 13);
                } else {
                    panic!("#8730 expected Localization metadata");
                }
            }
            other => panic!("#8730 expected Ready(Localization), got {other:?}"),
        }
        assert!(
            res.warnings
                .iter()
                .any(|w| matches!(w, SniffWarning::UnreferencedLocCsvs { .. }))
        );
    }

    // 16. #8640: KACh.zip -> Ready(Localization), Paradigm C, 2 mutually exclusive variants!
    {
        let path = sample_path("loc_ui/8640/KACh.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Localization,
                variants,
                mutually_exclusive,
            } => {
                assert!(
                    *mutually_exclusive,
                    "#8640 variants must be mutually exclusive"
                );
                assert_eq!(variants.len(), 2);
                for v in variants {
                    if let VariantMetadata::Localization {
                        paradigm,
                        target_csv_files,
                        ..
                    } = &v.metadata
                    {
                        assert_eq!(*paradigm, LocParadigm::MultiVariantCsv);
                        assert_eq!(target_csv_files, &vec!["units.csv".to_string()]);
                    } else {
                        panic!("#8640 expected Localization metadata");
                    }
                }
            }
            other => panic!("#8640 expected Ready(Localization), got {other:?}"),
        }
    }

    // 17. #9444: 自定义文本.zip -> Ready(Localization), Paradigm B (`menu.csv`)
    {
        let path = sample_path("loc_ui/9444/自定义文本.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Localization,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Localization {
                    paradigm,
                    target_csv_files,
                    ..
                } = &variants[0].metadata
                {
                    assert_eq!(*paradigm, LocParadigm::FullCsvReplacement);
                    assert_eq!(target_csv_files, &vec!["menu.csv".to_string()]);
                } else {
                    panic!("#9444 expected Localization metadata");
                }
            }
            other => panic!("#9444 expected Ready(Localization), got {other:?}"),
        }
    }

    // 18. #9603: 莉莉丝文本包v1.0.zip -> Nested ZIP! Paradigm D (`pack.json` + CSVs)
    {
        let path = sample_path("loc_ui/9603/莉莉丝文本包v1.0.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        assert!(
            res.warnings
                .iter()
                .any(|w| matches!(w, SniffWarning::UnwrappedNestedArchive { .. })),
            "#9603 must unwrap single-level nested archive"
        );
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Localization,
                variants,
                ..
            } => {
                assert_eq!(variants.len(), 1);
                if let VariantMetadata::Localization {
                    paradigm,
                    pack_json_name,
                    pack_json_kind,
                    ..
                } = &variants[0].metadata
                {
                    assert_eq!(*paradigm, LocParadigm::PackJsonBundle);
                    assert_eq!(pack_json_name.as_deref(), Some("莉莉丝"));
                    assert_eq!(pack_json_kind.as_deref(), Some("patch"));
                } else {
                    panic!("#9603 expected Localization metadata");
                }
            }
            other => panic!("#9603 expected Ready(Localization), got {other:?}"),
        }
    }

    // 19. #9211: WT_更好的8111_MIG23MLD单推人.zip -> Rejected(ExecutableOnly)!
    {
        let path = sample_path("loc_ui/9211/WT_更好的8111_MIG23MLD单推人.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        assert!(
            matches!(
                res.outcome,
                SniffOutcome::Rejected(RejectedReason::ExecutableOnly { .. })
            ),
            "#9211 expected Rejected(ExecutableOnly), got {:?}",
            res.outcome
        );
    }

    // 20. #9069: Testsite.zip -> Ready(Hangar) with entry_blk + sibling mission_blk!
    {
        let path = sample_path("hangar/9069/Testsite.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Hangar,
                variants,
                mutually_exclusive,
            } => {
                assert!(!mutually_exclusive);
                assert_eq!(variants.len(), 1);
                match &variants[0].metadata {
                    VariantMetadata::Hangar {
                        entry_blk,
                        mission_blk,
                        has_custom_content,
                        file_count,
                    } => {
                        assert_eq!(entry_blk, "testsite_hangar.blk");
                        assert_eq!(mission_blk.as_deref(), Some("testsite_hangar_mission.blk"));
                        assert!(!has_custom_content);
                        assert_eq!(*file_count, 2);
                    }
                    other => panic!("#9069 expected Hangar metadata, got {other:?}"),
                }
            }
            other => panic!("#9069 expected Ready(Hangar), got {other:?}"),
        }
    }

    // 21. #3133: block_island_v2.rar (RAR5!) -> Ready(Hangar) with custom content/pkg_local/!
    {
        let path = sample_path("hangar/3133/block_island_v2.rar").unwrap();
        let res = sniff_path(&path).unwrap();
        assert_eq!(res.format, ArchiveFormat::Rar);
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Hangar,
                variants,
                mutually_exclusive,
            } => {
                assert!(!mutually_exclusive);
                assert_eq!(variants.len(), 1);
                match &variants[0].metadata {
                    VariantMetadata::Hangar {
                        entry_blk,
                        mission_blk,
                        has_custom_content,
                        file_count,
                    } => {
                        assert_eq!(entry_blk, "island_block_v2.blk");
                        assert_eq!(*mission_blk, None);
                        assert!(*has_custom_content);
                        assert_eq!(*file_count, 5);
                    }
                    other => panic!("#3133 expected Hangar metadata, got {other:?}"),
                }
            }
            other => panic!("#3133 expected Ready(Hangar), got {other:?}"),
        }
    }

    // 22. #7190: NazisDownfall.zip -> Ready(Mission) with 3 BLKs + usr_NazisDownfall.csv!
    {
        let path = sample_path("mission/7190/NazisDownfall.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Mission,
                variants,
                mutually_exclusive,
            } => {
                assert!(!mutually_exclusive);
                assert_eq!(variants.len(), 1);
                match &variants[0].metadata {
                    VariantMetadata::Mission {
                        mission_blks,
                        has_loc_csv,
                        has_custom_content,
                        file_count,
                    } => {
                        assert_eq!(mission_blks.len(), 3);
                        assert!(mission_blks.iter().any(|b| b == "NazisDownfall.blk"));
                        assert!(*has_loc_csv);
                        assert!(!has_custom_content);
                        assert_eq!(*file_count, 4);
                    }
                    other => panic!("#7190 expected Mission metadata, got {other:?}"),
                }
            }
            other => panic!("#7190 expected Ready(Mission), got {other:?}"),
        }
    }

    // 23. #677: TankPolygon+Update+Pack+2.1.2.zip -> Ready(Mission) with 703 BLKs + usr_*.csv!
    {
        let path = sample_path("testdrive/677/TankPolygon+Update+Pack+2.1.2.zip").unwrap();
        let res = sniff_path(&path).unwrap();
        match &res.outcome {
            SniffOutcome::Ready {
                kind: ModKind::Mission,
                variants,
                mutually_exclusive,
            } => {
                assert!(!mutually_exclusive);
                assert_eq!(variants.len(), 1);
                match &variants[0].metadata {
                    VariantMetadata::Mission {
                        mission_blks,
                        has_loc_csv,
                        has_custom_content,
                        file_count,
                    } => {
                        assert_eq!(
                            mission_blks.len(),
                            703,
                            "#677 expected 703 mission .blks, got {}",
                            mission_blks.len()
                        );
                        assert!(*has_loc_csv);
                        assert!(!has_custom_content);
                        assert_eq!(*file_count, 704);
                    }
                    other => panic!("#677 expected Mission metadata, got {other:?}"),
                }
            }
            other => panic!("#677 expected Ready(Mission), got {other:?}"),
        }
    }
}
