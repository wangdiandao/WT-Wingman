use serde::{Deserialize, Serialize};

use crate::ast::{BlkBlock, BlkDocument};
use crate::error::BlkError;
use crate::parser::parse_blk_bytes;

/// RGBA color used in War Thunder sight `.blk` files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SightColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl From<[u8; 4]> for SightColor {
    fn from([r, g, b, a]: [u8; 4]) -> Self {
        Self { r, g, b, a }
    }
}

/// Line primitive from a `drawLines` block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SightLine {
    /// Start point `(x1, y1)`.
    pub start: [f32; 2],
    /// End point `(x2, y2)`.
    pub end: [f32; 2],
    /// Whether the element moves with gun elevation (`move:b=yes`).
    pub move_with_gun: bool,
    /// Whether coordinates are in thousandths/mils (`thousandth:b=yes`).
    pub thousandth: bool,
    /// Whether the line is rotated radially (`radial:b=yes`).
    #[serde(default)]
    pub radial: bool,
    /// Whether radial rotation follows gun elevation (`moveRadial:b=yes`).
    #[serde(default)]
    pub move_radial: bool,
    /// Optional center of radial rotation (`radialCenter:p2` / `center:p2`).
    #[serde(default)]
    pub center: Option<[f32; 2]>,
    /// Optional radial angle in degrees (`radialAngle:r`).
    #[serde(default)]
    pub radial_angle: Option<f32>,
}

/// Circle/arc primitive from a `drawCircles` block.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SightCircle {
    /// Center point `(x, y)`.
    pub center: [f32; 2],
    /// Circle diameter.
    pub diameter: f32,
    /// Stroke thickness (`size:r=...`).
    pub thickness: f32,
    /// Angular segment `[start_deg, end_deg]` (defaults to `[0.0, 360.0]`).
    pub segment: [f32; 2],
    /// Whether the element moves with gun elevation (`move:b=yes`).
    pub move_with_gun: bool,
    /// Whether coordinates are in thousandths/mils (`thousandth:b=yes`).
    pub thousandth: bool,
}

/// Text label primitive from a `drawTexts` block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SightText {
    /// Displayed text string.
    pub text: String,
    /// Anchor position `(x, y)`.
    pub pos: [f32; 2],
    /// Text alignment (`-1` right, `0` center, `1` left).
    pub align: i32,
    /// Relative text size multiplier.
    pub size: f32,
    /// Whether the element moves with gun elevation (`move:b=yes`).
    pub move_with_gun: bool,
    /// Whether coordinates are in thousandths/mils (`thousandth:b=yes`).
    pub thousandth: bool,
    /// Whether the text uses illuminated highlight color (`highlight:b=yes`).
    pub highlight: bool,
}

/// Filled quadrilateral primitive from a `drawQuads` block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SightQuad {
    /// Top-left vertex `(x, y)`.
    pub tl: [f32; 2],
    /// Top-right vertex `(x, y)`.
    pub tr: [f32; 2],
    /// Bottom-right vertex `(x, y)`.
    pub br: [f32; 2],
    /// Bottom-left vertex `(x, y)`.
    pub bl: [f32; 2],
    /// Whether the element moves with gun elevation (`move:b=yes`).
    pub move_with_gun: bool,
    /// Whether coordinates are in thousandths/mils (`thousandth:b=yes`).
    pub thousandth: bool,
    /// Whether the quad is rotated radially (`radial:b=yes`).
    #[serde(default)]
    pub radial: bool,
    /// Whether radial rotation follows gun elevation (`moveRadial:b=yes`).
    #[serde(default)]
    pub move_radial: bool,
    /// Optional center of radial rotation (`radialCenter:p2` / `center:p2`).
    #[serde(default)]
    pub center: Option<[f32; 2]>,
    /// Optional radial angle in degrees (`radialAngle:r`).
    #[serde(default)]
    pub radial_angle: Option<f32>,
}

/// Ballistic distance tick from `crosshair_distances`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SightDistanceMark {
    /// Target distance in meters.
    pub distance: f32,
    /// Numeric label shown next to tick (if non-zero).
    pub label: Option<f32>,
    /// Optional custom tick width override (third component when non-zero).
    pub width_override: Option<f32>,
}

