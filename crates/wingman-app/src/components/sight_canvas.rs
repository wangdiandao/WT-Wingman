//! Native GPUI `canvas` tank sight reticle renderer and full-window Reticle Lightbox for War
//! Thunder `UserSights` `.blk` files.
//!
//! Renders [`wingman_blk::SightGeometry`] directly on the GPU using batched GPUI vector paths and
//! viewport-culled shaped text without intermediate bitmap rasterization:
//! - Maps War Thunder thousandths/mils (`thousandth:b=yes`) and normalized screen coordinates
//!   (`thousandth:b=no`) with aspect-preserving optics projection.
//! - Batches filled quads, central crosshairs, ballistic distance ticks, horizontal lead ticks,
//!   `drawLines`, and `drawCircles` into minimal GPU draw calls so SideSheet slide-in animations
//!   remain silky smooth even on complex 1000+ line custom sights.
//! - Renders an identical fixed-height optics container across `Loading`, `Ready`, and `Error`
//!   states, keeping the bottom-right multi-`.blk` switcher always visible and interactive.
//! - Supports clicking the canvas or top-right zoom button to open a full-window Reticle Lightbox
//!   (`render_sight_lightbox`) with live Day/Night, illumination, and multi-`.blk` switching.

use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, FocusHandle, Font, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, PathBuilder, Pixels, Point, Role, SharedString,
    StatefulInteractiveElement, Styled, TextAlign, TextRun, Window, anchored, black, canvas,
    deferred, div, fill, point, px, rgba, white,
};
use gpui_base::TestSupportExt as _;
use gpui_material::foundation::{ZLayer, monospace_font_family};
use gpui_material::theme::TypeRole;
use gpui_material::{LinearProgress, Text, Tooltip};
use gpui_material_symbols::Symbol;
use wingman_blk::{SightBallisticBullet, SightColor, SightDistanceMark, SightGeometry};

use crate::icons::symbol_icon;
use crate::theme::argb_hsla;

/// Default canvas height in pixels (`410 × 260` inside a `450px` SideSheet).
pub const SIGHT_CANVAS_HEIGHT_PX: f32 = 260.0;

/// Corner radius in pixels applied to the sight optics canvas frame.
pub const SIGHT_CANVAS_CORNER_RADIUS_PX: f32 = 14.0;

/// Default horizontal half-FOV in USSR thousandths/mils (`±45` mils across full width).
pub const SIGHT_DEFAULT_HALF_FOV_MILS: f32 = 45.0;

/// Upper bound on stroked segments painted per pass so pathological `.blk` files stay 60–144fps.
const MAX_LINE_SEGMENTS_PER_PASS: usize = 3000;
/// Upper bound on shaped text labels per frame so 200+ `drawTexts` sights never stall animations.
const MAX_SHAPED_TEXTS_PER_FRAME: usize = 120;

/// Daylight sky backdrop color (muted steel-slate, high contrast for dark reticles).
const DAY_SKY_ARGB: u32 = 0xFFB8_C4CC;
/// Daylight ground horizon color (muted desert-olive slate).
const DAY_GROUND_ARGB: u32 = 0xFFA4_A99E;
/// Subtle horizon line color in day mode.
const DAY_HORIZON_ARGB: u32 = 0xFF8C_948C;
/// Night optics backdrop color (deep glare-free charcoal-navy).
const NIGHT_BG_ARGB: u32 = 0xFF0E_1318;
/// Night ground subtle shade.
const NIGHT_GROUND_ARGB: u32 = 0xFF12_1920;

/// Default non-illuminated reticle color on daylight backdrop (crisp charcoal black).
const DEFAULT_DAY_RETICLE_ARGB: u32 = 0xFF14_181C;
/// Fallback non-illuminated reticle color when dark strokes would vanish on night backdrop.
const DEFAULT_NIGHT_RETICLE_ARGB: u32 = 0xFFC8_D3DC;
/// Classic War Thunder warm red/amber illuminated reticle fallback color.
const DEFAULT_ILLUMINATED_ARGB: u32 = 0xFFFF_4A2B;

/// Optical magnification preset for [`SightCanvasState`] (used in the fullscreen Reticle Lightbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SightZoomPreset {
    /// Standard `1x` wide optics view (`±45` mils).
    #[default]
    X1,
    /// Medium `4x` optical magnification.
    X4,
    /// High `8x` optical magnification for fine stadia & ballistic inspection.
    X8,
}

impl SightZoomPreset {
    /// All supported zoom presets in ascending magnification order.
    pub const ALL: [Self; 3] = [Self::X1, Self::X4, Self::X8];

    /// Optical magnification scale factor applied to thousandth/mil coordinates.
    #[must_use]
    pub const fn factor(self) -> f32 {
        match self {
            Self::X1 => 1.0,
            Self::X4 => 4.0,
            Self::X8 => 8.0,
        }
    }

    /// Concise display label (`"1x"`, `"4x"`, `"8x"`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::X1 => "1x",
            Self::X4 => "4x",
            Self::X8 => "8x",
        }
    }

    /// Stable element ID suffix for this zoom preset.
    #[must_use]
    pub const fn id_suffix(self) -> &'static str {
        match self {
            Self::X1 => "1x",
            Self::X4 => "4x",
            Self::X8 => "8x",
        }
    }
}

/// Minimum gun-elevation zeroing offset in mils supported by the lightbox control.
pub const SIGHT_ELEVATION_MIN_MILS: i32 = -20;
/// Maximum gun-elevation zeroing offset in mils supported by the lightbox control.
pub const SIGHT_ELEVATION_MAX_MILS: i32 = 40;
/// Step increment in mils for the lightbox gun-elevation zeroing buttons.
pub const SIGHT_ELEVATION_STEP_MILS: i32 = 2;

/// Caller-owned UI state for [`render_sight_canvas`] and [`render_sight_lightbox`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SightCanvasState {
    /// `false` = muted daylight sky/horizon backdrop; `true` = deep dark night optics backdrop.
    pub night_bg: bool,
    /// `true` = illuminated reticle (`crosshair_light_color` or warm red/amber fallback).
    pub illuminated: bool,
    /// Index of the currently previewed `.blk` file in `blk_files`.
    pub selected_blk_idx: usize,
    /// Optical magnification preset (`1x` / `4x` / `8x`) active in the fullscreen lightbox.
    pub zoom_preset: SightZoomPreset,
    /// Gun-elevation zeroing offset in mils driving `move_with_gun` and `move_radial` elements.
    pub elevation_offset_mils: i32,
}

impl SightCanvasState {
    /// Returns a copy with `night_bg` toggled.
    #[must_use]
    pub const fn toggled_night_bg(self) -> Self {
        Self {
            night_bg: !self.night_bg,
            ..self
        }
    }

    /// Returns a copy with `illuminated` toggled.
    #[must_use]
    pub const fn toggled_illuminated(self) -> Self {
        Self {
            illuminated: !self.illuminated,
            ..self
        }
    }

    /// Returns a copy with `zoom_preset` updated.
    #[must_use]
    pub const fn with_zoom_preset(self, zoom_preset: SightZoomPreset) -> Self {
        Self {
            zoom_preset,
            ..self
        }
    }

    /// Returns a copy stepping `elevation_offset_mils` by `delta_mils` (clamped to
    /// `[SIGHT_ELEVATION_MIN_MILS, SIGHT_ELEVATION_MAX_MILS]`).
    #[must_use]
    pub fn stepped_elevation(self, delta_mils: i32) -> Self {
        let next = self
            .elevation_offset_mils
            .saturating_add(delta_mils)
            .clamp(SIGHT_ELEVATION_MIN_MILS, SIGHT_ELEVATION_MAX_MILS);
        Self {
            elevation_offset_mils: next,
            ..self
        }
    }

    /// Returns a copy with `elevation_offset_mils` reset to `0`.
    #[must_use]
    pub const fn reset_elevation(self) -> Self {
        Self {
            elevation_offset_mils: 0,
            ..self
        }
    }

    /// Returns a copy stepping `selected_blk_idx` by `delta` (wrapping cleanly across `count`).
    #[must_use]
    pub fn stepped_blk(self, delta: isize, count: usize) -> Self {
        if count == 0 {
            return Self {
                selected_blk_idx: 0,
                ..self
            };
        }
        let current = self.selected_blk_idx.min(count - 1) as isize;
        let next = (current + delta).rem_euclid(count as isize) as usize;
        Self {
            selected_blk_idx: next,
            ..self
        }
    }
}

/// Callback invoked when the user interacts with [`render_sight_canvas`] controls.
pub type SightCanvasStateChangeFn = Rc<dyn Fn(SightCanvasState, &mut Window, &mut App)>;

/// Action callback taking no payload (used for opening/closing the Reticle Lightbox).
pub type SightCanvasActionFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Content state rendered inside the fixed-height sight optics frame.
#[derive(Debug, Clone)]
pub enum SightCanvasContent<'a> {
    /// Initial fast parse in flight (`< 180ms`): renders a calm optics aperture backdrop with
    /// zero loading bar or text so typical ~3ms `.blk` parses never flash `"Loading..."`.
    Pending,
    /// Selected `.blk` file is still being parsed after the debounce threshold (`>= 180ms`).
    Loading,
    /// Parsed [`SightGeometry`] ready for GPU vector rendering.
    Ready(&'a SightGeometry),
    /// Selected `.blk` failed to parse (e.g. binary `.blk` or syntax error).
    Error(SharedString),
}

/// Localized labels for [`render_sight_canvas`] and [`render_sight_lightbox`] floating controls.
#[derive(Debug, Clone)]
pub struct SightCanvasLabels {
    /// Tooltip / accessible label when switching to Night backdrop.
    pub switch_to_night: SharedString,
    /// Tooltip / accessible label when switching to Day backdrop.
    pub switch_to_day: SharedString,
    /// Tooltip / accessible label for toggling reticle illumination.
    pub toggle_illumination: SharedString,
    /// Tooltip / accessible label for selecting the previous `.blk` file.
    pub prev_blk: SharedString,
    /// Tooltip / accessible label for selecting the next `.blk` file.
    pub next_blk: SharedString,
    /// Tooltip / accessible label for opening the full-window Reticle Lightbox.
    pub open_lightbox: SharedString,
    /// Tooltip / accessible label for closing the full-window Reticle Lightbox.
    pub close_lightbox: SharedString,
    /// Concise status label displayed while loading `.blk` geometry.
    pub loading: SharedString,
}

impl Default for SightCanvasLabels {
    fn default() -> Self {
        Self {
            switch_to_night: "Night background".into(),
            switch_to_day: "Day background".into(),
            toggle_illumination: "Illuminate reticle".into(),
            prev_blk: "Previous sight file".into(),
            next_blk: "Next sight file".into(),
            open_lightbox: "Expand reticle preview".into(),
            close_lightbox: "Close preview".into(),
            loading: "Loading reticle...".into(),
        }
    }
}

