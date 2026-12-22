use serde::{Deserialize, Serialize};

use crate::ast::{BlkBlock, Span};
use crate::error::BlkError;
use crate::parser::parse_blk;

/// Relevant mod-related switches extracted from War Thunder's `config.blk`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigSwitches {
    /// `sound { enable_mod:b=yes/no }`.
    pub enable_sound_mod: Option<bool>,
    /// `debug { testLocalization:b=yes/no }`.
    pub test_localization: Option<bool>,
    /// Top-level `hangarBlk:t="..."` if configured.
    pub hangar_blk: Option<String>,
}

/// Reads mod-related switches from `config.blk` source text.
pub fn read_config_switches(source: &str) -> Result<ConfigSwitches, BlkError> {
    let doc = parse_blk(source)?;

    let enable_sound_mod = doc
        .all_blocks_ci("sound")
        .filter_map(|block| block.get_property_ci("enable_mod"))
        .filter_map(|prop| prop.value.as_bool())
        .next_back();

    let test_localization = doc
        .all_blocks_ci("debug")
        .filter_map(|block| block.get_property_ci("testLocalization"))
        .filter_map(|prop| prop.value.as_bool())
        .next_back();

    let hangar_blk = doc
        .all_properties_ci("hangarBlk")
        .filter_map(|prop| prop.value.as_str())
        .next_back()
        .map(str::to_owned);

    Ok(ConfigSwitches {
        enable_sound_mod,
        test_localization,
        hangar_blk,
    })
}

/// Losslessly patches `sound { enable_mod:b=yes/no }` in `config.blk`.
pub fn patch_sound_enable_mod(source: &str, enable: bool) -> Result<String, BlkError> {
    patch_block_bool(source, "sound", "enable_mod", enable)
}

/// Losslessly patches `debug { testLocalization:b=yes/no }` in `config.blk`.
pub fn patch_debug_test_localization(source: &str, enable: bool) -> Result<String, BlkError> {
    patch_block_bool(source, "debug", "testLocalization", enable)
}

/// Losslessly patches one or both War Thunder mod switches in `config.blk`.
pub fn patch_config_blk(
    source: &str,
    enable_sound_mod: Option<bool>,
    test_localization: Option<bool>,
) -> Result<String, BlkError> {
    let mut current = source.to_owned();
    if let Some(val) = enable_sound_mod {
        current = patch_sound_enable_mod(&current, val)?;
    }
    if let Some(val) = test_localization {
        current = patch_debug_test_localization(&current, val)?;
    }
    Ok(current)
}

/// Losslessly patches a boolean property inside a named top-level block.
///
/// - If the block and key already exist, only the value token(s) are replaced in place.
/// - If the block exists without the key, the key is inserted before the block's closing `}`
///   matching existing indentation and line endings.
/// - If the block is missing, a new block with the key is cleanly appended at the end.
pub fn patch_block_bool(
    source: &str,
    block_name: &str,
    key: &str,
    value: bool,
) -> Result<String, BlkError> {
    if block_name.trim().is_empty() || key.trim().is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "block name and key must be non-empty".to_owned(),
        ));
    }

    let doc = parse_blk(source)?;
    let literal = if value { "yes" } else { "no" };
    let eol = detect_eol(source);

    let matching_blocks: Vec<&BlkBlock> = doc.all_blocks_ci(block_name).collect();
    if let Some(&last_block) = matching_blocks.last() {
        // Replace all existing occurrences of the key across matching blocks so no stale duplicate
        // can override the patched value.
        let mut edits: Vec<(Span, String)> = Vec::new();
        for block in &matching_blocks {
            for prop in block.all_properties_ci(key) {
                edits.push((prop.value_span, literal.to_owned()));
            }
        }
        if !edits.is_empty() {
            return Ok(apply_span_replacements(source, edits));
        }

        // Key is missing inside existing block -> insert cleanly before closing `}`.
        let line_to_insert = format!("{key}:b={literal}");
        return Ok(insert_line_into_block(
            source,
            last_block,
            &line_to_insert,
            eol,
        ));
    }

    // Block does not exist -> append cleanly at EOF.
    let mut out = source.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    if !out.is_empty() && !out.ends_with("\n\n") && !out.ends_with("\r\n\r\n") {
        out.push_str(eol);
    }
    out.push_str(block_name);
    out.push('{');
    out.push_str(eol);
    out.push_str("  ");
    out.push_str(key);
    out.push_str(":b=");
    out.push_str(literal);
    out.push_str(eol);
    out.push('}');
    out.push_str(eol);
    Ok(out)
}