/// Horizontal lead/mil tick from `crosshair_hor_ranges`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SightHorRangeMark {
    /// Horizontal offset in thousandths/mils.
    pub offset: f32,
    /// Numeric label shown on the tick (if non-zero).
    pub label: Option<f32>,
}

/// Ballistic shell definition inside `ballistics { bullet { ... } }`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SightBallisticBullet {
    /// Bullet type identifiers (`bulletType:t=...`).
    #[serde(default)]
    pub bullet_types: Vec<String>,
    /// Muzzle velocity in m/s (`speed:r=...`), if specified.
    #[serde(default)]
    pub speed: Option<f32>,
    /// Projectile mass in kg (`mass:r=...`), if specified.
    #[serde(default)]
    pub mass: Option<f32>,
    /// Projectile caliber in meters (`caliber:r=...`), if specified.
    #[serde(default)]
    pub caliber: Option<f32>,
    /// Trigger group (`triggerGroup:t=...`), if specified.
    #[serde(default)]
    pub trigger_group: Option<String>,
    /// Distance marks specific to this ballistic bullet.
    #[serde(default)]
    pub distances: Vec<SightDistanceMark>,
}

/// Rangefinder display configuration extracted from `rangefinder*` properties.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SightRangefinderConfig {
    /// Horizontal offset (`rangefinderHorizontalOffset`).
    #[serde(default)]
    pub horizontal_offset: Option<f32>,
    /// Vertical offset (`rangefinderVerticalOffset`).
    #[serde(default)]
    pub vertical_offset: Option<f32>,
    /// Progress bar primary color (`rangefinderProgressBarColor1`).
    #[serde(default)]
    pub progress_bar_color1: Option<SightColor>,
    /// Progress bar secondary color (`rangefinderProgressBarColor2`).
    #[serde(default)]
    pub progress_bar_color2: Option<SightColor>,
    /// Text scale multiplier (`rangefinderTextScale`).
    #[serde(default)]
    pub text_scale: Option<f32>,
    /// Whether offsets use thousandths (`rangefinderUseThousandth`).
    #[serde(default)]
    pub use_thousandth: Option<bool>,
    /// Whether zero distance is ignored (`rangefinderIgnoreZeroDistance`).
    #[serde(default)]
    pub ignore_zero_distance: Option<bool>,
    /// Ally detection indicator offset (`rangefinderDetectAllyOffset`).
    #[serde(default)]
    pub detect_ally_offset: Option<[f32; 2]>,
    /// Ally detection text scale (`rangefinderDetectAllyTextScale` / `rangefinderDetectAllyScale`).
    #[serde(default)]
    pub detect_ally_scale: Option<f32>,
}

impl SightRangefinderConfig {
    /// Returns `true` if no rangefinder properties were set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.horizontal_offset.is_none()
            && self.vertical_offset.is_none()
            && self.progress_bar_color1.is_none()
            && self.progress_bar_color2.is_none()
            && self.text_scale.is_none()
            && self.use_thousandth.is_none()
            && self.ignore_zero_distance.is_none()
            && self.detect_ally_offset.is_none()
            && self.detect_ally_scale.is_none()
    }
}

