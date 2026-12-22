use serde::{Deserialize, Serialize};

use crate::ast::{BlkBlock, BlkDocument};
use crate::binary::decode_binary_blk;
use crate::encoding::{BinaryBlkFormat, decode_blk_bytes, detect_binary_blk};
use crate::parser::parse_blk;

/// Known official War Thunder base localization CSV table filenames inside `lang/`.
const OFFICIAL_LOC_TABLES: &[&str] = &[
    "matching.csv",
    "controls.csv",
    "encyclopedia.csv",
    "encyclopedia_tips.csv",
    "menu.csv",
    "menu_chat.csv",
    "menu_clan.csv",
    "menu_events.csv",
    "menu_debriefing.csv",
    "menu_multiplayer.csv",
    "menu_options.csv",
    "menu_discount_description.csv",
    "missions_briefing.csv",
    "missions_campaign.csv",
    "missions_chapters.csv",
    "missions_debriefings.csv",
    "missions_dynamic.csv",
    "missions_fails.csv",
    "missions_hints.csv",
    "missions_locations.csv",
    "missions_objectives.csv",
    "missions_pilots.csv",
    "missions_single.csv",
    "missions_training.csv",
    "missions_tutorial.csv",
    "missions_versus.csv",
    "speech_coral_sea.csv",
    "speech_guadalcanal.csv",
    "speech_honolulu.csv",
    "speech_midway.csv",
    "speech_tutorial.csv",
    "speech_video.csv",
    "speech_wake_island.csv",
    "shop.csv",
    "ui.csv",
    "units.csv",
    "units_weaponry.csv",
    "unlocks_achievements.csv",
    "unlocks_challenges.csv",
    "unlocks_conditions.csv",
    "unlocks_attachables.csv",
    "unlocks_decals.csv",
    "unlocks_medals.csv",
    "unlocks_skins.csv",
    "unlocks_streaks.csv",
    "benchmark.csv",
    "units_modifications.csv",
    "worldwar.csv",
    "_common_languages.csv",
    "_keyboard.csv",
    "_missing.csv",
    "_online.csv",
    "_legal.csv",
    "pc_uimessages.csv",
    "inf.csv",
    "ps4_specific.csv",
    "ps5_specific.csv",
    "xboxone_specific.csv",
];

/// Semantic category of a War Thunder `.blk` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlkKind {
    /// UserSkin definition containing `replace_tex` / `set_tex` texture mappings.
    Skin(SkinBlkInfo),
    /// UserSight reticle configuration.
    Sight(SightBlkInfo),
    /// `localization.blk` defining `locTable` CSV mappings.
    LocalizationConfig(LocalizationBlkInfo),
    /// Custom hangar or custom level configuration.
    Hangar(HangarBlkInfo),
    /// Custom user mission or test-drive mission definition.
    Mission(MissionBlkInfo),
    /// Valid text `.blk` that does not match a known specialized category.
    Unknown,
    /// Binary (compiled) `.blk` file.
    Binary(BinaryBlkFormat),
}

/// Single `replace_tex` or `set_tex` entry in a UserSkin `.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinTextureReplacement {
    /// Original game texture wildcard/name (`from:t=`).
    pub from: String,
    /// Replacement texture filename (`to:t=`).
    pub to: String,
    /// `true` if declared via `set_tex`, `false` if via `replace_tex`.
    pub is_set_tex: bool,
    /// Optional shader parameter name (`param:t=...`) used in `set_tex` blocks.
    #[serde(default)]
    pub param: Option<String>,
}

/// Metadata extracted from a UserSkin `.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinBlkInfo {
    /// Skin name property (`name:t="user"`), if present.
    pub name: Option<String>,
    /// Vehicle ID inferred from the `.blk` filename or template stem.
    pub vehicle_id: Option<String>,
    /// Texture replacement entries in order.
    pub replacements: Vec<SkinTextureReplacement>,
    /// Deduplicated list of referenced replacement texture files (`to:t=`).
    pub referenced_textures: Vec<String>,
}

