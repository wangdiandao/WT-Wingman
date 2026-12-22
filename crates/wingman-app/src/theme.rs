//! Material 3 Expressive theme builder and semantic tone helpers for WT-Wingman.

use gpui::{App, Hsla, Window, WindowAppearance};
use gpui_material::MaterialTheme;
use gpui_material::foundation::{color, current_material_theme};
use gpui_material::theme::{
    Appearance, Argb, ColorRole, ColorScheme, ContrastLevel, Density, DynamicVariant, MotionScheme,
    SpecVersion,
};
use wingman_core::{DEFAULT_THEME_SEED, ThemeMode, UiDensity};

/// Avionics ice-blue seed color (`#4E9AF1`) for WT-Wingman's default palette.
pub const DEFAULT_SEED_ARGB: u32 = DEFAULT_THEME_SEED;

/// Legacy default seed color (`#2B5E82`) mapped onto the refined default slate + avionics blue
/// palette so existing installations seamlessly inherit the updated surface ladder.
const LEGACY_DEFAULT_SEED_ARGB: u32 = 0xFF2B_5E82;

/// Curated Material 3 Expressive accent color swatch selectable in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentColorPreset {
    /// Stable identifier and locale key suffix (e.g. `"steel_blue"`).
    pub id: &'static str,
    /// Opaque `0xFFRRGGBB` ARGB seed color.
    pub argb: u32,
}

/// Six curated Material 3 Expressive accent color presets for WT-Wingman.
pub const ACCENT_COLOR_PRESETS: [AccentColorPreset; 6] = [
    AccentColorPreset {
        id: "steel_blue",
        argb: DEFAULT_SEED_ARGB,
    },
    AccentColorPreset {
        id: "olive_green",
        argb: 0xFF3E_6B48,
    },
    AccentColorPreset {
        id: "indigo",
        argb: 0xFF53_56A8,
    },
    AccentColorPreset {
        id: "amber",
        argb: 0xFF9A_6420,
    },
    AccentColorPreset {
        id: "crimson",
        argb: 0xFF9E_3B46,
    },
    AccentColorPreset {
        id: "slate",
        argb: 0xFF4F_5D6B,
    },
];

/// Soft frost-teal ("normal running") Home Hero Card background in light mode (`#E6F5F3`).
pub const RUNNING_HERO_CONTAINER_LIGHT_ARGB: u32 = 0xFFE6_F5F3;

/// High-contrast deep slate-teal foreground (`#0F2624`, WCAG AAA) on the light-mode
/// running Hero Card.
pub const RUNNING_HERO_CONTENT_LIGHT_ARGB: u32 = 0xFF0F_2624;

/// Crisp avionics teal status bar/dot accent on the light-mode running Hero Card (`#0D9488`).
pub const RUNNING_HERO_ACCENT_LIGHT_ARGB: u32 = 0xFF0D_9488;

/// Glare-free deep slate-teal ("normal running") Home Hero Card background in dark mode (`#142329`).
pub const RUNNING_HERO_CONTAINER_DARK_ARGB: u32 = 0xFF14_2329;

/// High-contrast crisp ice-mint foreground (`#E6FFFA`, WCAG AAA) on the dark-mode
/// running Hero Card.
pub const RUNNING_HERO_CONTENT_DARK_ARGB: u32 = 0xFFE6_FFFA;

/// Crisp luminous teal status bar/dot accent on the dark-mode running Hero Card (`#2DD4BF`).
pub const RUNNING_HERO_ACCENT_DARK_ARGB: u32 = 0xFF2D_D4BF;

/// Neutral cool-slate disabled trigger background on the running Home Hero Card in light mode.
pub const HERO_DISABLED_TRIGGER_BG_LIGHT_ARGB: u32 = 0xFFE7_EEF0;

/// Muted dark-slate disabled trigger background on the running Home Hero Card in dark mode.
pub const HERO_DISABLED_TRIGGER_BG_DARK_ARGB: u32 = 0xFF1C_2933;

