use std::path::Path;
use std::time::Instant;

use wingman_blk::{
    BinaryBlkFormat, BlkError, BlkKind, STANDARD_GROUND_MATCH_EXP_CLASSES, TextEncoding,
    classify_blk_bytes, decode_blk_bytes, detect_binary_blk, ensure_sight_match_exp_class,
    extract_vehicle_id_from_skin_filename, parse_blk, parse_blk_bytes, parse_sight_geometry,
    parse_sight_geometry_from_bytes, patch_config_blk, patch_debug_test_localization,
    patch_hangar_blk, patch_localization_blk_tables, patch_root_string, patch_skin_texture_targets,
    patch_sound_enable_mod, read_config_switches, read_root_string, remove_root_key,
};

#[test]
fn detects_binary_blk_signatures_and_nul_bytes() {
    assert_eq!(
        detect_binary_blk(b"\x00BBF\x01\x02"),
        Some(BinaryBlkFormat::Bbf)
    );
    assert_eq!(
        detect_binary_blk(b"\x00BBz\x01\x02"),
        Some(BinaryBlkFormat::Bbz)
    );
    assert_eq!(
        detect_binary_blk(b"sound{\x00enable_mod:b=yes}"),
        Some(BinaryBlkFormat::NulBytes)
    );
    assert!(matches!(
        decode_blk_bytes(b"\x00BBFrest"),
        Err(BlkError::BinaryFile {
            format: BinaryBlkFormat::Bbf
        })
    ));
    assert_eq!(
        classify_blk_bytes(b"\x00BBzpayload", Some("foo.blk")),
        BlkKind::Binary(BinaryBlkFormat::Bbz)
    );
}

#[test]
fn decodes_utf8_utf8_bom_and_gb18030() {
    let plain = decode_blk_bytes(b"name:t=\"user\"\n").expect("utf8");
    assert_eq!(plain.encoding, TextEncoding::Utf8);
    assert_eq!(plain.text, "name:t=\"user\"\n");

    let mut bom_bytes = b"\xEF\xBB\xBF".to_vec();
    bom_bytes.extend_from_slice("name:t=\"中文\"\n".as_bytes());
    let bom = decode_blk_bytes(&bom_bytes).expect("utf8-bom");
    assert_eq!(bom.encoding, TextEncoding::Utf8Bom);
    assert_eq!(bom.text, "name:t=\"中文\"\n");

    // GB18030 encoded Chinese comment ("// 战雷炮镜")
    let (gb_bytes, _, had_err) =
        encoding_rs::GB18030.encode("// 战雷炮镜\nthousandth:t=\"ussr\"\n");
    assert!(!had_err);
    let gb = decode_blk_bytes(&gb_bytes).expect("gb18030");
    assert_eq!(gb.encoding, TextEncoding::Gb18030);
    assert!(gb.text.contains("战雷炮镜"));
    let doc = parse_blk(&gb.text).expect("parse gb18030 blk");
    assert_eq!(
        doc.get_property("thousandth")
            .and_then(|p| p.value.as_str()),
        Some("ussr")
    );
}