/// Summary metadata extracted from a UserSight `.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightBlkInfo {
    /// Vehicle classes enabled inside `matchExpClass { ... }` (for example `exp_tank`).
    pub match_exp_classes: Vec<String>,
    /// Whether a `matchExpClass` block exists in the file (even if empty).
    pub has_match_exp_class_block: bool,
    /// Declared `thousandth` system (`"ussr"`, `"nato"`, `"real"`, `"bullet"`).
    pub thousandth: Option<String>,
    /// Declared `drawDistanceCorrection` boolean.
    pub draw_distance_correction: Option<bool>,
    /// Declared `applyCorrectionToGun` boolean.
    pub apply_correction_to_gun: Option<bool>,
    /// Number of line primitives inside `drawLines`.
    pub line_count: usize,
    /// Number of circle primitives inside `drawCircles`.
    pub circle_count: usize,
    /// Number of text primitives inside `drawTexts`.
    pub text_count: usize,
    /// Number of quad primitives inside `drawQuads`.
    pub quad_count: usize,
    /// Number of distance ticks inside `crosshair_distances`.
    pub distance_count: usize,
    /// Number of horizontal range ticks inside `crosshair_hor_ranges`.
    pub hor_range_count: usize,
}

/// Metadata extracted from `localization.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizationBlkInfo {
    /// All `file:t=...` entries declared inside `locTable`.
    pub all_table_paths: Vec<String>,
    /// Custom overlay CSV paths appended beyond official tables (stripped of `%lang/`).
    pub custom_overlay_paths: Vec<String>,
}

/// Metadata extracted from a custom hangar `.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HangarBlkInfo {
    /// Referenced `hangarMission:t=...` file if present.
    pub hangar_mission: Option<String>,
    /// Referenced `level:t=...` binary level if present.
    pub level: Option<String>,
    /// Referenced `customLevelMap:t=...` image if present.
    pub custom_level_map: Option<String>,
}

/// Metadata extracted from a custom mission `.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionBlkInfo {
    /// Mission type inside `mission_settings { mission { type:t=... } }`.
    pub mission_type: Option<String>,
    /// Mission level inside `mission_settings { mission { level:t=... } }`.
    pub level: Option<String>,
    /// Whether a `triggers` block is present.
    pub has_triggers: bool,
    /// Whether a `units` block is present.
    pub has_units: bool,
    /// Localization key inside `mission_settings { mission { locName:t=... } }`.
    #[serde(default)]
    pub loc_name: Option<String>,
    /// Player unit class (`unit_class:t=...`) resolved from `mission_settings` and `units`.
    #[serde(default)]
    pub player_unit_class: Option<String>,
    /// Imported mission `.blk` paths declared in `imports { import_record { file:t=... } }`.
    #[serde(default)]
    pub imports: Vec<String>,
}

/// Classifies raw `.blk` bytes into a semantic [`BlkKind`].
#[must_use]
pub fn classify_blk_bytes(bytes: &[u8], file_name: Option<&str>) -> BlkKind {
    if let Some(format) = detect_binary_blk(bytes) {
        if let Ok(doc) = decode_binary_blk(bytes) {
            return classify_blk_document(&doc, file_name);
        }
        return BlkKind::Binary(format);
    }
    let Ok(decoded) = decode_blk_bytes(bytes) else {
        return BlkKind::Unknown;
    };
    let Ok(doc) = parse_blk(&decoded.text) else {
        return BlkKind::Unknown;
    };
    classify_blk_document(&doc, file_name)
}

/// Classifies an already-parsed [`BlkDocument`] into a semantic [`BlkKind`].
#[must_use]
pub fn classify_blk_document(doc: &BlkDocument, file_name: Option<&str>) -> BlkKind {
    // 1. LocalizationConfig (`localization.blk` with `locTable`)
    if let Some(info) = try_classify_localization(doc, file_name) {
        return BlkKind::LocalizationConfig(info);
    }

    // 2. Skin (`replace_tex` / `set_tex`)
    if let Some(info) = try_classify_skin(doc, file_name) {
        return BlkKind::Skin(info);
    }

    // 3. Sight
    if let Some(info) = try_classify_sight(doc) {
        return BlkKind::Sight(info);
    }

    // 4. Mission (check before Hangar so missions with `mission_settings` are never
    //    misclassified as hangars when they also contain `unitPos` / `cameraPlanes`).
    if let Some(info) = try_classify_mission(doc) {
        return BlkKind::Mission(info);
    }

    // 5. Hangar
    if let Some(info) = try_classify_hangar(doc) {
        return BlkKind::Hangar(info);
    }

    BlkKind::Unknown
}

