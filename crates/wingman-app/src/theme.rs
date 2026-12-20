//! Material 3 Expressive theme builder and semantic tone helpers for WT-Wingman.

use gpui::{App, Hsla, Window, WindowAppearance};
use gpui_material::MaterialTheme;
use gpui_material::foundation::{color, current_material_theme};
use gpui_material::theme::{
    Appearance, Argb, ColorRole, ColorScheme, ContrastLevel, Density, DynamicVariant, MotionScheme,
    SpecVersion,
};
use wingman_core::{DEFAULT_THEME_SEED, ThemeMode, UiDensity};

/// Aviation steel-blue seed color (`#2B5E82`) for WT-Wingman's Material 3 palette.
pub const DEFAULT_SEED_ARGB: u32 = DEFAULT_THEME_SEED;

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
        argb: 0xFF2B_5E82,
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

/// Soft mist-sage light-green ("normal running") Home Hero Card background in light mode (`#C9E2D2`).
pub const RUNNING_HERO_CONTAINER_LIGHT_ARGB: u32 = 0xFFC9_E2D2;

/// High-contrast deep forest charcoal foreground (`#163523`, ~9.5:1 WCAG AAA) on the light-mode
/// running Hero Card.
pub const RUNNING_HERO_CONTENT_LIGHT_ARGB: u32 = 0xFF16_3523;

/// Soft muted sage light-green ("normal running") Home Hero Card background in dark mode (`#85B096`).
pub const RUNNING_HERO_CONTAINER_DARK_ARGB: u32 = 0xFF85_B096;

/// High-contrast deep forest charcoal foreground (`#0E2116`, ~6.9:1 WCAG AA+/AAA) on the dark-mode
/// running Hero Card.
pub const RUNNING_HERO_CONTENT_DARK_ARGB: u32 = 0xFF0E_2116;

/// Neutral grey disabled trigger background on the light-green Home Hero Card in light mode.
pub const HERO_DISABLED_TRIGGER_BG_LIGHT_ARGB: u32 = 0xFFCC_D1CE;

/// Neutral grey disabled trigger background on the light-green Home Hero Card in dark mode.
pub const HERO_DISABLED_TRIGGER_BG_DARK_ARGB: u32 = 0xFFB4_BCB8;

/// Muted grey disabled trigger foreground on the light-green Home Hero Card.
pub const HERO_DISABLED_TRIGGER_FG_ARGB: u32 = 0xFF52_5B56;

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

/// Builds WT-Wingman's Material 3 Expressive theme for the requested theme mode, OS window
/// appearance, ARGB accent seed color, and UI density.
pub fn build_theme_with(
    mode: ThemeMode,
    system_appearance: WindowAppearance,
    seed_argb: u32,
    density: UiDensity,
) -> MaterialTheme {
    let resolved = resolve_appearance(mode, system_appearance);
    let colors = ColorScheme::from_seed_with(
        Argb::from_u32(seed_argb),
        resolved,
        ContrastLevel::Standard.value(),
        DynamicVariant::TonalSpot,
        SpecVersion::Spec2021,
    );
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
/// - **Game running**: soft, low-saturation sage light-green ("normal running" status color —
///   `#C9E2D2` with `#163523` foreground in light mode, `#85B096` with `#0E2116` foreground in
///   dark mode) paired with a soft dark-tinted translucent version pill (`14%` opacity) for
///   calm, glare-free readability in both themes.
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
        return HeroCardPalette {
            container,
            content,
            version_pill_bg: content.opacity(0.14),
            version_pill_fg: content,
        };
    }

    let (bg_role, fg_role) = hero_card_idle_color_roles(has_game_dir);
    HeroCardPalette {
        container: color(theme.colors.color(bg_role)),
        content: color(theme.colors.color(fg_role)),
        version_pill_bg: color(theme.colors.color(ColorRole::Surface)).opacity(0.84),
        version_pill_fg: color(theme.colors.color(ColorRole::OnSurface)),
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