/// Losslessly patches a top-level string property (for example `hangarBlk:t="..."`).
pub fn patch_root_string(source: &str, key: &str, value: &str) -> Result<String, BlkError> {
    if key.trim().is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "key must be non-empty".to_owned(),
        ));
    }

    let doc = parse_blk(source)?;
    let escaped = escape_blk_string(value);
    let literal = format!("\"{escaped}\"");
    let eol = detect_eol(source);

    let edits: Vec<(Span, String)> = doc
        .all_properties_ci(key)
        .map(|prop| (prop.value_span, literal.clone()))
        .collect();
    if !edits.is_empty() {
        return Ok(apply_span_replacements(source, edits));
    }

    let mut out = source.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    out.push_str(key);
    out.push_str(":t=");
    out.push_str(&literal);
    out.push_str(eol);
    Ok(out)
}

/// Losslessly patches a top-level floating-point property (`key:r=...`).
pub fn patch_root_f32(source: &str, key: &str, value: f32) -> Result<String, BlkError> {
    if key.trim().is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "key must be non-empty".to_owned(),
        ));
    }
    if !value.is_finite() {
        return Err(BlkError::InvalidPatchTarget(format!(
            "non-finite f32 value for key '{key}'"
        )));
    }

    let doc = parse_blk(source)?;
    let literal = format_blk_f32(value);
    let eol = detect_eol(source);

    let edits: Vec<(Span, String)> = doc
        .all_properties_ci(key)
        .map(|prop| (prop.value_span, literal.clone()))
        .collect();
    if !edits.is_empty() {
        return Ok(apply_span_replacements(source, edits));
    }

    let mut out = source.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    out.push_str(key);
    out.push_str(":r=");
    out.push_str(&literal);
    out.push_str(eol);
    Ok(out)
}

/// Losslessly patches a top-level RGBA color property (`key:c=r, g, b, a`).
pub fn patch_root_color(source: &str, key: &str, rgba: [u8; 4]) -> Result<String, BlkError> {
    if key.trim().is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "key must be non-empty".to_owned(),
        ));
    }

    let doc = parse_blk(source)?;
    let literal = format!("{}, {}, {}, {}", rgba[0], rgba[1], rgba[2], rgba[3]);
    let eol = detect_eol(source);

    let edits: Vec<(Span, String)> = doc
        .all_properties_ci(key)
        .map(|prop| (prop.value_span, literal.clone()))
        .collect();
    if !edits.is_empty() {
        return Ok(apply_span_replacements(source, edits));
    }

    let mut out = source.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    out.push_str(key);
    out.push_str(":c=");
    out.push_str(&literal);
    out.push_str(eol);
    Ok(out)
}

/// Losslessly patches a top-level boolean property (`key:b=yes/no`).
pub fn patch_root_bool(source: &str, key: &str, value: bool) -> Result<String, BlkError> {
    if key.trim().is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "key must be non-empty".to_owned(),
        ));
    }

    let doc = parse_blk(source)?;
    let literal = if value { "yes" } else { "no" };
    let eol = detect_eol(source);

    let edits: Vec<(Span, String)> = doc
        .all_properties_ci(key)
        .map(|prop| (prop.value_span, literal.to_owned()))
        .collect();
    if !edits.is_empty() {
        return Ok(apply_span_replacements(source, edits));
    }

    let mut out = source.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    out.push_str(key);
    out.push_str(":b=");
    out.push_str(literal);
    out.push_str(eol);
    Ok(out)
}