fn try_classify_localization(
    doc: &BlkDocument,
    file_name: Option<&str>,
) -> Option<LocalizationBlkInfo> {
    let loc_table = doc.get_block_ci("locTable")?;
    let all_table_paths: Vec<String> = loc_table
        .all_properties_ci("file")
        .filter_map(|p| p.value.as_str())
        .map(str::to_owned)
        .collect();

    let is_loc_filename = file_name
        .and_then(|name| name.rsplit(['/', '\\']).next())
        .is_some_and(|base| base.eq_ignore_ascii_case("localization.blk"));
    let has_lang_entries = all_table_paths
        .iter()
        .any(|p| p.to_ascii_lowercase().starts_with("%lang/"));

    if !is_loc_filename && !has_lang_entries {
        return None;
    }

    let mut custom_overlay_paths = Vec::new();
    for raw in &all_table_paths {
        let normalized = raw.replace('\\', "/");
        let Some(rel) = strip_lang_prefix(&normalized) else {
            continue;
        };
        let is_in_subdir = rel.contains('/');
        let is_official = !is_in_subdir
            && OFFICIAL_LOC_TABLES
                .iter()
                .any(|official| official.eq_ignore_ascii_case(rel));
        if !is_official {
            let owned = rel.to_owned();
            if !custom_overlay_paths
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(&owned))
            {
                custom_overlay_paths.push(owned);
            }
        }
    }

    Some(LocalizationBlkInfo {
        all_table_paths,
        custom_overlay_paths,
    })
}

fn strip_lang_prefix(path: &str) -> Option<&str> {
    let lower = path.to_ascii_lowercase();
    if lower.starts_with("%lang/") {
        Some(&path[6..])
    } else {
        None
    }
}

fn try_classify_skin(doc: &BlkDocument, file_name: Option<&str>) -> Option<SkinBlkInfo> {
    let mut replacements = Vec::new();
    let mut referenced_textures = Vec::new();

    for block in doc.blocks() {
        let is_replace = block.name.eq_ignore_ascii_case("replace_tex");
        let is_set = block.name.eq_ignore_ascii_case("set_tex");
        if !is_replace && !is_set {
            continue;
        }
        let from = block
            .get_property_ci("from")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned);
        let to = block
            .get_property_ci("to")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned);
        let param = block
            .get_property_ci("param")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned);

        if let (Some(from), Some(to)) = (from, to) {
            if !to.is_empty()
                && !referenced_textures
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(&to))
            {
                referenced_textures.push(to.clone());
            }
            replacements.push(SkinTextureReplacement {
                from,
                to,
                is_set_tex: is_set,
                param,
            });
        }
    }

    if replacements.is_empty() {
        return None;
    }

    let name = doc
        .get_property_ci("name")
        .and_then(|p| p.value.as_str())
        .map(str::to_owned);
    let vehicle_id = file_name
        .and_then(extract_vehicle_id_from_skin_filename)
        .filter(|id| is_clean_vehicle_id(id))
        .or_else(|| infer_vehicle_id_from_replacements(&replacements));

    Some(SkinBlkInfo {
        name,
        vehicle_id,
        replacements,
        referenced_textures,
    })
}

fn is_clean_vehicle_id(id: &str) -> bool {
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return false;
    }
    const GENERIC_NAMES: &[&str] = &[
        "user", "skin", "custom", "default", "template", "unnamed", "new", "test", "main",
        "config", "blk",
    ];
    !GENERIC_NAMES
        .iter()
        .any(|generic| id.eq_ignore_ascii_case(generic))
}

fn infer_vehicle_id_from_replacements(replacements: &[SkinTextureReplacement]) -> Option<String> {
    // Prefer `replace_tex` entries first, then `set_tex`.
    for only_replace in [true, false] {
        for entry in replacements {
            if only_replace && entry.is_set_tex {
                continue;
            }
            if !only_replace && !entry.is_set_tex {
                continue;
            }
            if let Some(candidate) = infer_vehicle_id_from_texture_from(&entry.from) {
                return Some(candidate);
            }
        }
    }
    None
}