/// Complete sight preview geometry extracted from a War Thunder UserSight `.blk`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SightGeometry {
    /// Thousandth unit mode (`"ussr"`, `"nato"`, `"real"`, `"bullet"`).
    pub thousandth_mode: Option<String>,
    /// Horizontal/vertical tick sizing (`crosshairHorVertSize:p2`).
    pub crosshair_hor_vert_size: Option<[f32; 2]>,
    /// Main distance horizontal tick sizes (`crosshairDistHorSizeMain:p2`).
    #[serde(default)]
    pub crosshair_dist_hor_size_main: Option<[f32; 2]>,
    /// Additional distance horizontal tick sizes (`crosshairDistHorSizeAdditional:p2`).
    #[serde(default)]
    pub crosshair_dist_hor_size_additional: Option<[f32; 2]>,
    /// Distance correction label position (`distanceCorrectionPos:p2`).
    #[serde(default)]
    pub distance_correction_pos: Option<[f32; 2]>,
    /// Default crosshair RGBA color.
    pub crosshair_color: Option<SightColor>,
    /// Illuminated crosshair RGBA color.
    pub crosshair_light_color: Option<SightColor>,
    /// Font size multiplier (`fontSizeMult`, default `1.0`).
    pub font_size_mult: f32,
    /// Line thickness multiplier (`lineSizeMult`, default `1.0`).
    pub line_size_mult: f32,
    /// Whether to draw the central vertical line (`drawCentralLineVert`, default `true`).
    pub draw_central_line_vert: bool,
    /// Whether to draw the central horizontal line (`drawCentralLineHorz`, default `true`).
    pub draw_central_line_horz: bool,
    /// Whether to draw the circular sight mask (`drawSightMask`, default `false`).
    pub draw_sight_mask: bool,
    /// Whether distance correction is shown (`drawDistanceCorrection`, default `true`).
    pub draw_distance_correction: bool,
    /// Whether elevation correction is applied to gun (`applyCorrectionToGun`, default `true`).
    pub apply_correction_to_gun: bool,
    /// Rangefinder configuration (`rangefinder*` properties), if any are present.
    #[serde(default)]
    pub rangefinder: Option<SightRangefinderConfig>,
    /// Ballistic bullet definitions (`ballistics { bullet { ... } }`).
    #[serde(default)]
    pub ballistics: Vec<SightBallisticBullet>,
    /// Enabled vehicle classes in `matchExpClass`.
    pub match_exp_classes: Vec<String>,
    /// Vertical ballistic distance marks.
    pub distances: Vec<SightDistanceMark>,
    /// Horizontal mil range marks.
    pub hor_ranges: Vec<SightHorRangeMark>,
    /// Custom line primitives (`drawLines`).
    pub lines: Vec<SightLine>,
    /// Custom circle/arc primitives (`drawCircles`).
    pub circles: Vec<SightCircle>,
    /// Custom text primitives (`drawTexts`).
    pub texts: Vec<SightText>,
    /// Custom quad primitives (`drawQuads`).
    pub quads: Vec<SightQuad>,
}

impl Default for SightGeometry {
    fn default() -> Self {
        Self {
            thousandth_mode: None,
            crosshair_hor_vert_size: None,
            crosshair_dist_hor_size_main: None,
            crosshair_dist_hor_size_additional: None,
            distance_correction_pos: None,
            crosshair_color: None,
            crosshair_light_color: None,
            font_size_mult: 1.0,
            line_size_mult: 1.0,
            draw_central_line_vert: true,
            draw_central_line_horz: true,
            draw_sight_mask: false,
            draw_distance_correction: true,
            apply_correction_to_gun: true,
            rangefinder: None,
            ballistics: Vec::new(),
            match_exp_classes: Vec::new(),
            distances: Vec::new(),
            hor_ranges: Vec::new(),
            lines: Vec::new(),
            circles: Vec::new(),
            texts: Vec::new(),
            quads: Vec::new(),
        }
    }
}

/// Decodes raw bytes and extracts [`SightGeometry`] in a single linear pass.
pub fn parse_sight_geometry_from_bytes(bytes: &[u8]) -> Result<SightGeometry, BlkError> {
    let (doc, _) = parse_blk_bytes(bytes)?;
    Ok(parse_sight_geometry(&doc))
}