/// Muted slate disabled trigger foreground on the running Home Hero Card in light mode.
pub const HERO_DISABLED_TRIGGER_FG_ARGB: u32 = 0xFF70_828A;

/// Muted cool-slate disabled trigger foreground on the running Home Hero Card in dark mode.
pub const HERO_DISABLED_TRIGGER_FG_DARK_ARGB: u32 = 0xFF77_889B;

/// Calm amber indicator dot color in light mode (`#D97706`) for non-blocking conflict signals.
pub const WARNING_DOT_LIGHT_ARGB: u32 = 0xFFD9_7706;

/// Calm amber indicator dot color in dark mode (`#FBBF24`) for non-blocking conflict signals.
pub const WARNING_DOT_DARK_ARGB: u32 = 0xFFFB_BF24;

/// Returns `true` when the OS window appearance is dark.
pub const fn is_dark_appearance(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Resolves a user [`ThemeMode`] preference against the OS [`WindowAppearance`].
pub const fn resolve_appearance(
    mode: ThemeMode,
    system_appearance: WindowAppearance,
) -> Appearance {
    match mode {
        ThemeMode::System => {
            if is_dark_appearance(system_appearance) {
                Appearance::Dark
            } else {
                Appearance::Light
            }
        }
        ThemeMode::Light => Appearance::Light,
        ThemeMode::Dark => Appearance::Dark,
    }
}

/// Converts a persisted [`UiDensity`] preference into a `gpui-material` [`Density`].
pub const fn map_density(density: UiDensity) -> Density {
    match density {
        UiDensity::Compact => Density::Compact,
        UiDensity::Standard => Density::Standard,
        UiDensity::Comfortable => Density::Comfortable,
    }
}

/// Applies the curated cool-slate surface ladder and avionics-blue accent roles for the default
/// WT-Wingman theme so dark and light modes stay crisp alongside War Thunder.
fn apply_default_avionics_palette(scheme: &mut ColorScheme, appearance: Appearance) {
    let roles: &[(ColorRole, u32)] = match appearance {
        Appearance::Dark => &[
            (ColorRole::Background, 0xFF0D_1117),
            (ColorRole::Surface, 0xFF0D_1117),
            (ColorRole::SurfaceDim, 0xFF09_0C11),
            (ColorRole::SurfaceBright, 0xFF26_3345),
            (ColorRole::SurfaceContainerLowest, 0xFF09_0C11),
            (ColorRole::SurfaceContainerLow, 0xFF16_1E29),
            (ColorRole::SurfaceContainer, 0xFF11_1720),
            (ColorRole::SurfaceContainerHigh, 0xFF21_2C3B),
            (ColorRole::SurfaceContainerHighest, 0xFF26_3345),
            (ColorRole::OnBackground, 0xFFE6_EDF3),
            (ColorRole::OnSurface, 0xFFE6_EDF3),
            (ColorRole::OnSurfaceVariant, 0xFF8B_9BB0),
            (ColorRole::Outline, 0xFF3A_4B63),
            (ColorRole::OutlineVariant, 0xFF26_3345),
            (ColorRole::Primary, 0xFF58_A6FF),
            (ColorRole::OnPrimary, 0xFF08_182B),
            (ColorRole::PrimaryContainer, 0xFF18_304C),
            (ColorRole::OnPrimaryContainer, 0xFFB6_D9FF),
            (ColorRole::Secondary, 0xFF7B_B4E8),
            (ColorRole::OnSecondary, 0xFF0B_2036),
            (ColorRole::SecondaryContainer, 0xFF1C_2B3D),
            (ColorRole::OnSecondaryContainer, 0xFFC8_DFF6),
            (ColorRole::Tertiary, 0xFFA7_8BFA),
            (ColorRole::OnTertiary, 0xFF1F_1147),
            (ColorRole::TertiaryContainer, 0xFF26_2040),
            (ColorRole::OnTertiaryContainer, 0xFFDD_D2FE),
        ],
        Appearance::Light => &[
            (ColorRole::Background, 0xFFF4_F7FA),
            (ColorRole::Surface, 0xFFF4_F7FA),
            (ColorRole::SurfaceDim, 0xFFE3_EAF2),
            (ColorRole::SurfaceBright, 0xFFFF_FFFF),
            (ColorRole::SurfaceContainerLowest, 0xFFFF_FFFF),
            (ColorRole::SurfaceContainerLow, 0xFFFF_FFFF),
            (ColorRole::SurfaceContainer, 0xFFEB_F0F5),
            (ColorRole::SurfaceContainerHigh, 0xFFE3_EAF2),
            (ColorRole::SurfaceContainerHighest, 0xFFD5_DEE8),
            (ColorRole::OnBackground, 0xFF0F_172A),
            (ColorRole::OnSurface, 0xFF0F_172A),
            (ColorRole::OnSurfaceVariant, 0xFF5A_6B82),
            (ColorRole::Outline, 0xFF8A_9BB0),
            (ColorRole::OutlineVariant, 0xFFD5_DEE8),
            (ColorRole::Primary, 0xFF1D_63B8),
            (ColorRole::OnPrimary, 0xFFFF_FFFF),
            (ColorRole::PrimaryContainer, 0xFFD8_E8FC),
            (ColorRole::OnPrimaryContainer, 0xFF0C_2D57),
            (ColorRole::Secondary, 0xFF36_5E87),
            (ColorRole::OnSecondary, 0xFFFF_FFFF),
            (ColorRole::SecondaryContainer, 0xFFDC_E7F3),
            (ColorRole::OnSecondaryContainer, 0xFF13_2F4C),
            (ColorRole::Tertiary, 0xFF6D_28D9),
            (ColorRole::OnTertiary, 0xFFFF_FFFF),
            (ColorRole::TertiaryContainer, 0xFFED_E9FE),
            (ColorRole::OnTertiaryContainer, 0xFF3B_0764),
        ],
    };
    for &(role, argb) in roles {
        scheme.set_color(role, Argb::from_u32(argb));
    }
}

/// Builds WT-Wingman's Material 3 Expressive theme for the requested theme mode, OS window
/// appearance, ARGB accent seed color, and UI density.
pub fn build_theme_with(
    mode: ThemeMode,
    system_appearance: WindowAppearance,
    seed_argb: u32,
    density: UiDensity,
) -> MaterialTheme {
    let resolved = resolve_appearance(mode, system_appearance);
    let mut colors = ColorScheme::from_seed_with(
        Argb::from_u32(seed_argb),
        resolved,
        ContrastLevel::Standard.value(),
        DynamicVariant::TonalSpot,
        SpecVersion::Spec2025,
    );
    if seed_argb == DEFAULT_SEED_ARGB || seed_argb == LEGACY_DEFAULT_SEED_ARGB {
        apply_default_avionics_palette(&mut colors, resolved);
    }
    MaterialTheme::baseline(resolved)
        .colors(colors)
        .motion(MotionScheme::Expressive)
        .density(map_density(density))
}

/// Builds WT-Wingman's Material 3 Expressive theme with default Steel Blue seed and standard
/// density for the requested OS window appearance.
pub fn build_theme(appearance: WindowAppearance) -> MaterialTheme {
    build_theme_with(
        ThemeMode::System,
        appearance,
        DEFAULT_SEED_ARGB,
        UiDensity::Standard,
    )
}

/// Resolves a [`ColorRole`] from the active window Material theme into a GPUI [`Hsla`].
pub fn role_color(role: ColorRole, window: &Window, cx: &App) -> Hsla {
    color(current_material_theme(window, cx).colors.color(role))
}

/// Converts an opaque `0xFFRRGGBB` ARGB color literal into a GPUI [`Hsla`].
pub fn argb_hsla(argb: u32) -> Hsla {
    color(Argb::from_u32(argb))
}

/// Resolves the light/dark-aware calm amber warning indicator dot color.
pub fn warning_dot_color(window: &Window, cx: &App) -> Hsla {
    let is_dark = current_material_theme(window, cx).colors.appearance() == Appearance::Dark;
    argb_hsla(if is_dark {
        WARNING_DOT_DARK_ARGB
    } else {
        WARNING_DOT_LIGHT_ARGB
    })
}

/// Resolved colors for the Home Hero status card and its version pill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeroCardPalette {
    /// Card container background color.
    pub container: Hsla,
    /// Primary foreground color for the hero title and icons.
    pub content: Hsla,
    /// Version pill background color with strong contrast against `container`.
    pub version_pill_bg: Hsla,
    /// Version pill text color with crisp readability against `version_pill_bg`.
    pub version_pill_fg: Hsla,
    /// Left accent bar and status dot color when War Thunder is running (`None` when idle).
    pub status_accent: Option<Hsla>,
    /// Subtle hairline card border color when War Thunder is running (`None` when idle).
    pub border: Option<Hsla>,
}