fn infer_vehicle_id_from_texture_from(from: &str) -> Option<String> {
    let mut s = from.trim();
    if s.is_empty() {
        return None;
    }
    // Strip path prefix if present.
    if let Some(base) = s.rsplit(['/', '\\']).next() {
        s = base;
    }
    // Strip wildcard and common image extensions.
    s = s.trim_end_matches('*');
    for ext in [".dds", ".tga", ".png", ".jpg", ".jpeg", ".blk"] {
        if let Some(stripped) = strip_suffix_ci(s, ext) {
            s = stripped;
            break;
        }
    }
    s = s.trim_end_matches(['_', '-']);
    if s.is_empty() {
        return None;
    }

    // Skip generic nation/shared camo or track textures that do not identify a specific vehicle.
    let lower = s.to_ascii_lowercase();
    if lower.contains("_camo_")
        || lower.ends_with("_camo")
        || lower.contains("track")
        || lower.contains("decal")
    {
        return None;
    }

    // Iteratively strip trailing channel and mesh-part suffixes.
    const CHANNEL_SUFFIXES: &[&str] = &["_dmg", "_c", "_n", "_a", "_ao", "_d", "_s", "_tex"];
    const PART_SUFFIXES: &[&str] = &[
        "_body",
        "_turret",
        "_gun",
        "_hull",
        "_cockpit",
        "_wings",
        "_wing",
        "_fuselage",
        "_skin",
        "_main",
        "_base",
        "_diffuse",
        "_normal",
        "_specular",
    ];

    loop {
        let mut changed = false;
        for suffix in CHANNEL_SUFFIXES.iter().chain(PART_SUFFIXES.iter()) {
            if let Some(stripped) = strip_suffix_ci(s, suffix)
                && !stripped.is_empty()
            {
                s = stripped;
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }

    s = s.trim_end_matches(['_', '-']);
    if is_clean_vehicle_id(s) {
        Some(s.to_owned())
    } else {
        None
    }
}

fn strip_suffix_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix) {
        Some(&s[..s.len() - suffix.len()])
    } else {
        None
    }
}

/// Extracts a War Thunder vehicle ID from a skin `.blk` filename or path.
///
/// Examples:
/// - `ussr_t_72av_turms.blk` -> `Some("ussr_t_72av_turms")`
/// - `template_j_35/j_35.blk` -> `Some("j_35")`
/// - `template_us_m1a2_abrams.blk` -> `Some("us_m1a2_abrams")`
#[must_use]
pub fn extract_vehicle_id_from_skin_filename(path_or_name: &str) -> Option<String> {
    let base = path_or_name.rsplit(['/', '\\']).next()?;
    let stem = base
        .strip_suffix(".blk")
        .or_else(|| base.strip_suffix(".BLK"))
        .unwrap_or(base)
        .trim();
    if stem.is_empty() {
        return None;
    }
    let cleaned = stem
        .strip_prefix("template_")
        .or_else(|| stem.strip_prefix("TEMPLATE_"))
        .unwrap_or(stem)
        .trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_owned())
    }
}

fn try_classify_sight(doc: &BlkDocument) -> Option<SightBlkInfo> {
    let has_sight_prop = doc.properties().any(|prop| {
        let k = prop.key.as_str();
        k.eq_ignore_ascii_case("crosshairHorVertSize")
            || k.eq_ignore_ascii_case("thousandth")
            || k.eq_ignore_ascii_case("crosshairDistHorSizeMain")
            || k.eq_ignore_ascii_case("crosshairDistHorSizeAdditional")
            || k.eq_ignore_ascii_case("drawCentralLineVert")
            || k.eq_ignore_ascii_case("drawCentralLineHorz")
            || k.eq_ignore_ascii_case("drawSightMask")
            || k.eq_ignore_ascii_case("drawDistanceCorrection")
            || k.eq_ignore_ascii_case("applyCorrectionToGun")
            || k.to_ascii_lowercase().starts_with("rangefinder")
    });

    let has_sight_block = doc.blocks().any(|block| {
        let n = block.name.as_str();
        n.eq_ignore_ascii_case("drawLines")
            || n.eq_ignore_ascii_case("draw_lines")
            || n.eq_ignore_ascii_case("drawCircles")
            || n.eq_ignore_ascii_case("draw_circles")
            || n.eq_ignore_ascii_case("drawTexts")
            || n.eq_ignore_ascii_case("draw_texts")
            || n.eq_ignore_ascii_case("drawQuads")
            || n.eq_ignore_ascii_case("draw_quads")
            || n.eq_ignore_ascii_case("matchExpClass")
            || n.eq_ignore_ascii_case("crosshair_distances")
            || n.eq_ignore_ascii_case("crosshair_hor_ranges")
    });

    if !has_sight_prop && !has_sight_block {
        return None;
    }

    let mut match_exp_classes = Vec::new();
    let mut has_match_exp_class_block = false;
    for block in doc.all_blocks_ci("matchExpClass") {
        has_match_exp_class_block = true;
        for prop in block.properties() {
            if prop.value.as_bool() == Some(true)
                && !match_exp_classes
                    .iter()
                    .any(|c: &String| c.eq_ignore_ascii_case(&prop.key))
            {
                match_exp_classes.push(prop.key.clone());
            }
        }
    }

    let line_count = count_subblocks(doc, &["drawLines", "draw_lines"], "line");
    let circle_count = count_subblocks(doc, &["drawCircles", "draw_circles"], "circle");
    let text_count = count_subblocks(doc, &["drawTexts", "draw_texts"], "text");
    let quad_count = count_subblocks(doc, &["drawQuads", "draw_quads"], "quad");

    let distance_count = doc
        .all_blocks_ci("crosshair_distances")
        .map(|b| b.all_properties_ci("distance").count())
        .sum();
    let hor_range_count = doc
        .all_blocks_ci("crosshair_hor_ranges")
        .map(|b| b.all_properties_ci("range").count())
        .sum();

    Some(SightBlkInfo {
        match_exp_classes,
        has_match_exp_class_block,
        thousandth: doc
            .get_property_ci("thousandth")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned),
        draw_distance_correction: doc
            .get_property_ci("drawDistanceCorrection")
            .and_then(|p| p.value.as_bool()),
        apply_correction_to_gun: doc
            .get_property_ci("applyCorrectionToGun")
            .and_then(|p| p.value.as_bool()),
        line_count,
        circle_count,
        text_count,
        quad_count,
        distance_count,
        hor_range_count,
    })
}