#[test]
fn patches_config_blk_losslessly_preserving_comments_and_crlf() {
    let src = concat!(
        "// Player custom config\r\n",
        "forcedLauncher:i=0\r\n",
        "renderer3:t=\"auto\"\r\n",
        "\r\n",
        "graphics{\r\n",
        "  /* keep this comment */\r\n",
        "  anisotropy:i=16\r\n",
        "}\r\n",
        "\r\n",
        "sound{\r\n",
        "  speakerMode:t=\"auto\"\r\n",
        "  // enable_mod:b=yes  <-- commented out must be ignored!\r\n",
        "  enable_mod:b=no // inline note\r\n",
        "}\r\n",
        "\r\n",
        "debug{\r\n",
        "  screenshotAsJpeg:b=yes\r\n",
        "}\r\n",
    );

    let switches_before = read_config_switches(src).expect("read before");
    assert_eq!(switches_before.enable_sound_mod, Some(false));
    assert_eq!(switches_before.test_localization, None);

    let patched = patch_config_blk(src, Some(true), Some(true)).expect("patch");

    // Exact comments and unrelated blocks preserved byte-for-byte.
    assert!(patched.contains("// Player custom config\r\n"));
    assert!(patched.contains("/* keep this comment */\r\n"));
    assert!(patched.contains("// enable_mod:b=yes  <-- commented out must be ignored!\r\n"));
    assert!(patched.contains("enable_mod:b=yes // inline note\r\n"));
    assert!(patched.contains("  screenshotAsJpeg:b=yes\r\n  testLocalization:b=yes\r\n}\r\n"));
    assert!(patched.contains("anisotropy:i=16\r\n"));

    let switches_after = read_config_switches(&patched).expect("read after");
    assert_eq!(switches_after.enable_sound_mod, Some(true));
    assert_eq!(switches_after.test_localization, Some(true));

    // Toggle back off cleanly.
    let toggled_off = patch_sound_enable_mod(&patched, false).expect("disable sound");
    let toggled_off = patch_debug_test_localization(&toggled_off, false).expect("disable loc");
    let switches_off = read_config_switches(&toggled_off).expect("read off");
    assert_eq!(switches_off.enable_sound_mod, Some(false));
    assert_eq!(switches_off.test_localization, Some(false));
}

#[test]
fn creates_missing_blocks_and_handles_single_line_empty_blocks() {
    let minimal = "renderer3:t=\"auto\"\nsound{}\n";
    let patched = patch_config_blk(minimal, Some(true), Some(true)).expect("patch");
    let switches = read_config_switches(&patched).expect("switches");
    assert_eq!(switches.enable_sound_mod, Some(true));
    assert_eq!(switches.test_localization, Some(true));
    assert!(patched.contains("debug{\n  testLocalization:b=yes\n}"));

    let with_hangar =
        patch_root_string(&patched, "hangarBlk", "island_block_v2.blk").expect("hangar");
    let switches2 = read_config_switches(&with_hangar).expect("switches2");
    assert_eq!(switches2.hangar_blk.as_deref(), Some("island_block_v2.blk"));
}

#[test]
fn patches_updates_and_removes_hangar_blk_losslessly() {
    let src = concat!(
        "// Player config header\r\n",
        "forcedLauncher:i=0\r\n",
        "// hangarBlk:t=\"commented_out.blk\"\r\n",
        "renderer3:t=\"auto\"\r\n",
        "\r\n",
        "sound{\r\n",
        "  enable_mod:b=yes\r\n",
        "}\r\n",
    );

    assert_eq!(read_root_string(src, "hangarBlk").unwrap(), None);
    assert_eq!(read_config_switches(src).unwrap().hangar_blk, None);

    // 1. Set hangarBlk when absent.
    let set_one = patch_hangar_blk(src, Some("island_block_v2.blk")).expect("set hangarBlk");
    assert!(set_one.contains("// Player config header\r\n"));
    assert!(set_one.contains("// hangarBlk:t=\"commented_out.blk\"\r\n"));
    assert!(set_one.contains("hangarBlk:t=\"island_block_v2.blk\"\r\n"));
    assert_eq!(
        read_root_string(&set_one, "hangarBlk").unwrap().as_deref(),
        Some("island_block_v2.blk")
    );
    assert_eq!(
        read_config_switches(&set_one)
            .unwrap()
            .hangar_blk
            .as_deref(),
        Some("island_block_v2.blk")
    );

    // 2. Update hangarBlk in place.
    let updated =
        patch_hangar_blk(&set_one, Some("testsite_hangar.blk")).expect("update hangarBlk");
    assert!(!updated.contains("island_block_v2.blk"));
    assert!(updated.contains("hangarBlk:t=\"testsite_hangar.blk\"\r\n"));
    assert!(updated.contains("// hangarBlk:t=\"commented_out.blk\"\r\n"));
    assert!(updated.contains("enable_mod:b=yes\r\n"));
    assert_eq!(
        read_root_string(&updated, "hangarBlk").unwrap().as_deref(),
        Some("testsite_hangar.blk")
    );

    // 3. Remove hangarBlk cleanly -> returns exact original text!
    let removed = patch_hangar_blk(&updated, None).expect("remove hangarBlk");
    assert_eq!(removed, src);
    assert_eq!(read_root_string(&removed, "hangarBlk").unwrap(), None);
    assert_eq!(read_config_switches(&removed).unwrap().hangar_blk, None);

    // 4. Removing again is an exact no-op.
    assert_eq!(remove_root_key(&removed, "hangarBlk").unwrap(), src);
}

