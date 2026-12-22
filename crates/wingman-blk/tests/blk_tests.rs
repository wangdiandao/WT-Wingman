use std::path::Path;
use std::time::Instant;

use wingman_blk::{
    BinaryBlkFormat, BlkError, BlkKind, BlkValue, HangarParamPatch,
    STANDARD_GROUND_MATCH_EXP_CLASSES, SightColor, SightParamPatch, TextEncoding,
    classify_blk_bytes, decode_binary_blk_with_namemap, decode_blk_bytes, detect_binary_blk,
    ensure_sight_match_exp_class, extract_vehicle_id_from_skin_filename, parse_blk,
    parse_blk_bytes, parse_sight_geometry, parse_sight_geometry_from_bytes, patch_config_blk,
    patch_debug_test_localization, patch_hangar_blk, patch_hangar_params,
    patch_localization_blk_tables, patch_mission_player_unit, patch_root_bool, patch_root_color,
    patch_root_f32, patch_root_string, patch_sight_params, patch_skin_texture_targets,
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

#[test]
fn patches_root_f32_color_bool_sight_and_hangar_params_losslessly() {
    let sight_src = concat!(
        "// Custom sight header\r\n",
        "thousandth:t=\"ussr\"\r\n",
        "fontSizeMult:r = 1.0 // keep comment\r\n",
        "crosshairColor:c = 0, 0, 0, 255\r\n",
        "drawCentralLineVert:b = yes\r\n",
    );

    let patched_f32 = patch_root_f32(sight_src, "fontSizeMult", 1.25).unwrap();
    assert!(patched_f32.contains("fontSizeMult:r = 1.25 // keep comment\r\n"));

    let patched_color =
        patch_root_color(&patched_f32, "crosshairColor", [31, 239, 31, 255]).unwrap();
    assert!(patched_color.contains("crosshairColor:c = 31, 239, 31, 255\r\n"));

    let patched_bool = patch_root_bool(&patched_color, "drawCentralLineVert", false).unwrap();
    assert!(patched_bool.contains("drawCentralLineVert:b = no\r\n"));

    // Invalid inputs rejected cleanly.
    assert!(patch_root_f32(sight_src, "", 1.0).is_err());
    assert!(patch_root_f32(sight_src, "fontSizeMult", f32::NAN).is_err());
    assert!(patch_root_color(sight_src, " ", [0, 0, 0, 0]).is_err());
    assert!(patch_root_bool(sight_src, "", true).is_err());

    let sight_patch = SightParamPatch {
        font_size_mult: Some(1.5),
        line_size_mult: Some(2.0),
        crosshair_color: Some([10, 200, 30, 255]),
        crosshair_light_color: Some([255, 64, 64, 255]),
        draw_central_line_vert: Some(false),
        draw_central_line_horz: Some(true),
        draw_sight_mask: Some(true),
    };
    let patched_sight = patch_sight_params(sight_src, &sight_patch).unwrap();
    assert!(patched_sight.starts_with("// Custom sight header\r\n"));
    assert!(patched_sight.contains("// keep comment\r\n"));
    let geom = parse_sight_geometry(&parse_blk(&patched_sight).unwrap());
    assert_eq!(geom.font_size_mult, 1.5);
    assert_eq!(geom.line_size_mult, 2.0);
    assert_eq!(
        geom.crosshair_color,
        Some(SightColor {
            r: 10,
            g: 200,
            b: 30,
            a: 255
        })
    );
    assert_eq!(
        geom.crosshair_light_color,
        Some(SightColor {
            r: 255,
            g: 64,
            b: 64,
            a: 255
        })
    );
    assert!(!geom.draw_central_line_vert);
    assert!(geom.draw_central_line_horz);
    assert!(geom.draw_sight_mask);

    let hangar_src = concat!(
        "// Hangar config\n",
        "hangarMission:t=\"hangar_mission.blk\"\n",
        "dof_near_amount:r=0.2\n",
        "env:t=\"Day\"\n",
    );
    let hangar_patch = HangarParamPatch {
        dof_near_amount: Some(0.0),
        dof_far_amount: Some(0.35),
        env: Some("Night".to_owned()),
        weather: Some("clear".to_owned()),
    };
    let patched_hangar = patch_hangar_params(hangar_src, &hangar_patch).unwrap();
    assert!(patched_hangar.starts_with("// Hangar config\n"));
    let hdoc = parse_blk(&patched_hangar).unwrap();
    assert_eq!(
        hdoc.get_property("dof_near_amount")
            .and_then(|p| p.value.as_f64()),
        Some(0.0)
    );
    assert_eq!(
        hdoc.get_property("dof_far_amount")
            .and_then(|p| p.value.as_f64()),
        Some(0.35)
    );
    assert_eq!(
        hdoc.get_property("env").and_then(|p| p.value.as_str()),
        Some("Night")
    );
    assert_eq!(
        hdoc.get_property("weather").and_then(|p| p.value.as_str()),
        Some("clear")
    );
}

#[test]
fn patches_mission_player_unit_and_extracts_mission_metadata() {
    let mission_src = concat!(
        "// Custom mission\r\n",
        "selected_tag:t=\"\"\r\n",
        "imports{\r\n",
        "  import_record{\r\n",
        "    file:t=\"gameData/missions/templates/base_template.blk\"\r\n",
        "  }\r\n",
        "  import_record{\r\n",
        "    file:t=\"gameData/missions/templates/units_extra.blk\"\r\n",
        "  }\r\n",
        "}\r\n",
        "mission_settings{\r\n",
        "  player{\r\n",
        "    army:i=1\r\n",
        "    wing:t=\"player_squad\"\r\n",
        "  }\r\n",
        "  mission{\r\n",
        "    type:t=\"singleMission\"\r\n",
        "    level:t=\"levels/avg_berlin.bin\"\r\n",
        "    locName:t=\"missions/berlin_custom\"\r\n",
        "  }\r\n",
        "}\r\n",
        "units{\r\n",
        "  squad{\r\n",
        "    name:t=\"player_squad\"\r\n",
        "    member:t=\"armada_01\"\r\n",
        "  }\r\n",
        "  armada{\r\n",
        "    name:t=\"armada_01\"\r\n",
        "    unit_class:t=\"bf-109f-4\" // player aircraft\r\n",
        "  }\r\n",
        "  armada{\r\n",
        "    name:t=\"enemy_01\"\r\n",
        "    unit_class:t=\"spitfire_mk5b\"\r\n",
        "  }\r\n",
        "}\r\n",
        "triggers{}\r\n",
    );

    match classify_blk_bytes(mission_src.as_bytes(), Some("berlin_custom.blk")) {
        BlkKind::Mission(info) => {
            assert_eq!(info.mission_type.as_deref(), Some("singleMission"));
            assert_eq!(info.level.as_deref(), Some("levels/avg_berlin.bin"));
            assert_eq!(info.loc_name.as_deref(), Some("missions/berlin_custom"));
            assert_eq!(info.player_unit_class.as_deref(), Some("bf-109f-4"));
            assert_eq!(
                info.imports,
                vec![
                    "gameData/missions/templates/base_template.blk",
                    "gameData/missions/templates/units_extra.blk",
                ]
            );
            assert!(info.has_triggers);
            assert!(info.has_units);
        }
        other => panic!("expected Mission, got {other:?}"),
    }

    let patched = patch_mission_player_unit(mission_src, "f-16c_block_50").unwrap();
    assert!(patched.starts_with("// Custom mission\r\n"));
    assert!(patched.contains("unit_class:t=\"f-16c_block_50\" // player aircraft\r\n"));
    assert!(patched.contains("unit_class:t=\"spitfire_mk5b\"\r\n"));

    match classify_blk_bytes(patched.as_bytes(), Some("berlin_custom.blk")) {
        BlkKind::Mission(info) => {
            assert_eq!(info.player_unit_class.as_deref(), Some("f-16c_block_50"));
        }
        other => panic!("expected Mission after patch, got {other:?}"),
    }

    assert!(patch_mission_player_unit(mission_src, "  ").is_err());
    assert!(patch_mission_player_unit("mission_settings{}\nunits{}\n", "f-16c").is_err());
}

#[test]
fn skin_set_tex_param_and_vehicle_id_fallback_from_texture_prefix() {
    let skin_blk = r#"
name:t="user"

replace_tex{
  from:t="ussr_camo_green*"
  to:t="custom_camo.dds"
}

replace_tex{
  from:t="ussr_t_80bvm_body_c*"
  to:t="t80_body.dds"
}

set_tex{
  from:t="ussr_t_80bvm_turret_n*"
  to:t="t80_turret_n.dds"
  param:t="tex_normal"
}
"#;

    // Generic filename ("custom.blk") or CJK filename or None falls back to texture prefix.
    for file_name in [Some("custom.blk"), Some("我的涂装.blk"), None] {
        match classify_blk_bytes(skin_blk.as_bytes(), file_name) {
            BlkKind::Skin(info) => {
                assert_eq!(info.vehicle_id.as_deref(), Some("ussr_t_80bvm"));
                assert_eq!(info.replacements.len(), 3);
                assert_eq!(info.replacements[0].param, None);
                assert_eq!(info.replacements[2].param.as_deref(), Some("tex_normal"));
                assert!(info.replacements[2].is_set_tex);
            }
            other => panic!("expected Skin for {file_name:?}, got {other:?}"),
        }
    }
}

#[test]
fn parses_extended_sight_ballistics_rangefinder_and_radial_geometry() {
    let sight_src = r#"
thousandth:t = "nato"
crosshairHorVertSize:p2 = 3.0, 2.0
crosshairDistHorSizeMain:p2 = 0.03, 0.02
crosshairDistHorSizeAdditional:p2 = 0.005, 0.003
distanceCorrectionPos:p2 = -0.25, -0.05

rangefinderHorizontalOffset:r = 5.0
rangefinderVerticalOffset:r = -3.5
rangefinderProgressBarColor1:c = 0, 255, 0, 200
rangefinderProgressBarColor2:c = 255, 0, 0, 200
rangefinderTextScale:r = 0.85
rangefinderUseThousandth:b = yes
rangefinderIgnoreZeroDistance:b = yes
rangefinderDetectAllyOffset:p2 = 4.0, -0.05
rangefinderDetectAllyTextScale:r = 0.75

ballistics {
  bullet {
    bulletType:t = "apds_fs_tungsten_l10_l15_tank"
    bulletType:t = "apds_fs_long_tank"
    speed:r = 1750.0
    mass:r = 4.3
    caliber:r = 0.125
    triggerGroup:t = "primary"
    crosshair_distances {
      distance:p3 = 400, 4, 0.02
      distance:p2 = 800, 8
    }
  }
}

drawLines {
  line {
    line:p4 = 0, -5, 0, -10
    thousandth:b = yes
    move:b = yes
    radial:b = yes
    moveRadial:b = yes
    radialCenter:p2 = 0.5, -0.5
    radialAngle:r = 45.0
  }
}

drawQuads {
  quad {
    tl:p2 = -1, 1
    tr:p2 = 1, 1
    br:p2 = 1, -1
    bl:p2 = -1, -1
    radial:b = yes
    move_radial:b = no
    center:p2 = 0.0, 2.0
    radial_angle:r = -30.0
  }
}
"#;

    let geom = parse_sight_geometry_from_bytes(sight_src.as_bytes()).unwrap();
    assert_eq!(geom.crosshair_dist_hor_size_main, Some([0.03, 0.02]));
    assert_eq!(
        geom.crosshair_dist_hor_size_additional,
        Some([0.005, 0.003])
    );
    assert_eq!(geom.distance_correction_pos, Some([-0.25, -0.05]));

    let rf = geom.rangefinder.as_ref().expect("rangefinder config");
    assert_eq!(rf.horizontal_offset, Some(5.0));
    assert_eq!(rf.vertical_offset, Some(-3.5));
    assert_eq!(
        rf.progress_bar_color1,
        Some(SightColor {
            r: 0,
            g: 255,
            b: 0,
            a: 200
        })
    );
    assert_eq!(
        rf.progress_bar_color2,
        Some(SightColor {
            r: 255,
            g: 0,
            b: 0,
            a: 200
        })
    );
    assert_eq!(rf.text_scale, Some(0.85));
    assert_eq!(rf.use_thousandth, Some(true));
    assert_eq!(rf.ignore_zero_distance, Some(true));
    assert_eq!(rf.detect_ally_offset, Some([4.0, -0.05]));
    assert_eq!(rf.detect_ally_scale, Some(0.75));

    assert_eq!(geom.ballistics.len(), 1);
    let b = &geom.ballistics[0];
    assert_eq!(
        b.bullet_types,
        vec!["apds_fs_tungsten_l10_l15_tank", "apds_fs_long_tank"]
    );
    assert_eq!(b.speed, Some(1750.0));
    assert_eq!(b.mass, Some(4.3));
    assert_eq!(b.caliber, Some(0.125));
    assert_eq!(b.trigger_group.as_deref(), Some("primary"));
    assert_eq!(b.distances.len(), 2);
    assert_eq!(b.distances[0].distance, 400.0);
    assert_eq!(b.distances[0].label, Some(4.0));
    assert_eq!(b.distances[0].width_override, Some(0.02));

    assert_eq!(geom.lines.len(), 1);
    assert!(geom.lines[0].radial);
    assert!(geom.lines[0].move_radial);
    assert_eq!(geom.lines[0].center, Some([0.5, -0.5]));
    assert_eq!(geom.lines[0].radial_angle, Some(45.0));

    assert_eq!(geom.quads.len(), 1);
    assert!(geom.quads[0].radial);
    assert!(!geom.quads[0].move_radial);
    assert_eq!(geom.quads[0].center, Some([0.0, 2.0]));
    assert_eq!(geom.quads[0].radial_angle, Some(-30.0));
}

fn write_uleb128(buf: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn wrap_zstd_raw_frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]); // Zstd magic
    // Frame_Header_Descriptor: Single_Segment=1 (0x20), FCS_Flag=2 (4-byte FCS, 0x80) -> 0xA0
    out.push(0xA0);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    // Single Raw_Block (type=0), last_block=1
    let hdr = 1u32 | ((payload.len() as u32) << 3);
    out.push((hdr & 0xFF) as u8);
    out.push(((hdr >> 8) & 0xFF) as u8);
    out.push(((hdr >> 16) & 0xFF) as u8);
    out.extend_from_slice(payload);
    out
}