fn count_subblocks(doc: &BlkDocument, container_names: &[&str], child_name: &str) -> usize {
    doc.blocks()
        .filter(|b| {
            container_names
                .iter()
                .any(|name| b.name.eq_ignore_ascii_case(name))
        })
        .map(|b| b.all_blocks_ci(child_name).count())
        .sum()
}

fn try_classify_hangar(doc: &BlkDocument) -> Option<HangarBlkInfo> {
    let is_hangar_prop = doc.properties().any(|prop| {
        let k = prop.key.as_str();
        k.eq_ignore_ascii_case("hangarMission")
            || k.eq_ignore_ascii_case("objectSphereDefaultScreenAspectRatio")
            || k.eq_ignore_ascii_case("cameraPlanes")
            || k.eq_ignore_ascii_case("customLevelMap")
            || k.eq_ignore_ascii_case("additionalHangarCameraBias")
            || k.eq_ignore_ascii_case("objectSphereTankYFactor")
            || k.eq_ignore_ascii_case("objectSphereAirplaneYFactor")
            || k.eq_ignore_ascii_case("cameraTargetPos")
            || k.eq_ignore_ascii_case("unitPos")
            || k.eq_ignore_ascii_case("dof_near_amount")
            || k.eq_ignore_ascii_case("dof_far_amount")
    });

    let is_hangar_block = doc.blocks().any(|block| {
        let n = block.name.as_str();
        n.eq_ignore_ascii_case("hangar_field")
            || n.eq_ignore_ascii_case("hangar_camera")
            || n.eq_ignore_ascii_case("backgroundModel")
            || n.eq_ignore_ascii_case("modelPos")
    });

    if !is_hangar_prop && !is_hangar_block {
        return None;
    }

    Some(HangarBlkInfo {
        hangar_mission: doc
            .get_property_ci("hangarMission")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned),
        level: doc
            .get_property_ci("level")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned),
        custom_level_map: doc
            .get_property_ci("customLevelMap")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned),
    })
}

fn try_classify_mission(doc: &BlkDocument) -> Option<MissionBlkInfo> {
    let mission_settings = doc.get_block_ci("mission_settings");
    let has_selected_tag = doc.get_property_ci("selected_tag").is_some();
    let has_triggers = doc.get_block_ci("triggers").is_some();
    let has_units = doc.get_block_ci("units").is_some();

    if mission_settings.is_none() && !(has_selected_tag && (has_triggers || has_units)) {
        return None;
    }

    let mission_block = mission_settings.and_then(|ms| ms.get_block_ci("mission"));
    let mission_type = mission_block
        .and_then(|m| m.get_property_ci("type"))
        .and_then(|p| p.value.as_str())
        .map(str::to_owned);
    let level = mission_block
        .and_then(|m| m.get_property_ci("level"))
        .and_then(|p| p.value.as_str())
        .map(str::to_owned);
    let loc_name = mission_block
        .and_then(|m| m.get_property_ci("locName"))
        .and_then(|p| p.value.as_str())
        .map(str::to_owned);
    let player_unit_class = find_player_unit_blocks(doc)
        .into_iter()
        .find_map(|block| {
            block
                .get_property_ci("unit_class")
                .and_then(|p| p.value.as_str())
                .map(str::to_owned)
        });

    let mut imports = Vec::new();
    for imports_block in doc.all_blocks_ci("imports") {
        for record in imports_block.all_blocks_ci("import_record") {
            for prop in record.all_properties_ci("file") {
                if let Some(path) = prop.value.as_str()
                    && !path.is_empty()
                    && !imports
                        .iter()
                        .any(|existing: &String| existing.eq_ignore_ascii_case(path))
                {
                    imports.push(path.to_owned());
                }
            }
        }
    }

    Some(MissionBlkInfo {
        mission_type,
        level,
        has_triggers,
        has_units,
        loc_name,
        player_unit_class,
        imports,
    })
}