/// Extracts [`SightGeometry`] from a parsed [`BlkDocument`].
#[must_use]
pub fn parse_sight_geometry(doc: &BlkDocument) -> SightGeometry {
    let rangefinder = extract_rangefinder(doc);
    let mut geom = SightGeometry {
        thousandth_mode: doc
            .get_property_ci("thousandth")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned),
        crosshair_hor_vert_size: doc
            .get_property_ci("crosshairHorVertSize")
            .and_then(|p| p.value.as_p2())
            .map(|[x, y]| [x as f32, y as f32]),
        crosshair_dist_hor_size_main: doc
            .get_property_ci("crosshairDistHorSizeMain")
            .and_then(|p| p.value.as_p2())
            .map(|[x, y]| [x as f32, y as f32]),
        crosshair_dist_hor_size_additional: doc
            .get_property_ci("crosshairDistHorSizeAdditional")
            .and_then(|p| p.value.as_p2())
            .map(|[x, y]| [x as f32, y as f32]),
        distance_correction_pos: doc
            .get_property_ci("distanceCorrectionPos")
            .and_then(|p| p.value.as_p2())
            .map(|[x, y]| [x as f32, y as f32]),
        crosshair_color: doc
            .get_property_ci("crosshairColor")
            .and_then(|p| p.value.as_color())
            .map(SightColor::from),
        crosshair_light_color: doc
            .get_property_ci("crosshairLightColor")
            .and_then(|p| p.value.as_color())
            .map(SightColor::from),
        font_size_mult: doc
            .get_property_ci("fontSizeMult")
            .and_then(|p| p.value.as_f64())
            .map_or(1.0, |v| v as f32),
        line_size_mult: doc
            .get_property_ci("lineSizeMult")
            .and_then(|p| p.value.as_f64())
            .map_or(1.0, |v| v as f32),
        draw_central_line_vert: doc
            .get_property_ci("drawCentralLineVert")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(true),
        draw_central_line_horz: doc
            .get_property_ci("drawCentralLineHorz")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(true),
        draw_sight_mask: doc
            .get_property_ci("drawSightMask")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false),
        draw_distance_correction: doc
            .get_property_ci("drawDistanceCorrection")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(true),
        apply_correction_to_gun: doc
            .get_property_ci("applyCorrectionToGun")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(true),
        rangefinder,
        ..SightGeometry::default()
    };

    for block in doc.blocks() {
        let name = block.name.as_str();
        if name.eq_ignore_ascii_case("matchExpClass") {
            for prop in block.properties() {
                if prop.value.as_bool() == Some(true)
                    && !geom
                        .match_exp_classes
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case(&prop.key))
                {
                    geom.match_exp_classes.push(prop.key.clone());
                }
            }
        } else if name.eq_ignore_ascii_case("crosshair_distances") {
            for prop in block.all_properties_ci("distance") {
                if let Some([d, label, width]) = prop.value.as_p3() {
                    geom.distances.push(SightDistanceMark {
                        distance: d as f32,
                        label: (label != 0.0).then_some(label as f32),
                        width_override: (width != 0.0).then_some(width as f32),
                    });
                } else if let Some([d, label]) = prop.value.as_p2() {
                    geom.distances.push(SightDistanceMark {
                        distance: d as f32,
                        label: (label != 0.0).then_some(label as f32),
                        width_override: None,
                    });
                }
            }
        } else if name.eq_ignore_ascii_case("crosshair_hor_ranges") {
            for prop in block.all_properties_ci("range") {
                if let Some([offset, label]) = prop.value.as_p2() {
                    geom.hor_ranges.push(SightHorRangeMark {
                        offset: offset as f32,
                        label: (label != 0.0).then_some(label as f32),
                    });
                }
            }
        } else if name.eq_ignore_ascii_case("drawLines") || name.eq_ignore_ascii_case("draw_lines")
        {
            extract_lines(block, &mut geom.lines);
        } else if name.eq_ignore_ascii_case("drawCircles")
            || name.eq_ignore_ascii_case("draw_circles")
        {
            extract_circles(block, &mut geom.circles);
        } else if name.eq_ignore_ascii_case("drawTexts") || name.eq_ignore_ascii_case("draw_texts")
        {
            extract_texts(block, &mut geom.texts);
        } else if name.eq_ignore_ascii_case("drawQuads") || name.eq_ignore_ascii_case("draw_quads")
        {
            extract_quads(block, &mut geom.quads);
        } else if name.eq_ignore_ascii_case("ballistics") {
            extract_ballistics(block, &mut geom.ballistics);
        }
    }

    geom
}