/// Input properties for [`render_sight_canvas`].
#[derive(Clone)]
pub struct SightCanvasProps<'a> {
    /// Stable prefix used to derive unique [`gpui::ElementId`]s for controls.
    pub id_prefix: SharedString,
    /// Active content state (`Loading`, `Ready(&SightGeometry)`, or `Error(msg)`).
    pub content: SightCanvasContent<'a>,
    /// Current caller-owned view state (day/night, illumination, selected `.blk` index).
    pub state: SightCanvasState,
    /// Display labels (file names) for available `.blk` files in this sight pack. When more than
    /// one entry is supplied, a compact prev/next switcher pill is always shown at the
    /// bottom-right across `Loading`, `Ready`, and `Error` states.
    pub blk_files: &'a [String],
    /// Canvas height in logical pixels (defaults to [`SIGHT_CANVAS_HEIGHT_PX`]).
    pub height_px: f32,
    /// Optional callback triggered when clicking the reticle canvas or top-right zoom button to
    /// open [`render_sight_lightbox`].
    pub on_open_lightbox: Option<SightCanvasActionFn>,
    /// UI labels for floating controls.
    pub labels: SightCanvasLabels,
    /// When `true` (used by [`render_sight_lightbox`]), renders compact optical zoom presets
    /// (`1x` / `4x` / `8x`) and gun-elevation zeroing offset controls.
    pub show_optics_tuning: bool,
}

impl<'a> SightCanvasProps<'a> {
    /// Creates default `Ready` props for `geometry`, `state`, and `blk_files`.
    pub fn new(
        id_prefix: impl Into<SharedString>,
        geometry: &'a SightGeometry,
        state: SightCanvasState,
        blk_files: &'a [String],
    ) -> Self {
        Self::with_content(
            id_prefix,
            SightCanvasContent::Ready(geometry),
            state,
            blk_files,
        )
    }

    /// Creates props with an explicit [`SightCanvasContent`] (`Loading`, `Ready`, or `Error`).
    pub fn with_content(
        id_prefix: impl Into<SharedString>,
        content: SightCanvasContent<'a>,
        state: SightCanvasState,
        blk_files: &'a [String],
    ) -> Self {
        Self {
            id_prefix: id_prefix.into(),
            content,
            state,
            blk_files,
            height_px: SIGHT_CANVAS_HEIGHT_PX,
            on_open_lightbox: None,
            labels: SightCanvasLabels::default(),
            show_optics_tuning: false,
        }
    }
}

/// Input properties for [`render_sight_lightbox`].
#[derive(Clone)]
pub struct SightLightboxProps<'a> {
    /// Stable prefix used to derive unique [`gpui::ElementId`]s for the lightbox overlay.
    pub id_prefix: SharedString,
    /// Active content state (`Loading`, `Ready(&SightGeometry)`, or `Error(msg)`).
    pub content: SightCanvasContent<'a>,
    /// Current live view state (day/night, illumination, selected `.blk` index).
    pub state: SightCanvasState,
    /// Available `.blk` files for live multi-`.blk` switching inside the lightbox.
    pub blk_files: &'a [String],
    /// Optional focus handle bound on the backdrop so pressing `Escape` closes the lightbox.
    pub focus_handle: Option<&'a FocusHandle>,
    /// Localized UI labels for lightbox & optics controls.
    pub labels: SightCanvasLabels,
}

impl<'a> SightLightboxProps<'a> {
    /// Creates default lightbox props for `content`, `state`, and `blk_files`.
    pub fn new(
        id_prefix: impl Into<SharedString>,
        content: SightCanvasContent<'a>,
        state: SightCanvasState,
        blk_files: &'a [String],
    ) -> Self {
        Self {
            id_prefix: id_prefix.into(),
            content,
            state,
            blk_files,
            focus_handle: None,
            labels: SightCanvasLabels::default(),
        }
    }
}

/// Coordinate projection mapping War Thunder sight coordinates into canvas pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SightViewport {
    /// Canvas bounds in window logical pixels.
    pub bounds: Bounds<Pixels>,
    /// Center point `(cx, cy)` of the reticle in window logical pixels.
    pub center: Point<Pixels>,
    /// Pixels per mil (adjusted for `thousandth_mode`).
    pub px_per_mil: f32,
    /// Pixels per normalized screen unit (`thousandth:b=no`, where `±0.5` spans viewport height).
    pub px_per_norm: f32,
    /// Vertical elevation offset in mils applied to elements with `move_with_gun == true`.
    pub elevation_offset_mils: f32,
    /// Radius in pixels of the decorative circular optics aperture.
    pub aperture_radius_px: f32,
}

impl SightViewport {
    /// Builds a [`SightViewport`] for `bounds` and `thousandth_mode`.
    #[must_use]
    pub fn from_bounds(bounds: Bounds<Pixels>, thousandth_mode: Option<&str>) -> Self {
        let w = f32::from(bounds.size.width).max(1.0);
        let h = f32::from(bounds.size.height).max(1.0);
        let center = point(bounds.origin.x + px(w * 0.5), bounds.origin.y + px(h * 0.5));
        let mode_scale = thousandth_mode_scale(thousandth_mode);
        let px_per_mil = (w / (2.0 * SIGHT_DEFAULT_HALF_FOV_MILS)) * mode_scale;
        let px_per_norm = h;
        let aperture_radius_px = (w.min(h) * 0.46).max(24.0);

        Self {
            bounds,
            center,
            px_per_mil,
            px_per_norm,
            elevation_offset_mils: 0.0,
            aperture_radius_px,
        }
    }

    /// Applies optical magnification (`1x` / `4x` / `8x`) to mil coordinates and sets the
    /// gun-elevation zeroing offset in mils for `move_with_gun` / `move_radial` elements.
    #[must_use]
    pub fn with_zoom_and_elevation(
        mut self,
        zoom: SightZoomPreset,
        elevation_offset_mils: f32,
    ) -> Self {
        self.px_per_mil *= zoom.factor();
        self.elevation_offset_mils = elevation_offset_mils;
        self
    }

    /// Maps a War Thunder sight coordinate `[x, y]` into window logical pixels.
    #[must_use]
    pub fn map_point(&self, pos: [f32; 2], thousandth: bool, move_with_gun: bool) -> Point<Pixels> {
        let scale = self.unit_scale(thousandth);
        let elev_px = if move_with_gun {
            self.elevation_offset_mils * self.px_per_mil
        } else {
            0.0
        };
        point(
            self.center.x + px(pos[0] * scale),
            self.center.y + px(pos[1] * scale + elev_px),
        )
    }

    /// Maps a potentially radially-rotated War Thunder sight coordinate into window logical pixels.
    ///
    /// When `radial` is `true`, rotates `pos` around `center.unwrap_or([0.0, 0.0])` by
    /// `radial_angle.unwrap_or(0.0)` degrees (plus `elevation_offset_mils` degrees when
    /// `move_radial` is `true`), then applies [`Self::map_point`].
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn map_radial_point(
        &self,
        pos: [f32; 2],
        thousandth: bool,
        move_with_gun: bool,
        radial: bool,
        move_radial: bool,
        center: Option<[f32; 2]>,
        radial_angle: Option<f32>,
    ) -> Point<Pixels> {
        let transformed = if radial {
            let base_deg = radial_angle.unwrap_or(0.0);
            let total_deg = if move_radial {
                base_deg + self.elevation_offset_mils
            } else {
                base_deg
            };
            if total_deg.is_finite() && total_deg.abs() > 1e-4 {
                rotate_sight_point(pos, center.unwrap_or([0.0, 0.0]), total_deg)
            } else {
                pos
            }
        } else {
            pos
        };
        self.map_point(transformed, thousandth, move_with_gun)
    }

    /// Returns pixels per coordinate unit for `thousandth` mode vs normalized mode.
    #[must_use]
    pub const fn unit_scale(&self, thousandth: bool) -> f32 {
        if thousandth {
            self.px_per_mil
        } else {
            self.px_per_norm
        }
    }

    /// Returns `true` when `p` lies inside the canvas bounds (with `margin_px` slack).
    #[must_use]
    pub fn contains_with_margin(&self, p: Point<Pixels>, margin_px: f32) -> bool {
        let x = f32::from(p.x);
        let y = f32::from(p.y);
        let left = f32::from(self.bounds.origin.x) - margin_px;
        let right = f32::from(self.bounds.origin.x + self.bounds.size.width) + margin_px;
        let top = f32::from(self.bounds.origin.y) - margin_px;
        let bottom = f32::from(self.bounds.origin.y + self.bounds.size.height) + margin_px;
        x >= left && x <= right && y >= top && y <= bottom
    }

    /// Fast axis-aligned bounding-box intersection check for a line segment against `self.bounds`.
    #[must_use]
    fn segment_intersects(&self, p1: Point<Pixels>, p2: Point<Pixels>, margin_px: f32) -> bool {
        let x1 = f32::from(p1.x);
        let y1 = f32::from(p1.y);
        let x2 = f32::from(p2.x);
        let y2 = f32::from(p2.y);
        if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {
            return false;
        }
        let left = f32::from(self.bounds.origin.x) - margin_px;
        let right = f32::from(self.bounds.origin.x + self.bounds.size.width) + margin_px;
        let top = f32::from(self.bounds.origin.y) - margin_px;
        let bottom = f32::from(self.bounds.origin.y + self.bounds.size.height) + margin_px;
        !(x1.max(x2) < left || x1.min(x2) > right || y1.max(y2) < top || y1.min(y2) > bottom)
    }
}

/// Returns the angular scaling factor relative to USSR 6000-mil scale for War Thunder's
/// `thousandth` property (`"ussr"`, `"nato"`, `"real"`, `"bullet"`).
#[must_use]
pub fn thousandth_mode_scale(mode: Option<&str>) -> f32 {
    match mode.map(str::trim) {
        Some(m) if m.eq_ignore_ascii_case("nato") => 6000.0 / 6400.0,
        Some(m) if m.eq_ignore_ascii_case("real") || m.eq_ignore_ascii_case("bullet") => {
            6000.0 / (2.0 * PI * 1000.0)
        }
        _ => 1.0,
    }
}

/// Rotates a 2D sight coordinate `pos` clockwise around `pivot` by `angle_deg` degrees.
#[must_use]
pub fn rotate_sight_point(pos: [f32; 2], pivot: [f32; 2], angle_deg: f32) -> [f32; 2] {
    let rad = angle_deg.to_radians();
    let (sin_a, cos_a) = rad.sin_cos();
    let dx = pos[0] - pivot[0];
    let dy = pos[1] - pivot[1];
    [
        pivot[0] + dx * cos_a - dy * sin_a,
        pivot[1] + dx * sin_a + dy * cos_a,
    ]
}