/// Resolves player unit block(s) inside `units { ... }` of a mission `.blk`.
///
/// Resolution order:
/// 1. Matches `mission_settings { player { wing:t="..." } }` (or `player_teamA`) against unit
///    `name:t="..."` entries inside `units { ... }` (expanding `squad { name; member }` indirection).
/// 2. Falls back to unit blocks inside `units { ... }` whose `name` contains `"player"`
///    (case-insensitive) and that declare `unit_class`.
pub(crate) fn find_player_unit_blocks(doc: &BlkDocument) -> Vec<&BlkBlock> {
    let mut target_names: Vec<String> = Vec::new();
    if let Some(ms) = doc.get_block_ci("mission_settings") {
        for player_block in ms.all_blocks_ci("player") {
            for wing in player_block.all_properties_ci("wing") {
                if let Some(w) = wing.value.as_str()
                    && !w.is_empty()
                    && !target_names.iter().any(|n| n.eq_ignore_ascii_case(w))
                {
                    target_names.push(w.to_owned());
                }
            }
        }
        if target_names.is_empty() {
            for player_block in ms.all_blocks_ci("player_teamA") {
                for wing in player_block.all_properties_ci("wing") {
                    if let Some(w) = wing.value.as_str()
                        && !w.is_empty()
                        && !target_names.iter().any(|n| n.eq_ignore_ascii_case(w))
                    {
                        target_names.push(w.to_owned());
                    }
                }
            }
        }
    }

    // Expand `squad { name:t="<wing>"; member:t="<unit>" }` indirection if present.
    if !target_names.is_empty() {
        let mut expanded = target_names.clone();
        for units_block in doc.all_blocks_ci("units") {
            for squad in units_block.all_blocks_ci("squad") {
                let squad_name = squad
                    .get_property_ci("name")
                    .and_then(|p| p.value.as_str());
                if let Some(sn) = squad_name
                    && target_names.iter().any(|t| t.eq_ignore_ascii_case(sn))
                {
                    for member in squad.all_properties_ci("member") {
                        if let Some(m) = member.value.as_str()
                            && !m.is_empty()
                            && !expanded.iter().any(|n| n.eq_ignore_ascii_case(m))
                        {
                            expanded.push(m.to_owned());
                        }
                    }
                }
            }
        }
        target_names = expanded;
    }

    let mut matched = Vec::new();
    if !target_names.is_empty() {
        for units_block in doc.all_blocks_ci("units") {
            for unit in units_block.blocks() {
                if unit.name.eq_ignore_ascii_case("squad") {
                    continue;
                }
                if unit.get_property_ci("unit_class").is_none() {
                    continue;
                }
                if let Some(name) = unit.get_property_ci("name").and_then(|p| p.value.as_str())
                    && target_names.iter().any(|t| t.eq_ignore_ascii_case(name))
                {
                    matched.push(unit);
                }
            }
        }
    }

    if !matched.is_empty() {
        return matched;
    }

    // Fallback: unit blocks whose `name` contains "player" (case-insensitive).
    for units_block in doc.all_blocks_ci("units") {
        for unit in units_block.blocks() {
            if unit.name.eq_ignore_ascii_case("squad") {
                continue;
            }
            if unit.get_property_ci("unit_class").is_none() {
                continue;
            }
            if let Some(name) = unit.get_property_ci("name").and_then(|p| p.value.as_str())
                && name.to_ascii_lowercase().contains("player")
            {
                matched.push(unit);
            }
        }
    }

    matched
}