/// Optional parameters to losslessly patch in a War Thunder UserSight `.blk`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SightParamPatch {
    /// `fontSizeMult:r=...`
    pub font_size_mult: Option<f32>,
    /// `lineSizeMult:r=...`
    pub line_size_mult: Option<f32>,
    /// `crosshairColor:c=r, g, b, a`
    pub crosshair_color: Option<[u8; 4]>,
    /// `crosshairLightColor:c=r, g, b, a`
    pub crosshair_light_color: Option<[u8; 4]>,
    /// `drawCentralLineVert:b=yes/no`
    pub draw_central_line_vert: Option<bool>,
    /// `drawCentralLineHorz:b=yes/no`
    pub draw_central_line_horz: Option<bool>,
    /// `drawSightMask:b=yes/no`
    pub draw_sight_mask: Option<bool>,
}

/// Losslessly patches one or more visual parameters in a War Thunder UserSight `.blk`.
pub fn patch_sight_params(source: &str, patch: &SightParamPatch) -> Result<String, BlkError> {
    let mut current = source.to_owned();
    let mut touched = false;
    if let Some(v) = patch.font_size_mult {
        current = patch_root_f32(&current, "fontSizeMult", v)?;
        touched = true;
    }
    if let Some(v) = patch.line_size_mult {
        current = patch_root_f32(&current, "lineSizeMult", v)?;
        touched = true;
    }
    if let Some(c) = patch.crosshair_color {
        current = patch_root_color(&current, "crosshairColor", c)?;
        touched = true;
    }
    if let Some(c) = patch.crosshair_light_color {
        current = patch_root_color(&current, "crosshairLightColor", c)?;
        touched = true;
    }
    if let Some(b) = patch.draw_central_line_vert {
        current = patch_root_bool(&current, "drawCentralLineVert", b)?;
        touched = true;
    }
    if let Some(b) = patch.draw_central_line_horz {
        current = patch_root_bool(&current, "drawCentralLineHorz", b)?;
        touched = true;
    }
    if let Some(b) = patch.draw_sight_mask {
        current = patch_root_bool(&current, "drawSightMask", b)?;
        touched = true;
    }
    if !touched {
        let _ = parse_blk(&current)?;
    }
    Ok(current)
}

/// Optional parameters to losslessly patch in a War Thunder custom hangar `.blk`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HangarParamPatch {
    /// `dof_near_amount:r=...`
    pub dof_near_amount: Option<f32>,
    /// `dof_far_amount:r=...`
    pub dof_far_amount: Option<f32>,
    /// `env:t="..."`
    pub env: Option<String>,
    /// `weather:t="..."`
    pub weather: Option<String>,
}

/// Losslessly patches one or more parameters in a War Thunder custom hangar `.blk`.
pub fn patch_hangar_params(source: &str, patch: &HangarParamPatch) -> Result<String, BlkError> {
    let mut current = source.to_owned();
    let mut touched = false;
    if let Some(v) = patch.dof_near_amount {
        current = patch_root_f32(&current, "dof_near_amount", v)?;
        touched = true;
    }
    if let Some(v) = patch.dof_far_amount {
        current = patch_root_f32(&current, "dof_far_amount", v)?;
        touched = true;
    }
    if let Some(ref env) = patch.env {
        current = patch_root_string(&current, "env", env)?;
        touched = true;
    }
    if let Some(ref weather) = patch.weather {
        current = patch_root_string(&current, "weather", weather)?;
        touched = true;
    }
    if !touched {
        let _ = parse_blk(&current)?;
    }
    Ok(current)
}

/// Losslessly replaces the player unit's `unit_class:t="..."` in a War Thunder mission `.blk`.
///
/// Resolves the player unit via `mission_settings { player { wing:t="..." } }` (including `squad`
/// indirection) or falls back to a unit block in `units { ... }` whose `name` contains `"player"`.
pub fn patch_mission_player_unit(source: &str, new_unit_class: &str) -> Result<String, BlkError> {
    let trimmed = new_unit_class.trim();
    if trimmed.is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "new_unit_class must be non-empty".to_owned(),
        ));
    }

    let doc = parse_blk(source)?;
    let player_units = crate::classifier::find_player_unit_blocks(&doc);
    let escaped = escape_blk_string(trimmed);
    let literal = format!("\"{escaped}\"");

    let mut edits: Vec<(Span, String)> = Vec::new();
    for unit in player_units {
        for prop in unit.all_properties_ci("unit_class") {
            edits.push((prop.value_span, literal.clone()));
        }
    }

    if edits.is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "no player unit with unit_class found in mission".to_owned(),
        ));
    }

    Ok(apply_span_replacements(source, edits))
}