/// Representative static ballistic drop in mils for a target distance in meters so
/// `crosshair_distances` ticks display with natural progressive spacing in preview mode.
#[must_use]
pub fn ballistic_drop_mils(distance_meters: f32) -> f32 {
    let d = distance_meters.max(0.0);
    let km = d / 1000.0;
    (d / 200.0) * 1.15 + km * km * 2.2
}

/// Computes ballistic drop in mils for a `ballistics { bullet { ... } }` mark, using physical
/// muzzle velocity (`speed` in m/s) when available and falling back to [`ballistic_drop_mils`].
#[must_use]
pub fn ballistic_drop_mils_for_speed(distance_meters: f32, speed_mps: Option<f32>) -> f32 {
    let d = distance_meters.max(0.0);
    if let Some(speed) = speed_mps
        && speed.is_finite()
        && speed > 50.0
    {
        let time_s = d / speed;
        let drop_m = 0.5 * 9.81 * time_s * time_s;
        let rad = if d > 1e-3 { drop_m / d } else { 0.0 };
        return (rad * 1000.0).min(120.0);
    }
    ballistic_drop_mils(d)
}

/// Converts a [`SightColor`] into GPUI [`Hsla`].
#[must_use]
pub fn sight_color_to_hsla(c: SightColor) -> Hsla {
    let hex = ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | (c.a as u32);
    rgba(hex).into()
}

/// Resolves the primary reticle stroke/fill color and highlighted color for the active backdrop
/// and illumination settings, guaranteeing strong legibility even when a `.blk` specifies pure
/// black on a night backdrop.
#[must_use]
pub fn resolve_reticle_colors(geometry: &SightGeometry, state: SightCanvasState) -> (Hsla, Hsla) {
    let illuminated_color = geometry
        .crosshair_light_color
        .filter(|c| c.a > 0)
        .map(sight_color_to_hsla)
        .unwrap_or_else(|| argb_hsla(DEFAULT_ILLUMINATED_ARGB));

    if state.illuminated {
        return (illuminated_color, illuminated_color);
    }

    let base_color = match geometry.crosshair_color.filter(|c| c.a > 0) {
        Some(c) => {
            let luma =
                (0.2126 * f32::from(c.r) + 0.7152 * f32::from(c.g) + 0.0722 * f32::from(c.b))
                    / 255.0;
            if state.night_bg && luma < 0.22 {
                argb_hsla(DEFAULT_NIGHT_RETICLE_ARGB)
            } else {
                sight_color_to_hsla(c)
            }
        }
        None => argb_hsla(if state.night_bg {
            DEFAULT_NIGHT_RETICLE_ARGB
        } else {
            DEFAULT_DAY_RETICLE_ARGB
        }),
    };

    (base_color, illuminated_color)
}