fn build_sample_modern_sight_payload(include_names: bool) -> (Vec<u8>, Vec<String>) {
    let names = vec![
        "thousandth".to_owned(),     // 0
        "crosshairColor".to_owned(), // 1
        "fontSizeMult".to_owned(),   // 2
        "drawLines".to_owned(),      // 3
        "line".to_owned(),           // 4
        "move".to_owned(),           // 5
        "ussr".to_owned(),           // 6
    ];

    let mut payload = Vec::new();
    if include_names {
        write_uleb128(&mut payload, names.len() as u32);
        let mut name_bytes = Vec::new();
        for n in &names {
            name_bytes.extend_from_slice(n.as_bytes());
            name_bytes.push(0);
        }
        write_uleb128(&mut payload, name_bytes.len() as u32);
        payload.extend_from_slice(&name_bytes);
    }

    // Complex data: Point4 for line (16 bytes at offset 0)
    let mut complex = Vec::new();
    for v in [1.0f32, 2.0, 3.0, 4.0] {
        complex.extend_from_slice(&v.to_le_bytes());
    }

    // 3 blocks: root (0), drawLines (1), line (2)
    // 5 params: root has 3 (thousandth, crosshairColor, fontSizeMult), drawLines has 0, line has 2 (line:p4, move:b)
    write_uleb128(&mut payload, 3); // blocks_count
    write_uleb128(&mut payload, 5); // params_count
    write_uleb128(&mut payload, complex.len() as u32);
    payload.extend_from_slice(&complex);

    // Param 0: thousandth:t = "ussr" (name_id=0, type=1 STRING, val = 0x8000_0000 | 6)
    payload.extend_from_slice(&(1u32 << 24).to_le_bytes());
    payload.extend_from_slice(&(0x8000_0000u32 | 6).to_le_bytes());

    // Param 1: crosshairColor:c = RGBA(31, 239, 31, 255) -> E3DCOLOR BGRA [31, 239, 31, 255]
    let e3d = u32::from_le_bytes([31, 239, 31, 255]);
    payload.extend_from_slice(&(1u32 | (10u32 << 24)).to_le_bytes());
    payload.extend_from_slice(&e3d.to_le_bytes());

    // Param 2: fontSizeMult:r = 1.25 (name_id=2, type=3 REAL)
    payload.extend_from_slice(&(2u32 | (3u32 << 24)).to_le_bytes());
    payload.extend_from_slice(&1.25f32.to_bits().to_le_bytes());

    // Param 3: line:p4 = 1,2,3,4 (name_id=4, type=6 POINT4, offset=0)
    payload.extend_from_slice(&(4u32 | (6u32 << 24)).to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());

    // Param 4: move:b = yes (name_id=5, type=9 BOOL, val=1)
    payload.extend_from_slice(&(5u32 | (9u32 << 24)).to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes());

    // Block 0 (root): name_id=0, params=3, children=1, first_child=1
    write_uleb128(&mut payload, 0);
    write_uleb128(&mut payload, 3);
    write_uleb128(&mut payload, 1);
    write_uleb128(&mut payload, 1);

    // Block 1 (drawLines): name_id=3+1=4, params=0, children=1, first_child=2
    write_uleb128(&mut payload, 4);
    write_uleb128(&mut payload, 0);
    write_uleb128(&mut payload, 1);
    write_uleb128(&mut payload, 2);

    // Block 2 (line): name_id=4+1=5, params=2, children=0
    write_uleb128(&mut payload, 5);
    write_uleb128(&mut payload, 2);
    write_uleb128(&mut payload, 0);

    (payload, names)
}