#[test]
fn classifies_skin_blk_and_extracts_vehicle_and_textures() {
    let skin_blk = r#"
name:t="user"

replace_tex{
  from:t="ussr_camo_green*"
  to:t="ussr_camo_desert.tga"
}

replace_tex{
  from:t="t_72av_turms_body_c*"
  to:t="t_72av_turms_body.dds"
}

set_tex{
  from:t="t_72av_turms_turret_c*"
  to:t="t_72av_turms_body.dds"
}
"#;

    let kind = classify_blk_bytes(skin_blk.as_bytes(), Some("ussr_t_72av_turms.blk"));
    match kind {
        BlkKind::Skin(info) => {
            assert_eq!(info.name.as_deref(), Some("user"));
            assert_eq!(info.vehicle_id.as_deref(), Some("ussr_t_72av_turms"));
            assert_eq!(info.replacements.len(), 3);
            assert!(!info.replacements[0].is_set_tex);
            assert!(info.replacements[2].is_set_tex);
            assert_eq!(
                info.referenced_textures,
                vec!["ussr_camo_desert.tga", "t_72av_turms_body.dds"]
            );
        }
        other => panic!("expected Skin, got {other:?}"),
    }

    assert_eq!(
        extract_vehicle_id_from_skin_filename("template_j_35/template_j_35.blk").as_deref(),
        Some("j_35")
    );
}

#[test]
fn classifies_localization_blk_and_patches_tables_losslessly() {
    let loc_blk = r#"
default_lang:t="English"

locTable{
  // official
  file:t="%lang/matching.csv"
  file:t="%lang/menu.csv"
  file:t="%lang/units.csv"
  file:t="%lang/NewZh/NewZh_countries.csv"
  file:t="%lang/cnmod/cnmod_units.csv"
}
"#;

    match classify_blk_bytes(loc_blk.as_bytes(), Some("localization.blk")) {
        BlkKind::LocalizationConfig(info) => {
            assert_eq!(info.all_table_paths.len(), 5);
            assert_eq!(
                info.custom_overlay_paths,
                vec!["NewZh/NewZh_countries.csv", "cnmod/cnmod_units.csv"]
            );
        }
        other => panic!("expected LocalizationConfig, got {other:?}"),
    }

    let patched = patch_localization_blk_tables(
        loc_blk,
        &["wingman_mod/custom_units.csv".to_owned()],
        &["NewZh/NewZh_countries.csv".to_owned()],
    )
    .expect("patch locTable");
    assert!(patched.contains("// official"));
    assert!(!patched.contains("NewZh_countries.csv"));
    assert!(patched.contains("file:t=\"%lang/wingman_mod/custom_units.csv\""));
    assert!(patched.contains("file:t=\"%lang/cnmod/cnmod_units.csv\""));
}