fn extract_rangefinder(doc: &BlkDocument) -> Option<SightRangefinderConfig> {
    let cfg = SightRangefinderConfig {
        horizontal_offset: doc
            .get_property_ci("rangefinderHorizontalOffset")
            .and_then(|p| p.value.as_f64())
            .map(|v| v as f32),
        vertical_offset: doc
            .get_property_ci("rangefinderVerticalOffset")
            .and_then(|p| p.value.as_f64())
            .map(|v| v as f32),
        progress_bar_color1: doc
            .get_property_ci("rangefinderProgressBarColor1")
            .and_then(|p| p.value.as_color())
            .map(SightColor::from),
        progress_bar_color2: doc
            .get_property_ci("rangefinderProgressBarColor2")
            .and_then(|p| p.value.as_color())
            .map(SightColor::from),
        text_scale: doc
            .get_property_ci("rangefinderTextScale")
            .and_then(|p| p.value.as_f64())
            .map(|v| v as f32),
        use_thousandth: doc
            .get_property_ci("rangefinderUseThousandth")
            .and_then(|p| p.value.as_bool()),
        ignore_zero_distance: doc
            .get_property_ci("rangefinderIgnoreZeroDistance")
            .and_then(|p| p.value.as_bool()),
        detect_ally_offset: doc
            .get_property_ci("rangefinderDetectAllyOffset")
            .and_then(|p| p.value.as_p2())
            .map(|[x, y]| [x as f32, y as f32]),
        detect_ally_scale: doc
            .get_property_ci("rangefinderDetectAllyTextScale")
            .or_else(|| doc.get_property_ci("rangefinderDetectAllyScale"))
            .and_then(|p| p.value.as_f64())
            .map(|v| v as f32),
    };
    (!cfg.is_empty()).then_some(cfg)
}

fn extract_distance_marks(block: &BlkBlock, out: &mut Vec<SightDistanceMark>) {
    for prop in block.all_properties_ci("distance") {
        if let Some([d, label, width]) = prop.value.as_p3() {
            out.push(SightDistanceMark {
                distance: d as f32,
                label: (label != 0.0).then_some(label as f32),
                width_override: (width != 0.0).then_some(width as f32),
            });
        } else if let Some([d, label]) = prop.value.as_p2() {
            out.push(SightDistanceMark {
                distance: d as f32,
                label: (label != 0.0).then_some(label as f32),
                width_override: None,
            });
        }
    }
}

fn extract_ballistics(block: &BlkBlock, out: &mut Vec<SightBallisticBullet>) {
    for bullet_block in block.all_blocks_ci("bullet") {
        let bullet_types: Vec<String> = bullet_block
            .all_properties_ci("bulletType")
            .filter_map(|p| p.value.as_str())
            .map(str::to_owned)
            .collect();
        let speed = bullet_block
            .get_property_ci("speed")
            .and_then(|p| p.value.as_f64())
            .map(|v| v as f32);
        let mass = bullet_block
            .get_property_ci("mass")
            .and_then(|p| p.value.as_f64())
            .map(|v| v as f32);
        let caliber = bullet_block
            .get_property_ci("caliber")
            .and_then(|p| p.value.as_f64())
            .map(|v| v as f32);
        let trigger_group = bullet_block
            .get_property_ci("triggerGroup")
            .and_then(|p| p.value.as_str())
            .map(str::to_owned);

        let mut distances = Vec::new();
        extract_distance_marks(bullet_block, &mut distances);
        for dist_block in bullet_block.all_blocks_ci("crosshair_distances") {
            extract_distance_marks(dist_block, &mut distances);
        }

        out.push(SightBallisticBullet {
            bullet_types,
            speed,
            mass,
            caliber,
            trigger_group,
            distances,
        });
    }
}

fn extract_radial_fields(block: &BlkBlock) -> (bool, bool, Option<[f32; 2]>, Option<f32>) {
    let radial = block
        .get_property_ci("radial")
        .and_then(|p| p.value.as_bool())
        .unwrap_or(false);
    let move_radial = block
        .get_property_ci("moveRadial")
        .or_else(|| block.get_property_ci("move_radial"))
        .and_then(|p| p.value.as_bool())
        .unwrap_or(false);
    let center = block
        .get_property_ci("radialCenter")
        .or_else(|| block.get_property_ci("center"))
        .and_then(|p| p.value.as_p2())
        .map(|[x, y]| [x as f32, y as f32]);
    let radial_angle = block
        .get_property_ci("radialAngle")
        .or_else(|| block.get_property_ci("radial_angle"))
        .and_then(|p| p.value.as_f64())
        .map(|v| v as f32);
    (radial, move_radial, center, radial_angle)
}

