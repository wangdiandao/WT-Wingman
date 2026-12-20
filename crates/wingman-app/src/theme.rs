//! Material 3 Expressive theme builder and semantic tone helpers for WT-Wingman.

use gpui::{App, Hsla, Window, WindowAppearance};
use gpui_material::MaterialTheme;
use gpui_material::foundation::{color, current_material_theme};
use gpui_material::theme::{
    Appearance, Argb, ColorRole, ColorScheme, ContrastLevel, DynamicVariant, MotionScheme,
    SpecVersion,
};

/// Aviation steel-blue seed color (`#2B5E82`) for WT-Wingman's Material 3 palette.
pub const DEFAULT_SEED_ARGB: u32 = 0xFF2B_5E82;

/// Returns `true` when the OS window appearance is dark.
pub const fn is_dark_appearance(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Builds WT-Wingman's Material 3 Expressive theme for the requested OS window appearance.
pub fn build_theme(appearance: WindowAppearance) -> MaterialTheme {
    let resolved = if is_dark_appearance(appearance) {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let colors = ColorScheme::from_seed_with(
        Argb::from_u32(DEFAULT_SEED_ARGB),
        resolved,
        ContrastLevel::Standard.value(),
        DynamicVariant::TonalSpot,
        SpecVersion::Spec2021,
    );
    MaterialTheme::baseline(resolved)
        .colors(colors)
        .motion(MotionScheme::Expressive)
}

/// Resolves a [`ColorRole`] from the active window Material theme into a GPUI [`Hsla`].
pub fn role_color(role: ColorRole, window: &Window, cx: &App) -> Hsla {
    color(current_material_theme(window, cx).colors.color(role))
}

/// Converts an opaque `0xFFRRGGBB` ARGB color literal into a GPUI [`Hsla`].
pub fn argb_hsla(argb: u32) -> Hsla {
    color(Argb::from_u32(argb))
}

/// Resolved `(container, content)` Material 3 colors for the Home Hero status card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeroCardPalette {
    /// Card container background color.
    pub container: Hsla,
    /// Primary foreground color for the hero title and icons.
    pub content: Hsla,
}

/// Returns the Material 3 `(container, on_container)` [`ColorRole`] pair for the Home Hero Card.
///
/// - **Game running**: harmonized tonal emerald green (`SuccessContainer` / `OnSuccessContainer`).
/// - **Idle with configured game directory**: steel-blue (`PrimaryContainer` / `OnPrimaryContainer`).
/// - **Idle without configured game directory**: neutral surface (`SurfaceContainerHigh` / `OnSurface`).
pub const fn hero_card_color_roles(
    game_running: bool,
    has_game_dir: bool,
) -> (ColorRole, ColorRole) {
    if game_running {
        (ColorRole::SuccessContainer, ColorRole::OnSuccessContainer)
    } else if has_game_dir {
        (ColorRole::PrimaryContainer, ColorRole::OnPrimaryContainer)
    } else {
        (ColorRole::SurfaceContainerHigh, ColorRole::OnSurface)
    }
}

/// Resolves light/dark-aware Material 3 colors for the Home Hero Card based on War Thunder's
/// running state and whether a game directory is configured.
pub fn hero_card_palette(
    game_running: bool,
    has_game_dir: bool,
    window: &Window,
    cx: &App,
) -> HeroCardPalette {
    let (bg_role, fg_role) = hero_card_color_roles(game_running, has_game_dir);
    HeroCardPalette {
        container: role_color(bg_role, window, cx),
        content: role_color(fg_role, window, cx),
    }
}