#[test]
fn classifies_hangar_and_mission_blk() {
    let hangar = r#"
hangarMission:t="testsite_hangar_mission.blk"
objectSphereDefaultScreenAspectRatio:r = 1.777777
cameraPlanes:p2 = 1.0, 13000.0
level:t = "levels/avg_soviet_range.bin"
"#;
    match classify_blk_bytes(hangar.as_bytes(), Some("testsite_hangar.blk")) {
        BlkKind::Hangar(info) => {
            assert_eq!(
                info.hangar_mission.as_deref(),
                Some("testsite_hangar_mission.blk")
            );
            assert_eq!(info.level.as_deref(), Some("levels/avg_soviet_range.bin"));
        }
        other => panic!("expected Hangar, got {other:?}"),
    }

    let custom_level = r#"
customLevelMap:t="levels\asdasdasdd22.jpg"
mapCoord0:p2 = -42768, -42768
"#;
    assert!(matches!(
        classify_blk_bytes(custom_level.as_bytes(), Some("asdasdasdd22.blk")),
        BlkKind::Hangar(_)
    ));

    let mission = r#"
selected_tag:t=""
bin_dump_file:t=""

mission_settings{
  mission{
    type:t="singleMission"
    level:t="levels/avg_berlin.bin"
  }
}
triggers{}
units{}
"#;
    match classify_blk_bytes(mission.as_bytes(), Some("NazisDownfall.blk")) {
        BlkKind::Mission(info) => {
            assert_eq!(info.mission_type.as_deref(), Some("singleMission"));
            assert_eq!(info.level.as_deref(), Some("levels/avg_berlin.bin"));
            assert!(info.has_triggers);
            assert!(info.has_units);
        }
        other => panic!("expected Mission, got {other:?}"),
    }
}