/// Reads a top-level string property (for example `hangarBlk:t="..."`) from `.blk` source text.
pub fn read_root_string(source: &str, key: &str) -> Result<Option<String>, BlkError> {
    if key.trim().is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "key must be non-empty".to_owned(),
        ));
    }

    let doc = parse_blk(source)?;
    Ok(doc
        .all_properties_ci(key)
        .filter_map(|prop| prop.value.as_str())
        .next_back()
        .map(str::to_owned))
}

/// Losslessly removes all occurrences of a top-level property key (case-insensitive) while
/// preserving all comments, formatting, line endings, and unrelated blocks.
pub fn remove_root_key(source: &str, key: &str) -> Result<String, BlkError> {
    if key.trim().is_empty() {
        return Err(BlkError::InvalidPatchTarget(
            "key must be non-empty".to_owned(),
        ));
    }

    let doc = parse_blk(source)?;
    let edits: Vec<(Span, String)> = doc
        .all_properties_ci(key)
        .map(|prop| (expand_full_line_span(source, prop.span), String::new()))
        .collect();
    if edits.is_empty() {
        return Ok(source.to_owned());
    }
    Ok(apply_span_replacements(source, edits))
}

/// Losslessly sets, updates, or removes top-level `hangarBlk:t="..."` in `config.blk`.
///
/// - When `value` is `Some(val)` (and non-empty after trimming), sets/updates `hangarBlk:t="<val>"`.
/// - When `value` is `None` (or empty), removes any existing root `hangarBlk` line(s) cleanly.
pub fn patch_hangar_blk(source: &str, value: Option<&str>) -> Result<String, BlkError> {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(val) => patch_root_string(source, "hangarBlk", val),
        None => remove_root_key(source, "hangarBlk"),
    }
}

/// Losslessly adds or removes `file:t="%lang/..."` entries inside `locTable { ... }` of
/// `localization.blk`.
///
/// Entries in `add_entries` and `remove_entries` may be passed either with or without the
/// `%lang/` prefix; comparisons normalize slashes and leading `%lang/` case-insensitively.
pub fn patch_localization_blk_tables(
    source: &str,
    add_entries: &[String],
    remove_entries: &[String],
) -> Result<String, BlkError> {
    let mut current = source.to_owned();
    let eol = detect_eol(&current);

    if !remove_entries.is_empty() {
        let doc = parse_blk(&current)?;
        let remove_norm: Vec<String> = remove_entries
            .iter()
            .map(|e| normalize_lang_entry(e))
            .collect();
        if let Some(loc_table) = doc.get_block_ci("locTable") {
            let mut spans_to_delete: Vec<Span> = Vec::new();
            for prop in loc_table.all_properties_ci("file") {
                if let Some(val) = prop.value.as_str() {
                    let norm = normalize_lang_entry(val);
                    if remove_norm.iter().any(|r| r.eq_ignore_ascii_case(&norm)) {
                        spans_to_delete.push(expand_full_line_span(&current, prop.span));
                    }
                }
            }
            if !spans_to_delete.is_empty() {
                let edits = spans_to_delete
                    .into_iter()
                    .map(|span| (span, String::new()))
                    .collect();
                current = apply_span_replacements(&current, edits);
            }
        }
    }

    if !add_entries.is_empty() {
        let doc = parse_blk(&current)?;
        if let Some(loc_table) = doc.get_block_ci("locTable") {
            let existing: Vec<String> = loc_table
                .all_properties_ci("file")
                .filter_map(|p| p.value.as_str())
                .map(normalize_lang_entry)
                .collect();

            let mut to_insert = Vec::new();
            for entry in add_entries {
                let norm = normalize_lang_entry(entry);
                if !existing.iter().any(|e| e.eq_ignore_ascii_case(&norm))
                    && !to_insert
                        .iter()
                        .any(|e: &String| e.eq_ignore_ascii_case(&norm))
                {
                    to_insert.push(norm);
                }
            }

            for rel in to_insert {
                let doc_now = parse_blk(&current)?;
                let Some(block_now) = doc_now.get_block_ci("locTable") else {
                    break;
                };
                let escaped = escape_blk_string(&format!("%lang/{rel}"));
                let line = format!("file:t=\"{escaped}\"");
                current = insert_line_into_block(&current, block_now, &line, eol);
            }
        }
    }

    Ok(current)
}