/// Formats numeric tick labels cleanly (`4.0` -> `"4"`, `2.5` -> `"2.5"`).
#[must_use]
pub fn format_sight_number(value: f32) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if (value.fract()).abs() < 1e-3 {
        format!("{}", value.round() as i64)
    } else {
        let formatted = format!("{value:.1}");
        formatted
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

/// Renders the interactive native GPUI tank sight preview canvas with floating optics controls.
///
/// Always renders the exact same `h(px(props.height_px))` rounded optics frame across `Loading`,
/// `Ready`, and `Error` states, keeping the multi-`.blk` switcher visible and interactive whenever
/// `props.blk_files.len() > 1`.
pub fn render_sight_canvas(
    props: SightCanvasProps<'_>,
    on_state_change: Option<SightCanvasStateChangeFn>,
    _window: &Window,
    cx: &App,
) -> AnyElement {
    let prefix = props.id_prefix;
    let state = props.state;
    let mono_family = monospace_font_family(cx);
    let blk_count = props.blk_files.len();
    let active_blk_idx = if blk_count == 0 {
        0
    } else {
        state.selected_blk_idx.min(blk_count - 1)
    };
    let active_blk_label = props.blk_files.get(active_blk_idx).map(|name| {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let full = format!("{}/{blk_count} · {base}", active_blk_idx + 1);
        truncate_chars(&full, 24)
    });

    let is_ready = matches!(props.content, SightCanvasContent::Ready(_));
    let on_open_lb_canvas = if is_ready {
        props.on_open_lightbox.clone()
    } else {
        None
    };
    let on_open_lb_btn = if is_ready {
        props.on_open_lightbox.clone()
    } else {
        None
    };

    let stage_bg = if state.night_bg {
        argb_hsla(NIGHT_BG_ARGB)
    } else {
        argb_hsla(DAY_SKY_ARGB)
    };
    let stage_fg = if state.night_bg {
        white().opacity(0.84)
    } else {
        argb_hsla(DEFAULT_DAY_RETICLE_ARGB).opacity(0.84)
    };

    let main_stage: AnyElement = match props.content {
        SightCanvasContent::Ready(geom) => {
            let geometry = geom.clone();
            let reticle_canvas = canvas(
                |_bounds, _window, _cx| {},
                move |bounds, (), window, cx| {
                    paint_sight_scene(bounds, &geometry, state, &mono_family, window, cx);
                },
            )
            .size_full();
            let has_lb = on_open_lb_canvas.is_some();
            div()
                .id(SharedString::from(format!("{prefix}-canvas-hit")))
                .size_full()
                .when(has_lb, |el| el.cursor_pointer())
                .when_some(on_open_lb_canvas, |el, cb| {
                    el.on_click(move |_, window, cx| cb(window, cx))
                })
                .child(reticle_canvas)
                .into_any_element()
        }
        SightCanvasContent::Pending => {
            let aperture_diam = (props.height_px * 0.72).max(120.0);
            div()
                .id(SharedString::from(format!("{prefix}-pending-stage")))
                .size_full()
                .bg(stage_bg)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(aperture_diam))
                        .rounded_full()
                        .border_1()
                        .border_color(stage_fg.opacity(0.14)),
                )
                .into_any_element()
        }
        SightCanvasContent::Loading => div()
            .id(SharedString::from(format!("{prefix}-loading-stage")))
            .size_full()
            .bg(stage_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .px(px(24.))
            .child(
                div().w(px(140.)).child(
                    LinearProgress::new(
                        SharedString::from(format!("{prefix}-loading-bar")),
                        props.labels.loading.clone(),
                    )
                    .indeterminate(),
                ),
            )
            .child(Text::label_medium(props.labels.loading.clone()).color_override(stage_fg))
            .into_any_element(),
        SightCanvasContent::Error(err_msg) => div()
            .id(SharedString::from(format!("{prefix}-error-stage")))
            .size_full()
            .bg(stage_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(24.))
            .child(
                symbol_icon(Symbol::WARNING)
                    .size(px(28.))
                    .color_override(stage_fg.opacity(0.75)),
            )
            .child(
                Text::label_medium(err_msg)
                    .id(SharedString::from(format!("{prefix}-error-label")))
                    .color_override(stage_fg),
            )
            .test_support()
            .into_any_element(),
    };

    // Floating bottom-left optics toggles: Day/Night backdrop + Reticle illumination
    let day_night_symbol = if state.night_bg {
        Symbol::LIGHT_MODE
    } else {
        Symbol::DARK_MODE
    };
    let day_night_label = if state.night_bg {
        props.labels.switch_to_day.clone()
    } else {
        props.labels.switch_to_night.clone()
    };

    let mut left_controls = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .px(px(4.))
        .py(px(3.))
        .rounded_full()
        .bg(black().opacity(0.62))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    let on_toggle_bg = on_state_change.clone();
    left_controls = left_controls.child(optics_toggle_button(
        SharedString::from(format!("{prefix}-toggle-bg")),
        day_night_symbol,
        day_night_label,
        state.night_bg,
        argb_hsla(0xFF90_CAF9),
        move |window, cx| {
            if let Some(cb) = &on_toggle_bg {
                cb(state.toggled_night_bg(), window, cx);
            }
        },
    ));

    let on_toggle_light = on_state_change.clone();
    left_controls = left_controls.child(optics_toggle_button(
        SharedString::from(format!("{prefix}-toggle-illum")),
        Symbol::FLARE,
        props.labels.toggle_illumination.clone(),
        state.illuminated,
        argb_hsla(DEFAULT_ILLUMINATED_ARGB),
        move |window, cx| {
            if let Some(cb) = &on_toggle_light {
                cb(state.toggled_illuminated(), window, cx);
            }
        },
    ));

    // Floating top-right zoom button when Lightbox is wired
    let top_right_zoom = on_open_lb_btn.map(|on_open| {
        div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .px(px(3.))
            .py(px(3.))
            .rounded_full()
            .bg(black().opacity(0.62))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(optics_toggle_button(
                SharedString::from(format!("{prefix}-zoom")),
                Symbol::OPEN_IN_FULL,
                props.labels.open_lightbox.clone(),
                false,
                white(),
                move |window, cx| on_open(window, cx),
            ))
    });

    // Floating bottom-right multi-.blk switcher pill (ALWAYS shown when blk_files.len() > 1)
    let right_switcher = (blk_count > 1).then(|| {
        let on_prev = on_state_change.clone();
        let on_next = on_state_change.clone();
        let label_text = active_blk_label.unwrap_or_default();

        div()
            .id(SharedString::from(format!("{prefix}-blk-switcher")))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .py(px(3.))
            .rounded_full()
            .bg(black().opacity(0.62))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(optics_toggle_button(
                SharedString::from(format!("{prefix}-blk-prev")),
                Symbol::CHEVRON_LEFT,
                props.labels.prev_blk.clone(),
                false,
                white(),
                move |window, cx| {
                    if let Some(cb) = &on_prev {
                        cb(state.stepped_blk(-1, blk_count), window, cx);
                    }
                },
            ))
            .child(
                div().px(px(4.)).flex_shrink_0().child(
                    Text::new(label_text)
                        .id(SharedString::from(format!("{prefix}-blk-label")))
                        .role(TypeRole::LabelSmall)
                        .monospace(true)
                        .color_override(white().opacity(0.92)),
                ),
            )
            .child(optics_toggle_button(
                SharedString::from(format!("{prefix}-blk-next")),
                Symbol::CHEVRON_RIGHT,
                props.labels.next_blk.clone(),
                false,
                white(),
                move |window, cx| {
                    if let Some(cb) = &on_next {
                        cb(state.stepped_blk(1, blk_count), window, cx);
                    }
                },
            ))
            .test_support()
    });

    // Floating top-left optical tuning controls (zoom presets 1x/4x/8x + gun elevation zeroing)
    // shown inside the fullscreen Reticle Lightbox.
    let top_left_tuning = props.show_optics_tuning.then(|| {
        let mut zoom_pill = div()
            .id(SharedString::from(format!("{prefix}-zoom-presets")))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .py(px(3.))
            .rounded_full()
            .bg(black().opacity(0.64))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for preset in SightZoomPreset::ALL {
            let active = state.zoom_preset == preset;
            let on_zoom = on_state_change.clone();
            let btn_id = SharedString::from(format!("{prefix}-zoom-{}", preset.id_suffix()));
            let tip = rust_i18n::t!(
                "detail_ux.sight_canvas_zoom_preset",
                preset = preset.label()
            )
            .into_owned();
            zoom_pill = zoom_pill.child(optics_text_pill_button(
                btn_id,
                preset.label().into(),
                tip.into(),
                active,
                argb_hsla(0xFF90_CAF9),
                move |window, cx| {
                    if let Some(cb) = &on_zoom {
                        cb(state.with_zoom_preset(preset), window, cx);
                    }
                },
            ));
        }

        let elev_label: SharedString = if state.elevation_offset_mils > 0 {
            format!("+{} mil", state.elevation_offset_mils).into()
        } else {
            format!("{} mil", state.elevation_offset_mils).into()
        };
        let on_dec = on_state_change.clone();
        let on_reset = on_state_change.clone();
        let on_inc = on_state_change.clone();

        let elev_pill = div()
            .id(SharedString::from(format!("{prefix}-elev-controls")))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .py(px(3.))
            .rounded_full()
            .bg(black().opacity(0.64))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(optics_toggle_button(
                SharedString::from(format!("{prefix}-elev-dec")),
                Symbol::REMOVE,
                rust_i18n::t!("detail_ux.sight_canvas_elev_dec")
                    .into_owned()
                    .into(),
                false,
                white(),
                move |window, cx| {
                    if let Some(cb) = &on_dec {
                        cb(
                            state.stepped_elevation(-SIGHT_ELEVATION_STEP_MILS),
                            window,
                            cx,
                        );
                    }
                },
            ))
            .child(optics_text_pill_button(
                SharedString::from(format!("{prefix}-elev-reset")),
                elev_label,
                rust_i18n::t!("detail_ux.sight_canvas_elev_reset")
                    .into_owned()
                    .into(),
                state.elevation_offset_mils != 0,
                argb_hsla(DEFAULT_ILLUMINATED_ARGB),
                move |window, cx| {
                    if let Some(cb) = &on_reset {
                        cb(state.reset_elevation(), window, cx);
                    }
                },
            ))
            .child(optics_toggle_button(
                SharedString::from(format!("{prefix}-elev-inc")),
                Symbol::ADD,
                rust_i18n::t!("detail_ux.sight_canvas_elev_inc")
                    .into_owned()
                    .into(),
                false,
                white(),
                move |window, cx| {
                    if let Some(cb) = &on_inc {
                        cb(
                            state.stepped_elevation(SIGHT_ELEVATION_STEP_MILS),
                            window,
                            cx,
                        );
                    }
                },
            ))
            .test_support();

        div()
            .absolute()
            .top(px(8.))
            .left(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(zoom_pill)
            .child(elev_pill)
    });

    div()
        .id(SharedString::from(format!("{prefix}-canvas-frame")))
        .relative()
        .w_full()
        .h(px(props.height_px))
        .rounded(px(SIGHT_CANVAS_CORNER_RADIUS_PX))
        .overflow_hidden()
        .child(main_stage)
        .when_some(top_left_tuning, |frame, tuning| frame.child(tuning))
        .when_some(top_right_zoom, |frame, zoom| frame.child(zoom))
        .child(
            div()
                .absolute()
                .left(px(8.))
                .right(px(8.))
                .bottom(px(8.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(left_controls)
                .when_some(right_switcher, |row, pill| row.child(pill)),
        )
        .test_support()
        .into_any_element()
}

/// Renders a full-window interactive Reticle Lightbox modal overlay above SideSheets
/// (`ZLayer::dialog(20)`).
///
/// Keeps Day/Night backdrop, reticle illumination, and multi-`.blk` switching live inside a
/// generous high-resolution canvas, closing cleanly on backdrop click, top-right Close button, or
/// `Escape`.
pub fn render_sight_lightbox(
    props: SightLightboxProps<'_>,
    on_state_change: Option<SightCanvasStateChangeFn>,
    on_close: SightCanvasActionFn,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let prefix = props.id_prefix;
    let viewport = window.viewport_size();
    let stage_w = (viewport.width - px(96.)).min(px(1080.)).max(px(320.));
    let stage_h = (viewport.height - px(96.)).min(px(720.)).max(px(260.));

    let on_close_backdrop = Rc::clone(&on_close);
    let on_close_key = Rc::clone(&on_close);
    let on_close_btn = Rc::clone(&on_close);

    let mut canvas_props = SightCanvasProps::with_content(
        format!("{prefix}-canvas"),
        props.content,
        props.state,
        props.blk_files,
    );
    canvas_props.height_px = f32::from(stage_h);
    canvas_props.labels = props.labels.clone();
    canvas_props.show_optics_tuning = true;

    let close_button =
        gpui_base::Button::new(SharedString::from(format!("{prefix}-lightbox-close")))
            .role(Role::Button)
            .accessibility_label(props.labels.close_lightbox.clone())
            .size(px(36.))
            .rounded_full()
            .bg(black().opacity(0.64))
            .border_1()
            .border_color(white().opacity(0.18))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(white().opacity(0.22)))
            .active(|s| s.bg(white().opacity(0.32)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| on_close_btn(window, cx))
            .child(
                symbol_icon(Symbol::CLOSE)
                    .size(px(20.))
                    .color_override(white().opacity(0.95)),
            );

    let overlay = div()
        .id(SharedString::from(format!("{prefix}-lightbox-backdrop")))
        .w(viewport.width)
        .h(viewport.height)
        .bg(black().opacity(0.78))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .when_some(props.focus_handle, |el, fh| el.track_focus(fh))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            on_close_backdrop(window, cx);
        })
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                on_close_key(window, cx);
            }
        })
        .child(
            div()
                .id(SharedString::from(format!("{prefix}-lightbox-stage")))
                .w(stage_w)
                .h(stage_h)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(render_sight_canvas(
                    canvas_props,
                    on_state_change,
                    window,
                    cx,
                )),
        )
        .child(
            div()
                .absolute()
                .top(px(16.))
                .right(px(16.))
                .child(Tooltip::plain(
                    SharedString::from(format!("{prefix}-lightbox-close-tip")),
                    close_button,
                    props.labels.close_lightbox,
                )),
        )
        .test_support();

    deferred(
        anchored()
            .position(point(px(0.), px(0.)))
            .snap_to_window()
            .child(overlay),
    )
    .with_priority(ZLayer::dialog(20).0)
    .into_any_element()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn optics_toggle_button(
    id: SharedString,
    symbol: Symbol,
    tooltip: SharedString,
    active: bool,
    active_tint: Hsla,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let tip_id = SharedString::from(format!("{id}-tip"));
    let icon_color = if active {
        active_tint
    } else {
        white().opacity(0.88)
    };
    let active_bg = active_tint.opacity(0.20);

    let btn = gpui_base::Button::new(id)
        .role(Role::Button)
        .accessibility_label(tooltip.clone())
        .size(px(26.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| el.bg(active_bg))
        .hover(|s| s.bg(white().opacity(0.18)))
        .active(|s| s.bg(white().opacity(0.28)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(symbol_icon(symbol).size(px(16.)).color_override(icon_color));

    Tooltip::plain(tip_id, btn, tooltip)
}

fn optics_text_pill_button(
    id: SharedString,
    label: SharedString,
    tooltip: SharedString,
    active: bool,
    active_tint: Hsla,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let tip_id = SharedString::from(format!("{id}-tip"));
    let text_color = if active {
        active_tint
    } else {
        white().opacity(0.88)
    };
    let active_bg = active_tint.opacity(0.22);

    let btn = gpui_base::Button::new(id)
        .role(Role::Button)
        .accessibility_label(tooltip.clone())
        .h(px(26.))
        .px(px(8.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| el.bg(active_bg))
        .hover(|s| s.bg(white().opacity(0.18)))
        .active(|s| s.bg(white().opacity(0.28)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            Text::new(label)
                .role(TypeRole::LabelSmall)
                .monospace(true)
                .color_override(text_color),
        );

    Tooltip::plain(tip_id, btn, tooltip)
}

fn paint_sight_scene(
    bounds: Bounds<Pixels>,
    geometry: &SightGeometry,
    state: SightCanvasState,
    mono_family: &SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let vp = SightViewport::from_bounds(bounds, geometry.thousandth_mode.as_deref())
        .with_zoom_and_elevation(state.zoom_preset, state.elevation_offset_mils as f32);
    paint_backdrop(&vp, state.night_bg, window);

    let (base_color, highlight_color) = resolve_reticle_colors(geometry, state);
    let stroke_px = (1.15 * geometry.line_size_mult.clamp(0.4, 4.0)).clamp(0.75, 4.5);

    // Optional soft glow halo behind reticle primitives when illuminated
    if state.illuminated {
        let glow_color = highlight_color.opacity(0.22);
        paint_geometry_primitives(&vp, geometry, glow_color, stroke_px + 2.2, false, window);
    }

    // Crisp reticle geometry (batched into minimal GPU path calls)
    paint_geometry_primitives(&vp, geometry, base_color, stroke_px, true, window);

    // Distance, ballistic bullet & horizontal range tick labels + drawTexts + rangefinder bar
    let mut text_budget = MAX_SHAPED_TEXTS_PER_FRAME;
    paint_tick_labels(
        &vp,
        geometry,
        base_color,
        mono_family,
        &mut text_budget,
        window,
        cx,
    );
    paint_draw_texts(
        &vp,
        geometry,
        base_color,
        highlight_color,
        state.illuminated,
        mono_family,
        &mut text_budget,
        window,
        cx,
    );
    paint_rangefinder(
        &vp,
        geometry,
        base_color,
        highlight_color,
        mono_family,
        &mut text_budget,
        window,
        cx,
    );

    // Authentic gunner optics circular bezel & outer vignette ring
    paint_optics_vignette(&vp, geometry.draw_sight_mask, state.night_bg, window);
}

fn paint_backdrop(vp: &SightViewport, night_bg: bool, window: &mut Window) {
    let bounds = vp.bounds;
    let half_h = bounds.size.height * 0.5;
    let sky_bounds = Bounds::new(bounds.origin, gpui::size(bounds.size.width, half_h));
    let ground_bounds = Bounds::new(
        point(bounds.origin.x, bounds.origin.y + half_h),
        gpui::size(bounds.size.width, bounds.size.height - half_h),
    );

    if night_bg {
        window.paint_quad(fill(sky_bounds, argb_hsla(NIGHT_BG_ARGB)));
        window.paint_quad(fill(ground_bounds, argb_hsla(NIGHT_GROUND_ARGB)));
    } else {
        window.paint_quad(fill(sky_bounds, argb_hsla(DAY_SKY_ARGB)));
        window.paint_quad(fill(ground_bounds, argb_hsla(DAY_GROUND_ARGB)));
        let horizon = Bounds::new(
            point(bounds.origin.x, bounds.origin.y + half_h - px(0.5)),
            gpui::size(bounds.size.width, px(1.0)),
        );
        window.paint_quad(fill(horizon, argb_hsla(DAY_HORIZON_ARGB).opacity(0.45)));
    }
}

/// Resolves `(left_half_px, right_half_px)` for a ballistic distance tick using
/// `crosshair_dist_hor_size_main` / `crosshair_dist_hor_size_additional` when present.
fn resolve_dist_tick_half_widths(
    vp: &SightViewport,
    geometry: &SightGeometry,
    fallback_dist_tick_px: f32,
    is_additional: bool,
    mark: &SightDistanceMark,
) -> (f32, f32) {
    if let Some(w) = mark.width_override {
        let right = (w.abs() * vp.px_per_mil).clamp(4.0, 64.0);
        return (right * 0.35, right);
    }

    let scale_hor_size = |val: f32| -> f32 {
        let v = val.abs();
        if !v.is_finite() || v <= 0.0 {
            return 0.0;
        }
        let px_val = if v < 1.0 {
            v * vp.px_per_norm
        } else {
            v * vp.px_per_mil
        };
        px_val.clamp(3.0, 64.0)
    };

    let size_pair = if is_additional {
        geometry
            .crosshair_dist_hor_size_additional
            .or(geometry.crosshair_dist_hor_size_main)
    } else {
        geometry.crosshair_dist_hor_size_main
    };

    if let Some([main_w, sub_w]) = size_pair {
        let raw = if mark.label.is_some() { main_w } else { sub_w };
        let right = scale_hor_size(raw);
        let right = if right > 0.0 {
            right
        } else if mark.label.is_some() {
            fallback_dist_tick_px
        } else {
            fallback_dist_tick_px * 0.55
        };
        let left = if !is_additional
            && let Some([add_main, add_sub]) = geometry.crosshair_dist_hor_size_additional
        {
            let add_raw = if mark.label.is_some() {
                add_main
            } else {
                add_sub
            };
            let scaled = scale_hor_size(add_raw);
            if scaled > 0.0 { scaled } else { right * 0.35 }
        } else {
            right * 0.35
        };
        return (left, right);
    }

    let right = if mark.label.is_some() {
        fallback_dist_tick_px
    } else {
        fallback_dist_tick_px * 0.55
    };
    (right * 0.35, right)
}

/// Horizontal pixel lane offset for multi-bullet `ballistics` distance ladders so secondary
/// shell ladders stay visually distinct from the primary center ladder.
fn ballistic_lane_offset_px(
    vp: &SightViewport,
    bullet_idx: usize,
    has_root_distances: bool,
) -> f32 {
    if !has_root_distances && bullet_idx == 0 {
        return 0.0;
    }
    let lane = if has_root_distances {
        bullet_idx + 1
    } else {
        bullet_idx
    };
    let sign = if lane % 2 == 1 { -1.0 } else { 1.0 };
    let tier = lane.div_ceil(2) as f32;
    sign * tier * (vp.px_per_mil * 4.5).clamp(16.0, 52.0)
}

fn paint_geometry_primitives(
    vp: &SightViewport,
    geometry: &SightGeometry,
    color: Hsla,
    stroke_px: f32,
    draw_filled_quads: bool,
    window: &mut Window,
) {
    // 1. Batch ALL visible filled quads (drawQuads, including radial quads) into a SINGLE GPU fill path
    if draw_filled_quads && !geometry.quads.is_empty() {
        let mut quads_builder = PathBuilder::fill();
        let mut has_quads = false;
        for quad in &geometry.quads {
            let pts = [
                vp.map_radial_point(
                    quad.tl,
                    quad.thousandth,
                    quad.move_with_gun,
                    quad.radial,
                    quad.move_radial,
                    quad.center,
                    quad.radial_angle,
                ),
                vp.map_radial_point(
                    quad.tr,
                    quad.thousandth,
                    quad.move_with_gun,
                    quad.radial,
                    quad.move_radial,
                    quad.center,
                    quad.radial_angle,
                ),
                vp.map_radial_point(
                    quad.br,
                    quad.thousandth,
                    quad.move_with_gun,
                    quad.radial,
                    quad.move_radial,
                    quad.center,
                    quad.radial_angle,
                ),
                vp.map_radial_point(
                    quad.bl,
                    quad.thousandth,
                    quad.move_with_gun,
                    quad.radial,
                    quad.move_radial,
                    quad.center,
                    quad.radial_angle,
                ),
            ];
            if pts.iter().any(|p| vp.contains_with_margin(*p, 24.0)) {
                quads_builder.add_polygon(&pts, true);
                has_quads = true;
            }
        }
        if has_quads && let Ok(path) = quads_builder.build() {
            window.paint_path(path, color);
        }
    }

    // 2. Batch central crosshairs, ballistic distance ticks, horizontal lead ticks, drawLines
    //    (including radial lines), and standard-thickness circles into minimal stroke PathBuilders.
    let mut lines_builder = PathBuilder::stroke(px(stroke_px));
    let mut segment_count = 0usize;

    if geometry.draw_central_line_horz {
        let left = point(vp.bounds.origin.x, vp.center.y);
        let right = point(vp.bounds.origin.x + vp.bounds.size.width, vp.center.y);
        lines_builder.move_to(left);
        lines_builder.line_to(right);
        segment_count += 1;
    }

    if geometry.draw_central_line_vert {
        let top = point(vp.center.x, vp.bounds.origin.y);
        let bottom = point(vp.center.x, vp.bounds.origin.y + vp.bounds.size.height);
        lines_builder.move_to(top);
        lines_builder.line_to(bottom);
        segment_count += 1;
    }

    let [hor_tick_scale, vert_tick_scale] = geometry.crosshair_hor_vert_size.unwrap_or([3.0, 2.0]);
    let hor_tick_half_px = (vert_tick_scale * 2.2).clamp(3.0, 9.0);
    let dist_tick_half_px = (hor_tick_scale * 3.5).clamp(5.0, 18.0);
    let dist_elev_px = if geometry.apply_correction_to_gun {
        vp.elevation_offset_mils * vp.px_per_mil
    } else {
        0.0
    };

    for mark in &geometry.hor_ranges {
        let x = vp.center.x + px(mark.offset * vp.px_per_mil);
        let half_h = if mark.label.is_some() {
            hor_tick_half_px * 1.35
        } else {
            hor_tick_half_px * 0.75
        };
        let top = point(x, vp.center.y - px(half_h * 0.35));
        let bottom = point(x, vp.center.y + px(half_h));
        if vp.segment_intersects(top, bottom, 8.0) {
            lines_builder.move_to(top);
            lines_builder.line_to(bottom);
            segment_count += 1;
        }
    }

    for mark in &geometry.distances {
        let drop_mils = ballistic_drop_mils(mark.distance);
        let y = vp.center.y + px(drop_mils * vp.px_per_mil + dist_elev_px);
        let (left_w, right_w) =
            resolve_dist_tick_half_widths(vp, geometry, dist_tick_half_px, false, mark);
        let p1 = point(vp.center.x - px(left_w), y);
        let p2 = point(vp.center.x + px(right_w), y);
        if vp.segment_intersects(p1, p2, 8.0) {
            lines_builder.move_to(p1);
            lines_builder.line_to(p2);
            segment_count += 1;
        }
    }

    // Ballistics bullet distance ladders (`ballistics { bullet { ... } }`)
    let has_root_distances = !geometry.distances.is_empty();
    for (bullet_idx, bullet) in geometry.ballistics.iter().enumerate() {
        if bullet.distances.is_empty() || segment_count >= MAX_LINE_SEGMENTS_PER_PASS {
            continue;
        }
        let lane_x = vp.center.x + px(ballistic_lane_offset_px(vp, bullet_idx, has_root_distances));
        let is_additional = has_root_distances || bullet_idx > 0;
        for mark in &bullet.distances {
            if segment_count >= MAX_LINE_SEGMENTS_PER_PASS {
                break;
            }
            let drop_mils = ballistic_drop_mils_for_speed(mark.distance, bullet.speed);
            let y = vp.center.y + px(drop_mils * vp.px_per_mil + dist_elev_px);
            let (left_w, right_w) =
                resolve_dist_tick_half_widths(vp, geometry, dist_tick_half_px, is_additional, mark);
            let p1 = point(lane_x - px(left_w), y);
            let p2 = point(lane_x + px(right_w), y);
            if vp.segment_intersects(p1, p2, 8.0) {
                lines_builder.move_to(p1);
                lines_builder.line_to(p2);
                segment_count += 1;
            }
        }
    }

    for line in &geometry.lines {
        if segment_count >= MAX_LINE_SEGMENTS_PER_PASS {
            break;
        }
        let p1 = vp.map_radial_point(
            line.start,
            line.thousandth,
            line.move_with_gun,
            line.radial,
            line.move_radial,
            line.center,
            line.radial_angle,
        );
        let p2 = vp.map_radial_point(
            line.end,
            line.thousandth,
            line.move_with_gun,
            line.radial,
            line.move_radial,
            line.center,
            line.radial_angle,
        );
        if vp.segment_intersects(p1, p2, 16.0) {
            lines_builder.move_to(p1);
            lines_builder.line_to(p2);
            segment_count += 1;
        }
    }

    // 3. Batch visible circles & arcs (drawCircles) by quantized stroke width so 100+ rings compile
    //    into only 1–3 GPU paths instead of 100+ individual path draws.
    let mut circle_buckets: BTreeMap<u16, PathBuilder> = BTreeMap::new();
    for circle in &geometry.circles {
        let radius_px = (circle.diameter * 0.5 * vp.unit_scale(circle.thousandth)).abs();
        if !radius_px.is_finite() || radius_px < 0.5 {
            continue;
        }
        let center = vp.map_point(circle.center, circle.thousandth, circle.move_with_gun);
        if !vp.contains_with_margin(center, radius_px + 8.0) {
            continue;
        }
        let circle_stroke = (stroke_px * circle.thickness.clamp(0.4, 5.0)).clamp(0.75, 6.0);
        if (circle_stroke - stroke_px).abs() < 0.2 {
            if append_arc_to_builder(&mut lines_builder, center, radius_px, circle.segment) {
                segment_count += 1;
            }
        } else {
            let bucket_key = (circle_stroke * 4.0).round().clamp(3.0, 24.0) as u16;
            let quantized_px = f32::from(bucket_key) / 4.0;
            let builder = circle_buckets
                .entry(bucket_key)
                .or_insert_with(|| PathBuilder::stroke(px(quantized_px)));
            append_arc_to_builder(builder, center, radius_px, circle.segment);
        }
    }

    if segment_count > 0
        && let Ok(path) = lines_builder.build()
    {
        window.paint_path(path, color);
    }
    for (_, builder) in circle_buckets {
        if let Ok(path) = builder.build() {
            window.paint_path(path, color);
        }
    }
}

/// Appends a stroked circle or angular arc segment `[start_deg, end_deg]` into `builder`.
///
/// `0°` points straight up (12 o'clock) and positive angles sweep clockwise, matching War Thunder
/// `drawCircles` conventions.
fn append_arc_to_builder(
    builder: &mut PathBuilder,
    center: Point<Pixels>,
    radius_px: f32,
    segment: [f32; 2],
) -> bool {
    let start_deg = segment[0];
    let end_deg = segment[1];
    let sweep_deg = end_deg - start_deg;
    if !sweep_deg.is_finite() || sweep_deg.abs() < 0.1 {
        return false;
    }

    let full_circle = sweep_deg.abs() >= 359.5;
    let steps = if full_circle {
        ((radius_px * 0.5).clamp(20.0, 64.0)) as usize
    } else {
        ((sweep_deg.abs() / 360.0) * (radius_px * 0.5).clamp(20.0, 64.0)).clamp(6.0, 64.0) as usize
    };

    let cx = f32::from(center.x);
    let cy = f32::from(center.y);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let deg = if full_circle {
            t * 360.0
        } else {
            start_deg + sweep_deg * t
        };
        let rad = (deg - 90.0).to_radians();
        let pt = point(
            px(cx + radius_px * rad.cos()),
            px(cy + radius_px * rad.sin()),
        );
        if i == 0 {
            builder.move_to(pt);
        } else {
            builder.line_to(pt);
        }
    }
    if full_circle {
        builder.close();
    }
    true
}

fn build_arc_path(
    center: Point<Pixels>,
    radius_px: f32,
    segment: [f32; 2],
    stroke_px: f32,
) -> Option<gpui::Path> {
    let mut builder = PathBuilder::stroke(px(stroke_px));
    if append_arc_to_builder(&mut builder, center, radius_px, segment) {
        builder.build().ok()
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_tick_labels(
    vp: &SightViewport,
    geometry: &SightGeometry,
    color: Hsla,
    mono_family: &SharedString,
    budget: &mut usize,
    window: &mut Window,
    cx: &mut App,
) {
    let font_size_px = (9.5 * geometry.font_size_mult.clamp(0.6, 2.0)).clamp(7.5, 16.0);
    let [hor_tick_scale, vert_tick_scale] = geometry.crosshair_hor_vert_size.unwrap_or([3.0, 2.0]);
    let hor_tick_half_px = (vert_tick_scale * 2.2).clamp(3.0, 9.0);
    let dist_tick_half_px = (hor_tick_scale * 3.5).clamp(5.0, 18.0);

    for mark in &geometry.hor_ranges {
        if *budget == 0 {
            return;
        }
        let Some(label_val) = mark.label else {
            continue;
        };
        let anchor = point(
            vp.center.x + px(mark.offset * vp.px_per_mil),
            vp.center.y + px(hor_tick_half_px * 1.35 + font_size_px * 0.7),
        );
        if !vp.contains_with_margin(anchor, 2.0) {
            continue;
        }
        let text = format_sight_number(label_val);
        if text.is_empty() {
            continue;
        }
        if paint_canvas_text(
            vp,
            &text,
            anchor,
            0,
            font_size_px,
            color,
            mono_family,
            window,
            cx,
        ) {
            *budget = budget.saturating_sub(1);
        }
    }

    let dist_elev_px = if geometry.apply_correction_to_gun {
        vp.elevation_offset_mils * vp.px_per_mil
    } else {
        0.0
    };

    for mark in &geometry.distances {
        if *budget == 0 {
            return;
        }
        let Some(label_val) = mark.label else {
            continue;
        };
        let drop_mils = ballistic_drop_mils(mark.distance);
        let (_, right_w) =
            resolve_dist_tick_half_widths(vp, geometry, dist_tick_half_px, false, mark);
        let anchor = point(
            vp.center.x + px(right_w + 4.0),
            vp.center.y + px(drop_mils * vp.px_per_mil + dist_elev_px),
        );
        if !vp.contains_with_margin(anchor, 2.0) {
            continue;
        }
        let text = format_sight_number(label_val);
        if text.is_empty() {
            continue;
        }
        if paint_canvas_text(
            vp,
            &text,
            anchor,
            1,
            font_size_px,
            color,
            mono_family,
            window,
            cx,
        ) {
            *budget = budget.saturating_sub(1);
        }
    }

    let has_root_distances = !geometry.distances.is_empty();
    for (bullet_idx, bullet) in geometry.ballistics.iter().enumerate() {
        if *budget == 0 {
            return;
        }
        if bullet.distances.is_empty() {
            continue;
        }
        let lane_offset = ballistic_lane_offset_px(vp, bullet_idx, has_root_distances);
        let lane_x = vp.center.x + px(lane_offset);
        let is_additional = has_root_distances || bullet_idx > 0;

        // Optional compact shell header label above secondary ballistic ladders
        if let Some(tag) = ballistic_bullet_tag(bullet)
            && let Some(first_mark) = bullet.distances.first()
        {
            let first_drop = ballistic_drop_mils_for_speed(first_mark.distance, bullet.speed);
            let header_anchor = point(
                lane_x,
                vp.center.y + px(first_drop * vp.px_per_mil + dist_elev_px - font_size_px * 1.1),
            );
            if vp.contains_with_margin(header_anchor, 4.0)
                && paint_canvas_text(
                    vp,
                    &tag,
                    header_anchor,
                    0,
                    (font_size_px * 0.85).max(7.0),
                    color.opacity(0.82),
                    mono_family,
                    window,
                    cx,
                )
            {
                *budget = budget.saturating_sub(1);
            }
        }

        for mark in &bullet.distances {
            if *budget == 0 {
                return;
            }
            let Some(label_val) = mark.label else {
                continue;
            };
            let drop_mils = ballistic_drop_mils_for_speed(mark.distance, bullet.speed);
            let (left_w, right_w) =
                resolve_dist_tick_half_widths(vp, geometry, dist_tick_half_px, is_additional, mark);
            let (anchor_x, align) = if lane_offset < 0.0 {
                (lane_x - px(left_w + 4.0), -1)
            } else {
                (lane_x + px(right_w + 4.0), 1)
            };
            let anchor = point(
                anchor_x,
                vp.center.y + px(drop_mils * vp.px_per_mil + dist_elev_px),
            );
            if !vp.contains_with_margin(anchor, 2.0) {
                continue;
            }
            let text = format_sight_number(label_val);
            if text.is_empty() {
                continue;
            }
            if paint_canvas_text(
                vp,
                &text,
                anchor,
                align,
                font_size_px,
                color,
                mono_family,
                window,
                cx,
            ) {
                *budget = budget.saturating_sub(1);
            }
        }
    }
}

fn ballistic_bullet_tag(bullet: &SightBallisticBullet) -> Option<String> {
    if let Some(first_type) = bullet.bullet_types.first() {
        let short = first_type
            .trim()
            .trim_end_matches("_tank")
            .to_ascii_uppercase();
        if !short.is_empty() {
            return Some(truncate_chars(&short, 10));
        }
    }
    bullet
        .speed
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| format!("{}m/s", s.round() as i32))
}

/// Paints the rangefinder progress bar and optional ally detection marker when `rangefinder*`
/// properties are configured in the sight `.blk`.
#[allow(clippy::too_many_arguments)]
fn paint_rangefinder(
    vp: &SightViewport,
    geometry: &SightGeometry,
    base_color: Hsla,
    highlight_color: Hsla,
    mono_family: &SharedString,
    budget: &mut usize,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(rf) = geometry.rangefinder.as_ref() else {
        return;
    };
    let use_thousandth = rf.use_thousandth.unwrap_or(false);
    let anchor = vp.map_point(
        [
            rf.horizontal_offset.unwrap_or(0.0),
            rf.vertical_offset.unwrap_or(0.12),
        ],
        use_thousandth,
        false,
    );

    if vp.contains_with_margin(anchor, 48.0) {
        let bar_w = (f32::from(vp.bounds.size.width) * 0.16).clamp(52.0, 120.0);
        let bar_h = 4.0;
        let fill_color = rf
            .progress_bar_color1
            .filter(|c| c.a > 0)
            .map(sight_color_to_hsla)
            .unwrap_or_else(|| highlight_color.opacity(0.88));
        let track_color = rf
            .progress_bar_color2
            .filter(|c| c.a > 0)
            .map(sight_color_to_hsla)
            .unwrap_or_else(|| base_color.opacity(0.28));

        let bar_left = anchor.x - px(bar_w * 0.5);
        let bar_top = anchor.y - px(bar_h * 0.5);
        let track_bounds = Bounds::new(point(bar_left, bar_top), gpui::size(px(bar_w), px(bar_h)));
        let fill_bounds = Bounds::new(
            point(bar_left, bar_top),
            gpui::size(px(bar_w * 0.65), px(bar_h)),
        );
        window.paint_quad(fill(track_bounds, track_color));
        window.paint_quad(fill(fill_bounds, fill_color));

        if *budget > 0 {
            let rf_scale = rf.text_scale.unwrap_or(0.8).clamp(0.5, 2.0);
            let font_size_px =
                (9.0 * geometry.font_size_mult.clamp(0.6, 2.0) * rf_scale).clamp(7.0, 15.0);
            let label_anchor = point(anchor.x, bar_top - px(font_size_px * 0.75));
            if paint_canvas_text(
                vp,
                "RF",
                label_anchor,
                0,
                font_size_px,
                fill_color,
                mono_family,
                window,
                cx,
            ) {
                *budget = budget.saturating_sub(1);
            }
        }
    }

    if let Some(ally_offset) = rf.detect_ally_offset
        && *budget > 0
    {
        let ally_anchor = vp.map_point(ally_offset, use_thousandth, false);
        if vp.contains_with_margin(ally_anchor, 16.0) {
            let ally_scale = rf.detect_ally_scale.unwrap_or(0.75).clamp(0.5, 2.0);
            let font_size_px =
                (8.5 * geometry.font_size_mult.clamp(0.6, 2.0) * ally_scale).clamp(7.0, 14.0);
            if paint_canvas_text(
                vp,
                "IFF",
                ally_anchor,
                0,
                font_size_px,
                base_color.opacity(0.75),
                mono_family,
                window,
                cx,
            ) {
                *budget = budget.saturating_sub(1);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_draw_texts(
    vp: &SightViewport,
    geometry: &SightGeometry,
    base_color: Hsla,
    highlight_color: Hsla,
    illuminated: bool,
    mono_family: &SharedString,
    budget: &mut usize,
    window: &mut Window,
    cx: &mut App,
) {
    for item in &geometry.texts {
        if *budget == 0 {
            return;
        }
        let anchor = vp.map_point(item.pos, item.thousandth, item.move_with_gun);
        if !vp.contains_with_margin(anchor, 2.0) {
            continue;
        }
        let font_size_px = (10.5 * geometry.font_size_mult * item.size).clamp(7.0, 24.0);
        let text_color = if illuminated || item.highlight {
            highlight_color
        } else {
            base_color
        };
        if paint_canvas_text(
            vp,
            &item.text,
            anchor,
            item.align,
            font_size_px,
            text_color,
            mono_family,
            window,
            cx,
        ) {
            *budget = budget.saturating_sub(1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_canvas_text(
    vp: &SightViewport,
    raw_text: &str,
    anchor: Point<Pixels>,
    align: i32,
    font_size_px: f32,
    color: Hsla,
    mono_family: &SharedString,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if !vp.contains_with_margin(anchor, 4.0) {
        return false;
    }
    let sanitized: String = raw_text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        return false;
    }

    let font = Font {
        family: mono_family.clone(),
        weight: FontWeight::MEDIUM,
        ..Font::default()
    };
    let text_shared = SharedString::from(trimmed.to_owned());
    let run = TextRun {
        len: text_shared.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let font_size = px(font_size_px);
    let line_height = px(font_size_px * 1.2);
    let shaped = window
        .text_system()
        .shape_line(text_shared, font_size, &[run], None);

    let origin_x = match align {
        a if a < 0 => anchor.x - shaped.width,
        0 => anchor.x - shaped.width * 0.5,
        _ => anchor.x,
    };
    let origin_y = anchor.y - line_height * 0.5;
    let origin = point(origin_x, origin_y);

    let min_x = vp.bounds.origin.x + px(4.0);
    let max_x = vp.bounds.origin.x + vp.bounds.size.width - px(4.0);
    let min_y = vp.bounds.origin.y + px(2.0);
    let max_y = vp.bounds.origin.y + vp.bounds.size.height - px(2.0);
    if origin.x + shaped.width < min_x
        || origin.x > max_x
        || origin.y + line_height < min_y
        || origin.y > max_y
    {
        return false;
    }

    let _ = shaped.paint(origin, line_height, TextAlign::Left, None, window, cx);
    true
}

fn paint_optics_vignette(
    vp: &SightViewport,
    draw_sight_mask: bool,
    night_bg: bool,
    window: &mut Window,
) {
    let radius = vp.aperture_radius_px;
    let outer_ring_alpha = if draw_sight_mask {
        0.52
    } else if night_bg {
        0.34
    } else {
        0.22
    };

    let diag = f32::from(vp.bounds.size.width).hypot(f32::from(vp.bounds.size.height)) * 0.5;
    let ring_thickness = (diag - radius).max(12.0);
    let mid_radius = radius + ring_thickness * 0.5;
    if let Some(vignette) = build_arc_path(vp.center, mid_radius, [0.0, 360.0], ring_thickness) {
        window.paint_path(vignette, black().opacity(outer_ring_alpha));
    }

    let bezel_color = if night_bg {
        white().opacity(0.14)
    } else {
        black().opacity(0.28)
    };
    if let Some(bezel) = build_arc_path(vp.center, radius, [0.0, 360.0], 1.5) {
        window.paint_path(bezel, bezel_color);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{
        AppContext as _, Context, Render, TestAppContext, WindowAppearance, WindowOptions, size,
    };
    use gpui_material::test::{TestAppContextExt as _, TestWindowExt as _};
    use wingman_blk::{
        SightBallisticBullet, SightCircle, SightDistanceMark, SightHorRangeMark, SightLine,
        SightQuad, SightRangefinderConfig, SightText, parse_sight_geometry_from_bytes,
    };

    use super::*;
    use crate::theme::build_theme;

    #[test]
    fn sight_viewport_maps_thousandth_and_normalized_coords() {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(410.0), px(260.0)));
        let vp = SightViewport::from_bounds(bounds, Some("ussr"));

        assert_eq!(vp.center, point(px(215.0), px(150.0)));
        assert_eq!(vp.map_point([0.0, 0.0], true, false), vp.center);
        assert_eq!(vp.map_point([0.0, 0.0], false, false), vp.center);

        let right_edge = vp.map_point([45.0, 0.0], true, false);
        assert!((f32::from(right_edge.x) - 420.0).abs() < 0.01);
        assert!((f32::from(right_edge.y) - 150.0).abs() < 0.01);

        let bottom_edge = vp.map_point([0.0, 0.5], false, false);
        assert!((f32::from(bottom_edge.x) - 215.0).abs() < 0.01);
        assert!((f32::from(bottom_edge.y) - 280.0).abs() < 0.01);

        let vp_nato = SightViewport::from_bounds(bounds, Some("nato"));
        assert!((vp_nato.px_per_mil / vp.px_per_mil - (6000.0 / 6400.0)).abs() < 1e-4);

        let mut elevated = vp;
        elevated.elevation_offset_mils = 10.0;
        let static_pt = elevated.map_point([0.0, 0.0], true, false);
        let moving_pt = elevated.map_point([0.0, 0.0], true, true);
        assert_eq!(static_pt, vp.center);
        assert!(f32::from(moving_pt.y) > f32::from(static_pt.y));

        // Optical zoom 4x multiplies px_per_mil by 4 while preserving px_per_norm
        let zoomed = vp.with_zoom_and_elevation(SightZoomPreset::X4, 6.0);
        assert!((zoomed.px_per_mil - vp.px_per_mil * 4.0).abs() < 1e-3);
        assert!((zoomed.px_per_norm - vp.px_per_norm).abs() < 1e-3);
        assert!((zoomed.elevation_offset_mils - 6.0).abs() < 1e-3);

        // Radial rotation around pivot rotates coordinates accurately
        let rot = rotate_sight_point([10.0, 0.0], [0.0, 0.0], 90.0);
        assert!(rot[0].abs() < 1e-4);
        assert!((rot[1] - 10.0).abs() < 1e-4);

        // Ballistic drop with faster muzzle velocity is smaller than slower muzzle velocity
        let drop_fast = ballistic_drop_mils_for_speed(1000.0, Some(1700.0));
        let drop_slow = ballistic_drop_mils_for_speed(1000.0, Some(800.0));
        assert!(drop_fast > 0.0 && drop_fast < drop_slow);
    }

    #[test]
    fn resolve_reticle_colors_lifts_black_on_night_and_uses_light_color_when_illuminated() {
        let geom = SightGeometry {
            crosshair_color: Some(SightColor {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            }),
            crosshair_light_color: Some(SightColor {
                r: 255,
                g: 60,
                b: 20,
                a: 255,
            }),
            ..SightGeometry::default()
        };

        let (day_base, _) = resolve_reticle_colors(&geom, SightCanvasState::default());
        assert!(day_base.l < 0.1, "black reticle stays dark on day backdrop");

        let (night_base, _) = resolve_reticle_colors(
            &geom,
            SightCanvasState {
                night_bg: true,
                ..SightCanvasState::default()
            },
        );
        assert!(
            night_base.l > 0.65,
            "black reticle must lift to legible light shade on night backdrop"
        );

        let (illum_base, illum_hi) = resolve_reticle_colors(
            &geom,
            SightCanvasState {
                night_bg: true,
                illuminated: true,
                ..SightCanvasState::default()
            },
        );
        assert_eq!(illum_base, illum_hi);
        assert!(illum_base.s > 0.6, "illuminated reticle uses light color");
    }

    #[test]
    fn state_helpers_wrap_blk_indices_and_format_numbers_cleanly() {
        let s = SightCanvasState::default();
        assert_eq!(s.stepped_blk(-1, 3).selected_blk_idx, 2);
        assert_eq!(s.stepped_blk(1, 3).selected_blk_idx, 1);
        assert_eq!(
            SightCanvasState {
                selected_blk_idx: 2,
                ..s
            }
            .stepped_blk(1, 3)
            .selected_blk_idx,
            0
        );
        assert_eq!(s.stepped_blk(1, 0).selected_blk_idx, 0);

        assert_eq!(format_sight_number(4.0), "4");
        assert_eq!(format_sight_number(2.5), "2.5");
        assert_eq!(format_sight_number(f32::NAN), "");
    }

    fn sample_geometry() -> SightGeometry {
        SightGeometry {
            thousandth_mode: Some("ussr".to_owned()),
            font_size_mult: 1.0,
            line_size_mult: 1.2,
            draw_central_line_vert: true,
            draw_central_line_horz: true,
            draw_sight_mask: true,
            crosshair_color: Some(SightColor {
                r: 20,
                g: 24,
                b: 28,
                a: 255,
            }),
            crosshair_light_color: Some(SightColor {
                r: 255,
                g: 70,
                b: 40,
                a: 255,
            }),
            crosshair_hor_vert_size: Some([3.0, 2.0]),
            crosshair_dist_hor_size_main: Some([0.03, 0.015]),
            crosshair_dist_hor_size_additional: Some([0.012, 0.008]),
            rangefinder: Some(SightRangefinderConfig {
                horizontal_offset: Some(0.0),
                vertical_offset: Some(0.18),
                progress_bar_color1: Some(SightColor {
                    r: 40,
                    g: 220,
                    b: 120,
                    a: 255,
                }),
                progress_bar_color2: Some(SightColor {
                    r: 40,
                    g: 40,
                    b: 40,
                    a: 180,
                }),
                text_scale: Some(0.8),
                use_thousandth: Some(false),
                ignore_zero_distance: None,
                detect_ally_offset: Some([0.1, 0.18]),
                detect_ally_scale: Some(0.7),
            }),
            ballistics: vec![SightBallisticBullet {
                bullet_types: vec!["apds_fs_tank".to_owned()],
                speed: Some(1700.0),
                mass: Some(4.5),
                caliber: Some(0.12),
                trigger_group: Some("primary".to_owned()),
                distances: vec![
                    SightDistanceMark {
                        distance: 1000.0,
                        label: Some(10.0),
                        width_override: None,
                    },
                    SightDistanceMark {
                        distance: 2000.0,
                        label: Some(20.0),
                        width_override: None,
                    },
                ],
            }],
            distances: vec![
                SightDistanceMark {
                    distance: 400.0,
                    label: Some(4.0),
                    width_override: None,
                },
                SightDistanceMark {
                    distance: 800.0,
                    label: Some(8.0),
                    width_override: Some(6.0),
                },
            ],
            hor_ranges: vec![
                SightHorRangeMark {
                    offset: -8.0,
                    label: Some(8.0),
                },
                SightHorRangeMark {
                    offset: 8.0,
                    label: Some(8.0),
                },
            ],
            lines: vec![
                SightLine {
                    start: [-12.0, -4.0],
                    end: [12.0, -4.0],
                    thousandth: true,
                    move_with_gun: false,
                    ..SightLine::default()
                },
                SightLine {
                    start: [0.0, -6.0],
                    end: [0.0, -10.0],
                    thousandth: true,
                    move_with_gun: true,
                    radial: true,
                    move_radial: true,
                    center: Some([0.0, 0.0]),
                    radial_angle: Some(30.0),
                },
            ],
            circles: vec![SightCircle {
                center: [0.0, 0.0],
                diameter: 10.0,
                segment: [0.0, 360.0],
                thickness: 1.2,
                thousandth: true,
                move_with_gun: false,
            }],
            quads: vec![SightQuad {
                tl: [-1.0, -1.0],
                tr: [1.0, -1.0],
                br: [1.0, 1.0],
                bl: [-1.0, 1.0],
                thousandth: true,
                move_with_gun: false,
                radial: true,
                move_radial: false,
                center: Some([0.0, 0.0]),
                radial_angle: Some(45.0),
            }],
            texts: vec![SightText {
                text: "APFSDS".to_owned(),
                pos: [0.0, -14.0],
                align: 0,
                size: 1.0,
                thousandth: true,
                move_with_gun: false,
                highlight: true,
            }],
            ..SightGeometry::default()
        }
    }

    struct SightCanvasHarness {
        geometry: Option<SightGeometry>,
        error: Option<SharedString>,
        state: SightCanvasState,
        blk_files: Vec<String>,
        lightbox_open: bool,
        lightbox_focus: FocusHandle,
        last_change: Rc<RefCell<Option<SightCanvasState>>>,
    }

    impl Render for SightCanvasHarness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let last_change = Rc::clone(&self.last_change);
            let weak = cx.entity().downgrade();
            let on_change: SightCanvasStateChangeFn = Rc::new(move |next, _, cx| {
                *last_change.borrow_mut() = Some(next);
                let _ = weak.update(cx, |this, cx| {
                    this.state = next;
                    cx.notify();
                });
            });

            let content = if let Some(geom) = self.geometry.as_ref() {
                SightCanvasContent::Ready(geom)
            } else if let Some(err) = self.error.as_ref() {
                SightCanvasContent::Error(err.clone())
            } else {
                SightCanvasContent::Loading
            };

            let weak_lb = cx.entity().downgrade();
            let mut props = SightCanvasProps::with_content(
                "sight-test",
                content.clone(),
                self.state,
                &self.blk_files,
            );
            props.on_open_lightbox = Some(Rc::new(move |window, cx| {
                let _ = weak_lb.update(cx, |this, cx| {
                    this.lightbox_open = true;
                    this.lightbox_focus.focus(window, cx);
                    cx.notify();
                });
            }));

            let weak_close = cx.entity().downgrade();
            let on_close: SightCanvasActionFn = Rc::new(move |_, cx| {
                let _ = weak_close.update(cx, |this, cx| {
                    this.lightbox_open = false;
                    cx.notify();
                });
            });

            div()
                .w(px(410.))
                .p(px(8.))
                .child(render_sight_canvas(
                    props,
                    Some(Rc::clone(&on_change)),
                    window,
                    cx,
                ))
                .when(self.lightbox_open, |el| {
                    let mut lb = SightLightboxProps::new(
                        "sight-test-lb",
                        content.clone(),
                        self.state,
                        &self.blk_files,
                    );
                    lb.focus_handle = Some(&self.lightbox_focus);
                    el.child(render_sight_lightbox(
                        lb,
                        Some(on_change),
                        on_close,
                        window,
                        cx,
                    ))
                })
        }
    }

    #[gpui::test]
    fn sight_canvas_renders_reticle_geometry_and_controls(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_material::init(build_theme(WindowAppearance::Dark), cx);
        });

        let last_change = Rc::new(RefCell::new(None));
        let blk = b"thousandth:t=\"ussr\"\nlineSizeMult:r=1.2\ndrawLines{line{line:p4=-10,0,10,0;thousandth:b=yes;}}";
        let parsed = parse_sight_geometry_from_bytes(blk).expect("sample blk must parse");
        assert_eq!(parsed.lines.len(), 1);

        // Multi-.blk pack renders switcher pill alongside day/night, illuminate, and zoom lightbox
        let last_change_for_view = Rc::clone(&last_change);
        let (handle, _) = cx.open_material_window(WindowOptions::default(), move |_, cx| {
            let focus = cx.focus_handle();
            cx.new(|_| SightCanvasHarness {
                geometry: Some(sample_geometry()),
                error: None,
                state: SightCanvasState::default(),
                blk_files: vec!["day.blk".to_owned(), "thermal.blk".to_owned()],
                lightbox_open: false,
                lightbox_focus: focus,
                last_change: last_change_for_view,
            })
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let frame = window.find("sight-test-canvas-frame");
            assert!(
                (f32::from(frame.bounds().size.height) - SIGHT_CANVAS_HEIGHT_PX).abs() < 1.5,
                "expected 260px sight canvas height, got {:?}",
                frame.bounds().size.height
            );
            assert!(window.try_find("sight-test-toggle-bg").is_some());
            assert!(window.try_find("sight-test-toggle-illum").is_some());
            assert!(
                window.try_find("sight-test-blk-switcher").is_some(),
                "multi-.blk switcher pill must render when blk_files.len() > 1"
            );
            let blk_label = window.find("sight-test-blk-label");
            assert!(
                f32::from(blk_label.bounds().size.width) > 30.0,
                "multi-.blk switcher filename label must stay visible, got {:?}",
                blk_label.bounds().size.width
            );

            // Toggle night background, illumination, and advance .blk index via real clicks
            window.click("sight-test-toggle-bg", cx);
            window.render_frame(cx);
            assert_eq!(
                *last_change.borrow(),
                Some(SightCanvasState {
                    night_bg: true,
                    ..SightCanvasState::default()
                })
            );

            window.click("sight-test-toggle-illum", cx);
            window.render_frame(cx);
            assert_eq!(
                *last_change.borrow(),
                Some(SightCanvasState {
                    night_bg: true,
                    illuminated: true,
                    ..SightCanvasState::default()
                })
            );

            window.click("sight-test-blk-next", cx);
            window.render_frame(cx);
            assert_eq!(
                *last_change.borrow(),
                Some(SightCanvasState {
                    night_bg: true,
                    illuminated: true,
                    selected_blk_idx: 1,
                    ..SightCanvasState::default()
                })
            );

            // Open Reticle Lightbox via zoom button and exercise 1x/4x/8x zoom + elevation controls
            window.click("sight-test-zoom", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("sight-test-lb-lightbox-backdrop").is_some(),
                "clicking zoom must open full-window Reticle Lightbox"
            );
            assert!(
                window.try_find("sight-test-lb-canvas-zoom-4x").is_some(),
                "lightbox must render zoom preset controls"
            );
            window.click("sight-test-lb-canvas-zoom-4x", cx);
            window.render_frame(cx);
            assert_eq!(
                last_change.borrow().map(|s| s.zoom_preset),
                Some(SightZoomPreset::X4)
            );
            window.click("sight-test-lb-canvas-elev-inc", cx);
            window.render_frame(cx);
            assert_eq!(
                last_change.borrow().map(|s| s.elevation_offset_mils),
                Some(SIGHT_ELEVATION_STEP_MILS)
            );
            window.click("sight-test-lb-canvas-elev-reset", cx);
            window.render_frame(cx);
            assert_eq!(
                last_change.borrow().map(|s| s.elevation_offset_mils),
                Some(0)
            );

            window.click("sight-test-lb-lightbox-close", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("sight-test-lb-lightbox-backdrop").is_none(),
                "clicking close must dismiss Reticle Lightbox"
            );
        })
        .unwrap();

        // Error state keeps identical 260px frame AND keeps multi-.blk switcher interactive!
        let err_change = Rc::new(RefCell::new(None));
        let err_change_for_view = Rc::clone(&err_change);
        let (err_handle, _) = cx.open_material_window(WindowOptions::default(), move |_, cx| {
            let focus = cx.focus_handle();
            cx.new(|_| SightCanvasHarness {
                geometry: None,
                error: Some("Unable to parse reticle".into()),
                state: SightCanvasState::default(),
                blk_files: vec!["broken.blk".to_owned(), "working.blk".to_owned()],
                lightbox_open: false,
                lightbox_focus: focus,
                last_change: err_change_for_view,
            })
        });
        cx.update_window(err_handle, |_, window, cx| {
            window.render_frame(cx);
            let frame = window.find("sight-test-canvas-frame");
            assert!(
                (f32::from(frame.bounds().size.height) - SIGHT_CANVAS_HEIGHT_PX).abs() < 1.5,
                "error state must keep full 260px optics frame, got {:?}",
                frame.bounds().size.height
            );
            assert!(window.try_find("sight-test-error-stage").is_some());
            assert!(window.try_find("sight-test-blk-switcher").is_some());
            window.click("sight-test-blk-next", cx);
            window.render_frame(cx);
            assert_eq!(
                err_change.borrow().map(|s| s.selected_blk_idx),
                Some(1),
                "multi-.blk switcher must stay clickable in Error state"
            );
        })
        .unwrap();

        // Single-.blk pack hides the switcher pill
        let (single_handle, _) = cx.open_material_window(WindowOptions::default(), |_, cx| {
            let focus = cx.focus_handle();
            cx.new(|_| SightCanvasHarness {
                geometry: Some(parsed),
                error: None,
                state: SightCanvasState {
                    night_bg: true,
                    illuminated: true,
                    ..SightCanvasState::default()
                },
                blk_files: vec!["only.blk".to_owned()],
                lightbox_open: false,
                lightbox_focus: focus,
                last_change: Rc::new(RefCell::new(None)),
            })
        });
        cx.update_window(single_handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find("sight-test-blk-switcher").is_none(),
                "switcher pill must stay hidden when blk_files.len() <= 1"
            );
        })
        .unwrap();
    }
}
