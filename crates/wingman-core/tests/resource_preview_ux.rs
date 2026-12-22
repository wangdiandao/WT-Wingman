use std::fs;
use std::path::Path;

use tempfile::TempDir;
use wingman_core::{
    CommitImportOptions, CoreError, DataPaths, DuplicateMatchReason, ModKind, SightScope,
    SoundDomainTag, WingmanCore, classify_bank_domain, thumb_rel_path,
};
use wingman_sys::MockProcessChecker;

fn make_minimal_png(width: u32, height: u32) -> Vec<u8> {
    // Build a valid uncompressed PNG via raw chunks (no dev-dependency on `image` needed in wingman-core).
    // Minimal 24-bit RGB PNG using zlib stored blocks (for small dimensions <= 64).
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }
    fn adler32(data: &[u8]) -> u32 {
        let mut s1 = 1u32;
        let mut s2 = 0u32;
        for &b in data {
            s1 = (s1 + u32::from(b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        (s2 << 16) | s1
    }
    fn push_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(data);
        let mut crc_in = Vec::with_capacity(4 + data.len());
        crc_in.extend_from_slice(chunk_type);
        crc_in.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }

    let mut raw_scanlines = Vec::new();
    for y in 0..height {
        raw_scanlines.push(0u8); // filter type 0 (None)
        for x in 0..width {
            raw_scanlines.push(((x * 7) % 256) as u8);
            raw_scanlines.push(((y * 11) % 256) as u8);
            raw_scanlines.push(180u8);
        }
    }

    // Wrap raw_scanlines in uncompressed zlib stored blocks
    let mut zlib = Vec::new();
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < raw_scanlines.len() {
        let chunk_len = (raw_scanlines.len() - offset).min(65535);
        let is_final = offset + chunk_len >= raw_scanlines.len();
        zlib.push(u8::from(is_final));
        let len16 = chunk_len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw_scanlines[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    zlib.extend_from_slice(&adler32(&raw_scanlines).to_be_bytes());

    let mut png = Vec::new();
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

fn make_uncompressed_rgba_dds(width: u32, height: u32) -> Vec<u8> {
    let mut buf = vec![0u8; 128 + (width as usize * height as usize * 4)];
    buf[0..4].copy_from_slice(b"DDS ");
    buf[4..8].copy_from_slice(&124u32.to_le_bytes());
    buf[8..12].copy_from_slice(&(0x1u32 | 0x2 | 0x4 | 0x1000).to_le_bytes());
    buf[12..16].copy_from_slice(&height.to_le_bytes());
    buf[16..20].copy_from_slice(&width.to_le_bytes());
    buf[76..80].copy_from_slice(&32u32.to_le_bytes());
    buf[80..84].copy_from_slice(&(0x40u32 | 0x1).to_le_bytes());
    buf[88..92].copy_from_slice(&32u32.to_le_bytes());
    buf[92..96].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
    buf[96..100].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
    buf[100..104].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
    buf[104..108].copy_from_slice(&0xFF00_0000u32.to_le_bytes());
    for px in buf[128..].as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[40, 120, 210, 255]);
    }
    buf
}

fn make_mock_wt_root(root: &Path) {
    fs::create_dir_all(root.join("win64")).unwrap();
    fs::write(root.join("win64/aces.exe"), b"MZ").unwrap();
    fs::create_dir_all(root.join("content")).unwrap();
    fs::write(root.join("content/pkg_main.ver"), "2.65.0.10\n").unwrap();
    fs::write(
        root.join("config.blk"),
        "sound{\n  enable_mod:b=no\n}\ndebug{\n  testLocalization:b=no\n}\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("lang")).unwrap();
    fs::write(
        root.join("lang/localization.blk"),
        "locTable{\r\n  file:t=\"%lang/menu.csv\"\r\n}\r\n",
    )
    .unwrap();
    fs::write(
        root.join("lang/menu.csv"),
        "\"<ID|readonly|noverify>\";\"English\";\"Chinese\"\r\n\"mainmenu/ok\";\"OK\";\"确定\"\r\n",
    )
    .unwrap();
}

#[test]
fn preview_lifecycle_metadata_dds_fallback_and_cleanup() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    make_mock_wt_root(&wt_root);
    let data_paths = DataPaths::from_root(tmp.path().join("Data"));

    let mut core =
        WingmanCore::open_with_process_checker(data_paths.clone(), MockProcessChecker::idle())
            .unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    let ps = core.create_playset("Combat").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    // 1. Create a skin directory with a bundled `preview.png` and an uncompressed DDS texture
    let src_skin = tmp.path().join("F16_Custom");
    fs::create_dir_all(&src_skin).unwrap();
    fs::write(
        src_skin.join("f_16c.blk"),
        "name:t=\"user\"\nreplace_tex{\n  from:t=\"f_16c_c*\"\n  to:t=\"f_16c_c.dds\"\n}\n",
    )
    .unwrap();
    fs::write(
        src_skin.join("f_16c_c.dds"),
        make_uncompressed_rgba_dds(64, 32),
    )
    .unwrap();
    fs::write(src_skin.join("preview.png"), make_minimal_png(48, 24)).unwrap();

    // Sniff exposes bundled preview_bytes before commit
    let sniffed = core.sniff_path(&src_skin).unwrap();
    assert!(sniffed.preview_bytes.is_some());
    assert!(sniffed.existing_matches.is_empty());

    // Commit auto-saves preview into <data_root>/previews/skins/<id>.webp + .thumb.webp
    let committed = core
        .commit_import(
            &sniffed,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap();
    let skin_id = committed.import_report.imported[0].id().to_owned();

    let snap = core.snapshot();
    let item = snap
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin_id)
        .unwrap();
    assert_eq!(item.preview_dimensions, Some([48, 24]));
    assert!(item.preview_path.as_ref().is_some_and(|p| p.is_file()));
    assert!(item.thumb_path.as_ref().is_some_and(|p| p.is_file()));
    assert_eq!(item.dds_summary.as_deref(), Some("64×32 · RGBA32"));
    // Preview lives under data_root/previews, NEVER inside <WT_ROOT>
    assert!(
        item.preview_path
            .as_ref()
            .unwrap()
            .starts_with(data_paths.previews_dir())
    );
    assert!(!wt_root.join("previews").exists());

    // 2. Favorite, tags, and source URL
    core.set_mod_favorite(ModKind::Skin, &skin_id, true)
        .unwrap();
    core.set_mod_tags(
        ModKind::Skin,
        &skin_id,
        vec!["  4K ".into(), "anime".into(), "4k".into(), "".into()],
    )
    .unwrap();
    core.set_mod_source_url(
        ModKind::Skin,
        &skin_id,
        Some(" https://live.warthunder.com/post/42/en/ ".into()),
    )
    .unwrap();
    assert!(
        core.set_mod_source_url(ModKind::Skin, &skin_id, Some("ftp://bad.local".into()))
            .is_err()
    );

    let snap = core.snapshot();
    let item = snap
        .skins
        .items
        .iter()
        .find(|i| i.record.id == skin_id)
        .unwrap();
    assert!(item.record.favorite);
    assert_eq!(item.record.tags, vec!["4K", "anime"]);
    assert_eq!(
        item.record.source_url.as_deref(),
        Some("https://live.warthunder.com/post/42/en/")
    );

    // 3. Clear preview & regenerate from DDS texture
    let old_preview_file = item.preview_path.clone().unwrap();
    let old_thumb_file = item.thumb_path.clone().unwrap();
    core.clear_mod_preview(ModKind::Skin, &skin_id).unwrap();
    assert!(!old_preview_file.exists());
    assert!(!old_thumb_file.exists());
    assert!(
        core.snapshot()
            .skins
            .items
            .iter()
            .find(|i| i.record.id == skin_id)
            .unwrap()
            .preview_path
            .is_none()
    );

    let dds_saved = core.generate_skin_dds_preview(&skin_id).unwrap();
    assert_eq!(dds_saved.dimensions, [64, 32]);
    assert!(
        data_paths
            .preview_file(&dds_saved.rel_path)
            .unwrap()
            .is_file()
    );

    // 4. Set preview from path and bytes
    let custom_cover = tmp.path().join("custom_cover.png");
    fs::write(&custom_cover, make_minimal_png(30, 40)).unwrap();
    let from_path = core
        .set_mod_preview_from_path(ModKind::Skin, &skin_id, &custom_cover)
        .unwrap();
    assert_eq!(from_path.dimensions, [30, 40]);

    let from_bytes = core
        .set_mod_preview_bytes(ModKind::Skin, &skin_id, &make_minimal_png(50, 20))
        .unwrap();
    assert_eq!(from_bytes.dimensions, [50, 20]);

    // 5. Removing the mod also removes both main preview and thumbnail from disk
    let saved_main = data_paths.preview_file(&from_bytes.rel_path).unwrap();
    let saved_thumb = data_paths
        .preview_file(&thumb_rel_path(&from_bytes.rel_path))
        .unwrap();
    assert!(saved_main.is_file());
    assert!(saved_thumb.is_file());

    core.remove_mod_from_library(ModKind::Skin, &skin_id)
        .unwrap();
    assert!(!saved_main.exists());
    assert!(!saved_thumb.exists());
}

#[test]
fn duplicate_detection_in_place_replace_preserves_metadata_and_reconciles() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    make_mock_wt_root(&wt_root);
    let data_paths = DataPaths::from_root(tmp.path().join("Data"));

    let mut core =
        WingmanCore::open_with_process_checker(data_paths.clone(), MockProcessChecker::idle())
            .unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    let ps = core.create_playset("Main").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    // Import v1 skin with cover
    let v1_dir = tmp.path().join("Tiger_Camo");
    fs::create_dir_all(&v1_dir).unwrap();
    fs::write(
        v1_dir.join("germ_pzkpfw_vi.blk"),
        "name:t=\"user\"\nreplace_tex{\n  from:t=\"body_c*\"\n  to:t=\"body_c.dds\"\n}\n",
    )
    .unwrap();
    fs::write(v1_dir.join("body_c.dds"), b"V1_PAYLOAD").unwrap();
    fs::write(v1_dir.join("cover.png"), make_minimal_png(32, 16)).unwrap();

    let sniff_v1 = core.sniff_path(&v1_dir).unwrap();
    let rep_v1 = core
        .commit_import(
            &sniff_v1,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap();
    let mod_id = rep_v1.import_report.imported[0].id().to_owned();

    // User annotates v1 with favorite, tags, and source URL
    core.set_mod_favorite(ModKind::Skin, &mod_id, true).unwrap();
    core.set_mod_tags(ModKind::Skin, &mod_id, vec!["Historical".into()])
        .unwrap();
    core.set_mod_source_url(
        ModKind::Skin,
        &mod_id,
        Some("https://live.warthunder.com/post/999/en/".into()),
    )
    .unwrap();
    let orig_preview_rel = core
        .store()
        .library
        .get_skin(&mod_id)
        .unwrap()
        .preview_image
        .clone();
    assert!(orig_preview_rel.is_some());

    // Build v2 (no bundled cover) with same name -> sniff detects duplicate!
    let v2_dir = tmp.path().join("update_pkg").join("Tiger_Camo");
    fs::create_dir_all(&v2_dir).unwrap();
    fs::write(
        v2_dir.join("germ_pzkpfw_vi.blk"),
        "name:t=\"user\"\nreplace_tex{\n  from:t=\"body_c*\"\n  to:t=\"body_c.dds\"\n}\n",
    )
    .unwrap();
    fs::write(v2_dir.join("body_c.dds"), b"V2_UPDATED_PAYLOAD_BYTES").unwrap();

    let sniff_v2 = core.sniff_path(&v2_dir).unwrap();
    assert_eq!(sniff_v2.existing_matches.len(), 1);
    assert_eq!(sniff_v2.existing_matches[0].mod_id, mod_id);
    assert_eq!(
        sniff_v2.existing_matches[0].reason,
        DuplicateMatchReason::SameDisplayName
    );

    // Replace existing mod in-place -> preserves ID, preview, favorite, tags, source_url, and playset enablement!
    let rep_v2 = core
        .commit_import(
            &sniff_v2,
            vec![],
            CommitImportOptions {
                replace_existing_id: Some(mod_id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(rep_v2.import_report.imported[0].id(), mod_id);
    assert!(rep_v2.reconcile_report.is_some());

    let snap = core.snapshot();
    assert_eq!(snap.skins.items.len(), 1);
    let updated = &snap.skins.items[0];
    assert!(updated.enabled);
    assert!(updated.record.favorite);
    assert_eq!(updated.record.tags, vec!["Historical"]);
    assert_eq!(
        updated.record.source_url.as_deref(),
        Some("https://live.warthunder.com/post/999/en/")
    );
    assert_eq!(updated.record.preview_image, orig_preview_rel);
    assert_eq!(
        fs::read(updated.record.stored_path.join("body_c.dds")).unwrap(),
        b"V2_UPDATED_PAYLOAD_BYTES"
    );
    // Deployed copy/junction inside <WT_ROOT>/UserSkins/ reflects the updated payload!
    let deployed_folder = updated.record.effective_deploy_folder();
    assert_eq!(
        fs::read(
            wt_root
                .join("UserSkins")
                .join(deployed_folder)
                .join("body_c.dds")
        )
        .unwrap(),
        b"V2_UPDATED_PAYLOAD_BYTES"
    );
}

#[test]
fn sound_domain_batch_toggle_sight_geometry_batch_ops_and_duplicate_playset() {
    let tmp = TempDir::new().unwrap();
    let wt_root = tmp.path().join("WT");
    make_mock_wt_root(&wt_root);
    let data_paths = DataPaths::from_root(tmp.path().join("Data"));

    let mut core =
        WingmanCore::open_with_process_checker(data_paths.clone(), MockProcessChecker::idle())
            .unwrap();
    core.set_game_dir(wt_root.clone()).unwrap();
    core.set_user_sights_dir(Some(wt_root.join("UserSights")));
    let ps = core.create_playset("Base").unwrap();
    core.switch_playset(Some(ps.id.clone())).unwrap();

    // 1. Sound mod with Crew + Weapons banks
    let snd_dir = tmp.path().join("MultiDomainSound");
    fs::create_dir_all(&snd_dir).unwrap();
    fs::write(snd_dir.join("_crew_dialogs_ground_zh.bank"), b"CREW1").unwrap();
    fs::write(snd_dir.join("dialogs_chat_zh.bank"), b"CREW2").unwrap();
    fs::write(snd_dir.join("tanks_weapons.bank"), b"WEAPONS").unwrap();
    let snd_plan = core.sniff_path(&snd_dir).unwrap();
    let snd_id = core
        .commit_import(
            &snd_plan,
            vec![],
            CommitImportOptions {
                enable_in_active_playset: true,
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_owned();

    assert_eq!(
        classify_bank_domain("_crew_dialogs_ground_zh.bank"),
        SoundDomainTag::Crew
    );
    assert!(
        wt_root
            .join("sound/mod/_crew_dialogs_ground_zh.bank")
            .exists()
    );
    assert!(wt_root.join("sound/mod/dialogs_chat_zh.bank").exists());
    assert!(wt_root.join("sound/mod/tanks_weapons.bank").exists());

    // Disable entire Crew domain in one atomic reconciliation
    core.set_sound_domain_disabled(None, &snd_id, SoundDomainTag::Crew, true)
        .unwrap();
    assert!(
        !wt_root
            .join("sound/mod/_crew_dialogs_ground_zh.bank")
            .exists()
    );
    assert!(!wt_root.join("sound/mod/dialogs_chat_zh.bank").exists());
    assert!(wt_root.join("sound/mod/tanks_weapons.bank").exists());

    // Re-enable Crew domain
    core.set_sound_domain_disabled(None, &snd_id, SoundDomainTag::Crew, false)
        .unwrap();
    assert!(
        wt_root
            .join("sound/mod/_crew_dialogs_ground_zh.bank")
            .exists()
    );

    // 2. Sight package -> sniff exposes preview_sight_geometry & core loads geometry on demand
    let sight_dir = tmp.path().join("T80_Sight");
    fs::create_dir_all(&sight_dir).unwrap();
    fs::write(
        sight_dir.join("t80_reticle.blk"),
        r#"
thousandth:t="ussr"
crosshairColor:c=0, 255, 0, 255
crosshairLightColor:c=255, 40, 40, 255
drawCentralLineVert:b=yes
drawCentralLineHorz:b=yes
matchExpClass {
  exp_tank:b=yes
}
drawLines {
  line { line:p4=-10, 0, 10, 0; thousandth:b=yes; }
}
drawCircles {
  circle { pos:p2=0, 0; diameter:r=4.0; size:r=1.5; thousandth:b=yes; }
}
"#,
    )
    .unwrap();
    let sight_plan = core.sniff_path(&sight_dir).unwrap();
    let sniff_geom = sight_plan
        .preview_sight_geometry
        .as_ref()
        .expect("sight sniff should parse SightGeometry");
    assert_eq!(sniff_geom.thousandth_mode.as_deref(), Some("ussr"));
    assert_eq!(sniff_geom.lines.len(), 1);
    assert_eq!(sniff_geom.circles.len(), 1);

    let sight_id = core
        .commit_import(
            &sight_plan,
            vec![],
            CommitImportOptions {
                sight_scope_override: Some(SightScope::AllTanks),
                ..Default::default()
            },
        )
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_owned();

    let (resolved_blk, loaded_geom) = core.load_sight_geometry(&sight_id, None).unwrap();
    assert_eq!(resolved_blk, "t80_reticle.blk");
    assert_eq!(loaded_geom.lines.len(), 1);
    assert_eq!(loaded_geom.circles.len(), 1);
    assert!(
        core.load_sight_geometry(&sight_id, Some("../evil.blk"))
            .is_err()
    );

    // 3. Batch enable / tag / delete on multiple sights
    let sight_dir2 = tmp.path().join("Leo_Sight");
    fs::create_dir_all(&sight_dir2).unwrap();
    fs::write(
        sight_dir2.join("leo.blk"),
        "thousandth:t=\"nato\"\nmatchExpClass { exp_tank:b=yes }\n",
    )
    .unwrap();
    let sight_plan2 = core.sniff_path(&sight_dir2).unwrap();
    let sight_id2 = core
        .commit_import(&sight_plan2, vec![], CommitImportOptions::default())
        .unwrap()
        .import_report
        .imported[0]
        .id()
        .to_owned();

    // Give sight_id2 a preview image to verify batch_delete_mods cleans previews too
    let s2_prev = core
        .set_mod_preview_bytes(ModKind::Sight, &sight_id2, &make_minimal_png(24, 24))
        .unwrap();
    let s2_prev_path = data_paths.preview_file(&s2_prev.rel_path).unwrap();
    assert!(s2_prev_path.is_file());

    let ids = vec![sight_id.clone(), sight_id2.clone()];
    let enabled_changed = core
        .batch_set_mods_enabled(None, ModKind::Sight, &ids, true)
        .unwrap();
    assert_eq!(enabled_changed, 2);
    assert_eq!(core.snapshot().sights.enabled_count, 2);

    let tagged = core
        .batch_add_tag(ModKind::Sight, &ids, " TopTier ")
        .unwrap();
    assert_eq!(tagged, 2);
    // Idempotent second call
    assert_eq!(
        core.batch_add_tag(ModKind::Sight, &ids, "toptier").unwrap(),
        0
    );

    // 4. Duplicate playset also duplicates loc workspace JSON
    core.set_loc_entry(
        &ps.id,
        "menu.csv",
        "mainmenu/ok",
        "Chinese",
        "确认！".into(),
        "Manual",
    )
    .unwrap();
    let dup_id = core
        .duplicate_playset(&ps.id, "Base Cloned".to_owned())
        .unwrap();
    assert_ne!(dup_id, ps.id);
    assert!(data_paths.loc_workspace_file(&dup_id).is_file());
    let dup_snap = core.snapshot_for_playset(Some(&dup_id));
    assert_eq!(dup_snap.sights.enabled_count, 2);
    assert_eq!(dup_snap.sounds.enabled_count, 1);
    assert_eq!(dup_snap.localization.modified_entry_count, 1);

    // 5. Batch delete removes mods + preview files cleanly
    let deleted = core.batch_delete_mods(ModKind::Sight, &ids).unwrap();
    assert_eq!(deleted, 2);
    assert!(core.snapshot().sights.items.is_empty());
    assert!(!s2_prev_path.exists());

    // Calling batch ops in Vanilla without explicit playset_id returns NoActivePlayset
    core.switch_playset(None).unwrap();
    assert!(matches!(
        core.batch_set_mods_enabled(None, ModKind::Sound, &[snd_id], true),
        Err(CoreError::NoActivePlayset)
    ));
}