/// Returns the Material 3 `(container, on_container)` [`ColorRole`] pair for the idle Home Hero
/// Card (when War Thunder is not running).
///
/// - **Configured game directory**: steel-blue (`PrimaryContainer` / `OnPrimaryContainer`).
/// - **Unconfigured game directory**: neutral surface (`SurfaceContainerHigh` / `OnSurface`).
pub const fn hero_card_idle_color_roles(has_game_dir: bool) -> (ColorRole, ColorRole) {
    if has_game_dir {
        (ColorRole::PrimaryContainer, ColorRole::OnPrimaryContainer)
    } else {
        (ColorRole::SurfaceContainerHigh, ColorRole::OnSurface)
    }
}

/// Resolves light/dark-aware colors for the Home Hero Card from an explicit [`MaterialTheme`].
///
/// - **Game running**: calm, glare-free sage status surface (`#C9E2D2` with `#163523` foreground
///   and `#1E824C` accent in light mode; `#1B3126` deep sage with `#C9F0D8` foreground and
///   `#4ADE80` accent in dark mode) paired with a soft translucent version pill (`14%` opacity).
/// - **Idle with configured game directory**: steel-blue (`PrimaryContainer` / `OnPrimaryContainer`).
/// - **Idle without configured game directory**: neutral surface (`SurfaceContainerHigh` / `OnSurface`).
pub fn hero_card_palette_for_theme(
    game_running: bool,
    has_game_dir: bool,
    theme: &MaterialTheme,
) -> HeroCardPalette {
    if game_running {
        let is_dark = theme.colors.appearance() == Appearance::Dark;
        let container = argb_hsla(if is_dark {
            RUNNING_HERO_CONTAINER_DARK_ARGB
        } else {
            RUNNING_HERO_CONTAINER_LIGHT_ARGB
        });
        let content = argb_hsla(if is_dark {
            RUNNING_HERO_CONTENT_DARK_ARGB
        } else {
            RUNNING_HERO_CONTENT_LIGHT_ARGB
        });
        let accent = argb_hsla(if is_dark {
            RUNNING_HERO_ACCENT_DARK_ARGB
        } else {
            RUNNING_HERO_ACCENT_LIGHT_ARGB
        });
        return HeroCardPalette {
            container,
            content,
            version_pill_bg: content.opacity(0.14),
            version_pill_fg: content,
            status_accent: Some(accent),
            border: Some(accent.opacity(0.34)),
        };
    }

    let (bg_role, fg_role) = hero_card_idle_color_roles(has_game_dir);
    HeroCardPalette {
        container: color(theme.colors.color(bg_role)),
        content: color(theme.colors.color(fg_role)),
        version_pill_bg: color(theme.colors.color(ColorRole::Surface)).opacity(0.84),
        version_pill_fg: color(theme.colors.color(ColorRole::OnSurface)),
        status_accent: None,
        border: None,
    }
}

/// Resolves light/dark-aware colors for the Home Hero Card based on War Thunder's running state
/// and whether a game directory is configured.
pub fn hero_card_palette(
    game_running: bool,
    has_game_dir: bool,
    window: &Window,
    cx: &App,
) -> HeroCardPalette {
    let theme = current_material_theme(window, cx);
    hero_card_palette_for_theme(game_running, has_game_dir, &theme)
}