#[test]
fn parses_sight_geometry_and_handles_large_7000_quad_file_linearly() {
    let mut big = String::from(
        r#"
thousandth:t = "ussr"
crosshairHorVertSize:p2 = 3, 2
crosshairColor:c = 31, 239, 31, 255
drawCentralLineVert:b = no
drawCentralLineHorz:b = yes
fontSizeMult:r = 1.1
lineSizeMult:r = 2

matchExpClass {
  exp_tank:b = yes
  exp_heavy_tank:b = yes
  exp_SPAA:b = no
}

crosshair_distances {
  distance:p3 = 400, 4, 0
  distance:p3 = 800, 8, 0
}

crosshair_hor_ranges {
  range:p2 = -16, 16
  range:p2 = 16, 16
}

drawLines {
  line { line:p4 = 40,16, 40,20; thousandth:b = yes; move:b = no; }
}

drawCircles {
  circle { segment:p2 = 0.0, 360.0; pos:p2 = 0.0, 0.0; diameter:r = 0.5; size:r = 1.5; thousandth:b = yes; }
}

drawTexts {
  text { text:t = "READY"; pos:p2 = -48, -5; align:i = -1; size:r = 1; highlight:b = yes; thousandth:b = yes; }
}

drawQuads {
"#,
    );

    const QUAD_COUNT: usize = 7_000;
    for i in 0..QUAD_COUNT {
        let v = (i as f32) * 0.0001;
        big.push_str(&format!(
            "  quad {{tl:p2={v},{v}; tr:p2={v},0.1; br:p2=0.1,0.1; bl:p2=0.1,{v};}}\n"
        ));
    }
    big.push_str("}\n");

    let start = Instant::now();
    let (doc, _) = parse_blk_bytes(big.as_bytes()).expect("parse large sight");
    let geom = parse_sight_geometry(&doc);
    let elapsed = start.elapsed();

    assert!(
        elapsed.as_secs_f64() < 2.0,
        "7000-quad sight took too long: {elapsed:?}"
    );
    assert_eq!(geom.thousandth_mode.as_deref(), Some("ussr"));
    assert_eq!(geom.match_exp_classes, vec!["exp_tank", "exp_heavy_tank"]);
    assert_eq!(geom.distances.len(), 2);
    assert_eq!(geom.hor_ranges.len(), 2);
    assert_eq!(geom.lines.len(), 1);
    assert_eq!(geom.circles.len(), 1);
    assert_eq!(geom.texts.len(), 1);
    assert_eq!(geom.texts[0].text, "READY");
    assert!(geom.texts[0].highlight);
    assert_eq!(geom.quads.len(), QUAD_COUNT);

    match classify_blk_bytes(big.as_bytes(), Some("sight.blk")) {
        BlkKind::Sight(info) => {
            assert_eq!(info.quad_count, QUAD_COUNT);
            assert_eq!(info.line_count, 1);
            assert_eq!(info.circle_count, 1);
            assert_eq!(info.text_count, 1);
            assert_eq!(info.match_exp_classes, vec!["exp_tank", "exp_heavy_tank"]);
        }
        other => panic!("expected Sight, got {other:?}"),
    }
}

#[test]
fn validates_real_wt_blk_samples_if_present() {
    use std::fs;
    use std::process::Command;

    let samples_root = Path::new(
        r"C:\Users\Lenovo\.gemini\antigravity\brain\4d613b45-2b46-4dbe-be17-8053a3808021\scratch\samples",
    );
    if !samples_root.is_dir() {
        return;
    }

    let tmp_root = std::env::temp_dir().join(format!(
        "wt-wingman-blk-real-samples-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp_root);
    fs::create_dir_all(&tmp_root).unwrap();

    let extract = |archive_rel: &str, sub: &str| -> Option<std::path::PathBuf> {
        let archive = samples_root.join(archive_rel);
        if !archive.is_file() {
            return None;
        }
        let dest = tmp_root.join(sub);
        fs::create_dir_all(&dest).unwrap();
        let status = Command::new("tar")
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&dest)
            .status()
            .ok()?;
        status.success().then_some(dest)
    };

    // 1. Real GB18030 sight #3562
    if let Some(dir) = extract(r"sights\3562\sight22.rar", "sight_3562") {
        let raw = fs::read(dir.join("sight22.blk")).unwrap();
        let (doc, decoded) = parse_blk_bytes(&raw).expect("decode+parse real GB18030 sight");
        assert_eq!(decoded.encoding, TextEncoding::Gb18030);
        assert!(matches!(
            classify_blk_bytes(&raw, Some("sight22.blk")),
            BlkKind::Sight(_)
        ));
        let geom = parse_sight_geometry(&doc);
        assert!(geom.line_size_mult > 0.0);
    }

    // 2. Real 6965-line drawQuads sight #9726
    if let Some(dir) = extract(r"sights\9726\联动.zip", "sight_9726") {
        let raw = fs::read(dir.join("sight.blk")).unwrap();
        let start = Instant::now();
        let geom = parse_sight_geometry_from_bytes(&raw).expect("parse real 9726 sight");
        let elapsed = start.elapsed();
        assert!(elapsed.as_secs_f64() < 2.0, "9726 parse took {elapsed:?}");
        assert!(
            geom.quads.len() > 6_000,
            "expected >6000 quads, got {}",
            geom.quads.len()
        );
        assert_eq!(
            geom.match_exp_classes,
            vec![
                "exp_tank",
                "exp_heavy_tank",
                "exp_tank_destroyer",
                "exp_SPAA"
            ]
        );
    }

    // 3. Real UserSights pack #2035 (74 .blk files)
    if let Some(dir) = extract(r"sights\2035\UserSights.zip", "sight_2035") {
        let mut count = 0usize;
        let mut stack = vec![dir];
        while let Some(cur) = stack.pop() {
            for entry in fs::read_dir(cur).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().and_then(|e| e.to_str()) == Some("blk") {
                    let raw = fs::read(&p).unwrap();
                    let name = p.file_name().and_then(|n| n.to_str());
                    match classify_blk_bytes(&raw, name) {
                        BlkKind::Sight(_) => count += 1,
                        other => panic!("expected Sight for {}, got {other:?}", p.display()),
                    }
                }
            }
        }
        assert_eq!(count, 74);
    }

    // 4. Real localization.blk #7701 (NewZh) and #8730 (cnmod)
    if let Some(dir) = extract(r"loc_ui\7701\现实名称新改进汉化2.59.0.73.zip", "loc_7701")
    {
        let raw = fs::read(dir.join("localization.blk")).unwrap();
        match classify_blk_bytes(&raw, Some("localization.blk")) {
            BlkKind::LocalizationConfig(info) => {
                assert!(
                    info.custom_overlay_paths
                        .iter()
                        .any(|p| p == "NewZh/NewZh_units.csv")
                );
                assert_eq!(info.custom_overlay_paths.len(), 14);
            }
            other => panic!("expected LocalizationConfig for #7701, got {other:?}"),
        }
    }
    if let Some(dir) = extract(r"loc_ui\8730\2026.11.17.zip", "loc_8730") {
        let raw = fs::read(dir.join(r"2026.11.17\lang\localization.blk")).unwrap();
        match classify_blk_bytes(&raw, Some("localization.blk")) {
            BlkKind::LocalizationConfig(info) => {
                assert!(
                    info.custom_overlay_paths
                        .iter()
                        .any(|p| p == "cnmod/cnmod_units.csv")
                );
                assert!(info.custom_overlay_paths.len() >= 13);
            }
            other => panic!("expected LocalizationConfig for #8730, got {other:?}"),
        }
    }

    // 5. Real skins #67 & #9751
    if let Some(dir) = extract(r"skins\67\Mudrock_ddsversion.zip", "skin_67") {
        let raw = fs::read(dir.join("ussr_t_72av_turms.blk")).unwrap();
        match classify_blk_bytes(&raw, Some("ussr_t_72av_turms.blk")) {
            BlkKind::Skin(info) => {
                assert_eq!(info.vehicle_id.as_deref(), Some("ussr_t_72av_turms"));
                assert!(
                    info.referenced_textures
                        .iter()
                        .any(|t| t == "t_72av_turms_body.dds")
                );
            }
            other => panic!("expected Skin for #67, got {other:?}"),
        }
    }
    if let Some(dir) = extract(r"skins\9751\安洁丽娜J35.zip", "skin_9751") {
        let raw = fs::read(dir.join(r"template_j_35\j_35.blk")).unwrap();
        match classify_blk_bytes(&raw, Some("template_j_35/j_35.blk")) {
            BlkKind::Skin(info) => {
                assert_eq!(info.vehicle_id.as_deref(), Some("j_35"));
                assert_eq!(
                    info.referenced_textures,
                    vec!["body_Base_color.dds", "j_35_n.tga"]
                );
            }
            other => panic!("expected Skin for #9751, got {other:?}"),
        }
    }

    // 6. Real hangar #9069 & #3133 and mission #7190
    if let Some(dir) = extract(r"hangar\9069\Testsite.zip", "hangar_9069") {
        let hangar_raw = fs::read(dir.join(r"Testsite\testsite_hangar.blk")).unwrap();
        assert!(matches!(
            classify_blk_bytes(&hangar_raw, Some("testsite_hangar.blk")),
            BlkKind::Hangar(_)
        ));
        let mission_raw = fs::read(dir.join(r"Testsite\testsite_hangar_mission.blk")).unwrap();
        assert!(matches!(
            classify_blk_bytes(&mission_raw, Some("testsite_hangar_mission.blk")),
            BlkKind::Mission(_)
        ));
    }
    if let Some(dir) = extract(r"hangar\3133\block_island_v2.rar", "hangar_3133") {
        let hangar_raw = fs::read(dir.join(r"block_island_v2\island_block_v2.blk")).unwrap();
        assert!(matches!(
            classify_blk_bytes(&hangar_raw, Some("island_block_v2.blk")),
            BlkKind::Hangar(_)
        ));
        let level_raw =
            fs::read(dir.join(r"block_island_v2\content\pkg_local\levels\asdasdasdd22.blk"))
                .unwrap();
        assert!(matches!(
            classify_blk_bytes(&level_raw, Some("asdasdasdd22.blk")),
            BlkKind::Hangar(_)
        ));
    }
    if let Some(dir) = extract(r"mission\7190\NazisDownfall.zip", "mission_7190") {
        let mission_raw = fs::read(dir.join(r"UserMissions\NazisDownfall.blk")).unwrap();
        assert!(matches!(
            classify_blk_bytes(&mission_raw, Some("NazisDownfall.blk")),
            BlkKind::Mission(_)
        ));
    }

    let _ = fs::remove_dir_all(&tmp_root);
}

#[test]
fn ensure_sight_match_exp_class_appends_preserves_comments_and_is_idempotent() {
    let bare_crlf = "// Custom sight header\r\nthousandth:t=\"ussr\"\r\nlineSizeMult:r=1.0\r\n";
    let (patched, changed) = ensure_sight_match_exp_class(bare_crlf).unwrap();
    assert!(changed);
    assert!(patched.starts_with("// Custom sight header\r\n"));
    assert!(patched.contains("matchExpClass{\r\n"));
    assert!(!patched.contains("\n\n")); // Preserves CRLF line endings

    match classify_blk_bytes(patched.as_bytes(), Some("bare.blk")) {
        BlkKind::Sight(info) => {
            assert!(info.has_match_exp_class_block);
            let expected: Vec<String> = STANDARD_GROUND_MATCH_EXP_CLASSES
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            assert_eq!(info.match_exp_classes, expected);
        }
        other => panic!("expected Sight after patching, got {other:?}"),
    }

    // Re-running on already populated sight is a strict no-op.
    let (again, changed_again) = ensure_sight_match_exp_class(&patched).unwrap();
    assert!(!changed_again);
    assert_eq!(again, patched);
}

#[test]
fn ensure_sight_match_exp_class_fills_empty_or_disabled_block_without_clobbering_specific() {
    // 1. Existing specific vehicle entry is left untouched.
    let specific = "thousandth:t=\"nato\"\nmatchExpClass {\n  ussr_t_80u:b = yes\n}\n";
    let (unchanged, changed) = ensure_sight_match_exp_class(specific).unwrap();
    assert!(!changed);
    assert_eq!(unchanged, specific);

    // 2. Empty single-line block gets cleanly populated.
    let empty_block = "thousandth:t=\"real\"\nmatchExpClass{}\n";
    let (filled, changed) = ensure_sight_match_exp_class(empty_block).unwrap();
    assert!(changed);
    match classify_blk_bytes(filled.as_bytes(), Some("empty.blk")) {
        BlkKind::Sight(info) => {
            assert_eq!(info.match_exp_classes.len(), 4);
        }
        other => panic!("expected Sight, got {other:?}"),
    }

    // 3. Block with only `no` flags flips standard entries to `yes`.
    let all_no = "thousandth:t=\"real\"\nmatchExpClass {\n  exp_tank:b = no\n}\n";
    let (fixed, changed) = ensure_sight_match_exp_class(all_no).unwrap();
    assert!(changed);
    match classify_blk_bytes(fixed.as_bytes(), Some("all_no.blk")) {
        BlkKind::Sight(info) => {
            assert_eq!(info.match_exp_classes.len(), 4);
        }
        other => panic!("expected Sight, got {other:?}"),
    }
}

#[test]
fn patch_skin_texture_targets_rewrites_mismatched_extensions_losslessly() {
    let raw = "// Skin manifest\r\nname:t=\"user\"\r\nreplace_tex{\r\n  from:t=\"j_35_c*\"\r\n  to:t=\"j_35_c.tga\"\r\n}\r\nset_tex{\r\n  from:t=\"j_35_n*\"\r\n  to:t=\"j_35_n.dds\"\r\n}\r\n";
    let (patched, count) =
        patch_skin_texture_targets(raw, &[("j_35_c.tga".into(), "j_35_c.dds".into())]).unwrap();
    assert_eq!(count, 1);
    assert!(patched.starts_with("// Skin manifest\r\n"));
    assert!(patched.contains("to:t=\"j_35_c.dds\""));
    assert!(patched.contains("to:t=\"j_35_n.dds\""));
}