/// Standard ground vehicle class keys recognized by War Thunder inside `matchExpClass { ... }`
/// when a custom sight `.blk` is deployed under `UserSights/all_tanks/`.
pub const STANDARD_GROUND_MATCH_EXP_CLASSES: &[&str] = &[
    "exp_tank",
    "exp_heavy_tank",
    "exp_tank_destroyer",
    "exp_SPAA",
];

/// Ensures a UserSight `.blk` declares at least one enabled entry inside `matchExpClass { ... }`
/// so War Thunder surfaces it under `UserSights/all_tanks/` across ground vehicles.
///
/// - If any `matchExpClass` block already enables at least one class or vehicle (`:b = yes`),
///   returns `(source.to_owned(), false)` without modifying the text.
/// - Otherwise losslessly populates the 4 standard ground classes (`exp_tank`, `exp_heavy_tank`,
///   `exp_tank_destroyer`, `exp_SPAA`) into an existing `matchExpClass` block or appends a clean
///   block at EOF, preserving comments, indentation, and line endings, and returns `(patched, true)`.
pub fn ensure_sight_match_exp_class(source: &str) -> Result<(String, bool), BlkError> {
    let doc = parse_blk(source)?;
    let already_populated = doc.all_blocks_ci("matchExpClass").any(|block| {
        block
            .properties()
            .any(|prop| prop.value.as_bool() == Some(true))
    });
    if already_populated {
        return Ok((source.to_owned(), false));
    }

    let mut current = source.to_owned();
    for class_key in STANDARD_GROUND_MATCH_EXP_CLASSES {
        current = patch_block_bool(&current, "matchExpClass", class_key, true)?;
    }
    Ok((current, true))
}

/// Losslessly rewrites matching `to:t="..."` values inside `replace_tex` / `set_tex` blocks of a
/// UserSkin `.blk` (for example fixing `.tga` ↔ `.dds` extension mismatches) while preserving all
/// comments, formatting, and line endings.
///
/// Returns `(patched_source, replaced_count)`.
pub fn patch_skin_texture_targets(
    source: &str,
    replacements: &[(String, String)],
) -> Result<(String, usize), BlkError> {
    if replacements.is_empty() {
        return Ok((source.to_owned(), 0));
    }

    let doc = parse_blk(source)?;
    let mut edits: Vec<(Span, String)> = Vec::new();

    for block in doc.blocks() {
        if !block.name.eq_ignore_ascii_case("replace_tex")
            && !block.name.eq_ignore_ascii_case("set_tex")
        {
            continue;
        }
        for prop in block.all_properties_ci("to") {
            let Some(current_val) = prop.value.as_str() else {
                continue;
            };
            if let Some((_, next_val)) = replacements
                .iter()
                .find(|(old, _)| old.eq_ignore_ascii_case(current_val))
            {
                let escaped = escape_blk_string(next_val);
                edits.push((prop.value_span, format!("\"{escaped}\"")));
            }
        }
    }

    let count = edits.len();
    if count == 0 {
        return Ok((source.to_owned(), 0));
    }
    Ok((apply_span_replacements(source, edits), count))
}

fn normalize_lang_entry(raw: &str) -> String {
    let normalized = raw.trim().replace('\\', "/");
    let stripped = normalized
        .strip_prefix("%lang/")
        .or_else(|| normalized.strip_prefix("%LANG/"))
        .unwrap_or(&normalized);
    stripped.trim_start_matches('/').to_owned()
}