fn extract_lines(block: &BlkBlock, out: &mut Vec<SightLine>) {
    out.reserve(block.items.len());
    for line_block in block.all_blocks_ci("line") {
        let Some([x1, y1, x2, y2]) = line_block
            .get_property_ci("line")
            .and_then(|p| p.value.as_p4())
        else {
            continue;
        };
        let move_with_gun = line_block
            .get_property_ci("move")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        let thousandth = line_block
            .get_property_ci("thousandth")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        let (radial, move_radial, center, radial_angle) = extract_radial_fields(line_block);
        out.push(SightLine {
            start: [x1 as f32, y1 as f32],
            end: [x2 as f32, y2 as f32],
            move_with_gun,
            thousandth,
            radial,
            move_radial,
            center,
            radial_angle,
        });
    }
}

fn extract_circles(block: &BlkBlock, out: &mut Vec<SightCircle>) {
    out.reserve(block.items.len());
    for circle_block in block.all_blocks_ci("circle") {
        let center = circle_block
            .get_property_ci("pos")
            .and_then(|p| p.value.as_p2())
            .map_or([0.0, 0.0], |[x, y]| [x as f32, y as f32]);
        let Some(diameter) = circle_block
            .get_property_ci("diameter")
            .and_then(|p| p.value.as_f64())
        else {
            continue;
        };
        let thickness = circle_block
            .get_property_ci("size")
            .and_then(|p| p.value.as_f64())
            .map_or(1.0, |v| v as f32);
        let segment = circle_block
            .get_property_ci("segment")
            .and_then(|p| p.value.as_p2())
            .map_or([0.0, 360.0], |[a, b]| [a as f32, b as f32]);
        let move_with_gun = circle_block
            .get_property_ci("move")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        let thousandth = circle_block
            .get_property_ci("thousandth")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        out.push(SightCircle {
            center,
            diameter: diameter as f32,
            thickness,
            segment,
            move_with_gun,
            thousandth,
        });
    }
}

fn extract_texts(block: &BlkBlock, out: &mut Vec<SightText>) {
    out.reserve(block.items.len());
    for text_block in block.all_blocks_ci("text") {
        let Some(text) = text_block
            .get_property_ci("text")
            .and_then(|p| p.value.as_str())
        else {
            continue;
        };
        let pos = text_block
            .get_property_ci("pos")
            .and_then(|p| p.value.as_p2())
            .map_or([0.0, 0.0], |[x, y]| [x as f32, y as f32]);
        let align = text_block
            .get_property_ci("align")
            .and_then(|p| p.value.as_i64())
            .map_or(0, |v| v as i32);
        let size = text_block
            .get_property_ci("size")
            .and_then(|p| p.value.as_f64())
            .map_or(1.0, |v| v as f32);
        let move_with_gun = text_block
            .get_property_ci("move")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        let thousandth = text_block
            .get_property_ci("thousandth")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        let highlight = text_block
            .get_property_ci("highlight")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        out.push(SightText {
            text: text.to_owned(),
            pos,
            align,
            size,
            move_with_gun,
            thousandth,
            highlight,
        });
    }
}

fn extract_quads(block: &BlkBlock, out: &mut Vec<SightQuad>) {
    out.reserve(block.items.len());
    for quad_block in block.all_blocks_ci("quad") {
        let (Some(tl), Some(tr), Some(br), Some(bl)) = (
            quad_block
                .get_property_ci("tl")
                .and_then(|p| p.value.as_p2()),
            quad_block
                .get_property_ci("tr")
                .and_then(|p| p.value.as_p2()),
            quad_block
                .get_property_ci("br")
                .and_then(|p| p.value.as_p2()),
            quad_block
                .get_property_ci("bl")
                .and_then(|p| p.value.as_p2()),
        ) else {
            continue;
        };
        let move_with_gun = quad_block
            .get_property_ci("move")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        let thousandth = quad_block
            .get_property_ci("thousandth")
            .and_then(|p| p.value.as_bool())
            .unwrap_or(false);
        let (radial, move_radial, center, radial_angle) = extract_radial_fields(quad_block);
        out.push(SightQuad {
            tl: [tl[0] as f32, tl[1] as f32],
            tr: [tr[0] as f32, tr[1] as f32],
            br: [br[0] as f32, br[1] as f32],
            bl: [bl[0] as f32, bl[1] as f32],
            move_with_gun,
            thousandth,
            radial,
            move_radial,
            center,
            radial_angle,
        });
    }
}