#[test]
fn decodes_binary_fat_slim_bbf3_and_zstd_blk_transparently() {
    // 1. Fat (0x01) binary sight
    let (fat_payload, names) = build_sample_modern_sight_payload(true);
    let mut fat_bytes = vec![0x01];
    fat_bytes.extend_from_slice(&fat_payload);

    assert_eq!(detect_binary_blk(&fat_bytes), Some(BinaryBlkFormat::Fat));
    let (doc, meta) = parse_blk_bytes(&fat_bytes).expect("parse Fat binary blk");
    assert_eq!(meta.encoding, TextEncoding::Binary(BinaryBlkFormat::Fat));
    assert_eq!(
        doc.get_property("thousandth")
            .and_then(|p| p.value.as_str()),
        Some("ussr")
    );
    assert!(matches!(
        classify_blk_bytes(&fat_bytes, Some("binary_sight.blk")),
        BlkKind::Sight(ref info) if info.line_count == 1 && info.thousandth.as_deref() == Some("ussr")
    ));
    let geom = parse_sight_geometry_from_bytes(&fat_bytes).expect("sight geom from Fat binary");
    assert_eq!(geom.thousandth_mode.as_deref(), Some("ussr"));
    assert_eq!(geom.font_size_mult, 1.25);
    assert_eq!(
        geom.crosshair_color,
        Some(SightColor {
            r: 31,
            g: 239,
            b: 31,
            a: 255
        })
    );
    assert_eq!(geom.lines.len(), 1);
    assert_eq!(geom.lines[0].start, [1.0, 2.0]);
    assert_eq!(geom.lines[0].end, [3.0, 4.0]);
    assert!(geom.lines[0].move_with_gun);

    // 2. Fat Zstd-framed (0x02 + raw Zstd block)
    let mut fat_zstd = vec![0x02];
    fat_zstd.extend_from_slice(&wrap_zstd_raw_frame(&fat_payload));
    assert_eq!(detect_binary_blk(&fat_zstd), Some(BinaryBlkFormat::Fat));
    let geom_zstd = parse_sight_geometry_from_bytes(&fat_zstd).expect("sight geom from Fat Zstd");
    assert_eq!(geom_zstd.lines.len(), 1);

    // 3. Slim (0x03) with external NameMap
    let (slim_payload, _) = build_sample_modern_sight_payload(false);
    let mut slim_bytes = vec![0x03];
    slim_bytes.extend_from_slice(&slim_payload);
    assert_eq!(detect_binary_blk(&slim_bytes), Some(BinaryBlkFormat::Slim));
    let slim_doc =
        decode_binary_blk_with_namemap(&slim_bytes, Some(&names)).expect("decode Slim with names");
    assert_eq!(
        slim_doc
            .get_property("thousandth")
            .and_then(|p| p.value.as_str()),
        Some("ussr")
    );
    // Standalone Slim without NameMap still decodes into placeholder names without failing.
    let (slim_fallback, _) = parse_blk_bytes(&slim_bytes).expect("decode Slim standalone");
    assert_eq!(slim_fallback.properties().count(), 3);

    // 4. BBF3 (\x00BBF version 3) binary skin
    let mut bbf3 = Vec::new();
    bbf3.extend_from_slice(b"\x00BBF");
    bbf3.extend_from_slice(&3u32.to_le_bytes()); // version 3
    let bbf_names = ["name", "replace_tex", "from", "to", "count"];
    bbf3.extend_from_slice(&(bbf_names.len() as u32).to_le_bytes());
    for n in bbf_names {
        bbf3.extend_from_slice(&(n.len() as u16).to_le_bytes());
        bbf3.extend_from_slice(n.as_bytes());
    }
    // Root: 2 params ("name", "count"), 1 child block ("replace_tex")
    bbf3.extend_from_slice(&2u16.to_le_bytes());
    bbf3.extend_from_slice(&1u16.to_le_bytes());
    // name:t = "user"
    bbf3.extend_from_slice(&(1u32 << 24).to_le_bytes());
    bbf3.extend_from_slice(&4u16.to_le_bytes());
    bbf3.extend_from_slice(b"user");
    // count:i = 42
    bbf3.extend_from_slice(&(4u32 | (2u32 << 24)).to_le_bytes());
    bbf3.extend_from_slice(&42i32.to_le_bytes());
    // child block: replace_tex (name_id=1), 2 params, 0 child blocks
    bbf3.extend_from_slice(&1u32.to_le_bytes());
    bbf3.extend_from_slice(&2u16.to_le_bytes());
    bbf3.extend_from_slice(&0u16.to_le_bytes());
    // from:t = "f_16c_c*"
    bbf3.extend_from_slice(&(2u32 | (1u32 << 24)).to_le_bytes());
    bbf3.extend_from_slice(&8u16.to_le_bytes());
    bbf3.extend_from_slice(b"f_16c_c*");
    // to:t = "f_16c.dds"
    bbf3.extend_from_slice(&(3u32 | (1u32 << 24)).to_le_bytes());
    bbf3.extend_from_slice(&9u16.to_le_bytes());
    bbf3.extend_from_slice(b"f_16c.dds");

    assert_eq!(detect_binary_blk(&bbf3), Some(BinaryBlkFormat::Bbf));
    let (bbf_doc, bbf_meta) = parse_blk_bytes(&bbf3).expect("parse BBF3");
    assert_eq!(
        bbf_meta.encoding,
        TextEncoding::Binary(BinaryBlkFormat::Bbf)
    );
    assert_eq!(
        bbf_doc.get_property("count").map(|p| &p.value),
        Some(&BlkValue::Int(42))
    );
    match classify_blk_bytes(&bbf3, Some("custom.blk")) {
        BlkKind::Skin(info) => {
            assert_eq!(info.name.as_deref(), Some("user"));
            assert_eq!(info.vehicle_id.as_deref(), Some("f_16c"));
            assert_eq!(info.referenced_textures, vec!["f_16c.dds"]);
        }
        other => panic!("expected Skin from BBF3, got {other:?}"),
    }

    // 5. Unsupported compressed Zstd block (block_type=2) & Slim Zstd Dict (0x05) fall back cleanly.
    let compressed_zstd = vec![
        0x28, 0xB5, 0x2F, 0xFD, // Zstd magic
        0x20, // FHD: single segment, 1-byte FCS
        0x10, // FCS = 16
        0x05, 0x00, 0x00, // last_block=1, block_type=2 (Compressed_Block)
    ];
    assert_eq!(
        detect_binary_blk(&compressed_zstd),
        Some(BinaryBlkFormat::Zstd)
    );
    assert!(matches!(
        parse_blk_bytes(&compressed_zstd),
        Err(BlkError::BinaryFile {
            format: BinaryBlkFormat::Zstd
        })
    ));
    assert_eq!(
        classify_blk_bytes(&compressed_zstd, Some("compressed.blk")),
        BlkKind::Binary(BinaryBlkFormat::Zstd)
    );

    let slim_dict = vec![0x05, 0x28, 0xB5, 0x2F, 0xFD, 0x00];
    assert_eq!(
        classify_blk_bytes(&slim_dict, Some("dict.blk")),
        BlkKind::Binary(BinaryBlkFormat::Slim)
    );
}