fn escape_blk_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn format_blk_f32(value: f32) -> String {
    let normalized = if value == 0.0 { 0.0 } else { value };
    if normalized.fract() == 0.0 {
        format!("{normalized:.1}")
    } else {
        format!("{normalized}")
    }
}

fn detect_eol(source: &str) -> &'static str {
    if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn apply_span_replacements(source: &str, mut edits: Vec<(Span, String)>) -> String {
    edits.sort_by_key(|(span, _)| span.start);
    let mut out = String::with_capacity(source.len() + 32);
    let mut cursor = 0usize;
    for (span, replacement) in edits {
        if span.start < cursor || span.end > source.len() {
            continue;
        }
        out.push_str(&source[cursor..span.start]);
        out.push_str(&replacement);
        cursor = span.end;
    }
    out.push_str(&source[cursor..]);
    out
}

fn insert_line_into_block(source: &str, block: &BlkBlock, line: &str, eol: &str) -> String {
    let child_indent = detect_block_child_indent(source, block);
    let close_brace = block.close_brace;
    let close_line_start = source[..close_brace].rfind('\n').map_or(0, |idx| idx + 1);
    let before_close_on_line = &source[close_line_start..close_brace];

    let mut out = String::with_capacity(source.len() + line.len() + 16);
    if before_close_on_line
        .bytes()
        .all(|b| b == b' ' || b == b'\t')
    {
        // Closing brace is on its own line: insert directly before `close_line_start`.
        out.push_str(&source[..close_line_start]);
        out.push_str(&child_indent);
        out.push_str(line);
        out.push_str(eol);
        out.push_str(&source[close_line_start..]);
    } else {
        // Single-line block such as `sound{}` or `sound{ volume:r=1 }`:
        // break cleanly before inserting the new property and closing brace.
        let block_line_start = source[..block.span.start]
            .rfind('\n')
            .map_or(0, |idx| idx + 1);
        let block_indent: String = source[block_line_start..block.span.start]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let before_brace = source[..close_brace].trim_end_matches([' ', '\t']);
        out.push_str(before_brace);
        out.push_str(eol);
        out.push_str(&block_indent);
        out.push_str("  ");
        out.push_str(line);
        out.push_str(eol);
        out.push_str(&block_indent);
        out.push_str(&source[close_brace..]);
    }
    out
}

fn detect_block_child_indent(source: &str, block: &BlkBlock) -> String {
    if let Some(first_item) = block.items.first() {
        let item_start = match first_item {
            crate::ast::BlkItem::Property(p) => p.span.start,
            crate::ast::BlkItem::Block(b) => b.span.start,
        };
        let line_start = source[..item_start].rfind('\n').map_or(0, |idx| idx + 1);
        let prefix = &source[line_start..item_start];
        if !prefix.is_empty() && prefix.bytes().all(|b| b == b' ' || b == b'\t') {
            return prefix.to_owned();
        }
    }

    let block_line_start = source[..block.span.start]
        .rfind('\n')
        .map_or(0, |idx| idx + 1);
    let mut base_indent: String = source[block_line_start..block.span.start]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    base_indent.push_str("  ");
    base_indent
}

fn expand_full_line_span(source: &str, span: Span) -> Span {
    let line_start = source[..span.start].rfind('\n').map_or(0, |idx| idx + 1);
    let prefix_ws = source[line_start..span.start]
        .bytes()
        .all(|b| b == b' ' || b == b'\t');
    let mut line_end = span.end;
    let bytes = source.as_bytes();
    while line_end < bytes.len() && matches!(bytes[line_end], b' ' | b'\t' | b';') {
        line_end += 1;
    }
    let suffix_eol = if line_end < bytes.len() && bytes[line_end] == b'\r' {
        if line_end + 1 < bytes.len() && bytes[line_end + 1] == b'\n' {
            line_end += 2;
        } else {
            line_end += 1;
        }
        true
    } else if line_end < bytes.len() && bytes[line_end] == b'\n' {
        line_end += 1;
        true
    } else {
        line_end == bytes.len()
    };

    if prefix_ws && suffix_eol {
        Span::new(line_start, line_end)
    } else {
        span
    }
}
