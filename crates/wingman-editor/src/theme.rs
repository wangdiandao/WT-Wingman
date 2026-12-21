//! Material Design 3 syntax highlighting theme, token projection, monospace font probing,
//! and cached Material Symbol icon helpers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, FontStyle, FontWeight, HighlightStyle, Hsla, SharedString};
use gpui_base::input::HighlightStyleResolver;
use gpui_material::foundation::color as argb_to_hsla;
use gpui_material::theme::{Appearance, Argb, ColorRole, harmonize_color};
use gpui_material::{Icon, MaterialTheme, material_theme};
use gpui_material_symbols::Symbol;

/// Lightweight snapshot of active Material 3 surface/ink colors used by editor chrome.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThemeTokens {
    pub(crate) is_dark: bool,
    pub(crate) primary: Hsla,
    pub(crate) primary_container: Hsla,
    pub(crate) on_primary_container: Hsla,
    pub(crate) secondary_container: Hsla,
    pub(crate) on_secondary_container: Hsla,
    pub(crate) tertiary_container: Hsla,
    pub(crate) on_tertiary_container: Hsla,
    pub(crate) on_surface: Hsla,
    pub(crate) on_surface_variant: Hsla,
    pub(crate) surface_container_lowest: Hsla,
    pub(crate) surface_container_low: Hsla,
    pub(crate) surface_container: Hsla,
    pub(crate) surface_container_high: Hsla,
    pub(crate) surface_container_highest: Hsla,
    pub(crate) outline_variant: Hsla,
    pub(crate) error: Hsla,
    pub(crate) error_container: Hsla,
    pub(crate) on_error_container: Hsla,
    pub(crate) warning: Hsla,
    pub(crate) warning_container: Hsla,
    pub(crate) on_warning_container: Hsla,
}

pub(crate) fn is_dark_theme(theme: &MaterialTheme) -> bool {
    theme.colors.appearance() == Appearance::Dark
}

pub(crate) fn role_color(theme: &MaterialTheme, role: ColorRole) -> Hsla {
    argb_to_hsla(theme.colors.color(role))
}

pub(crate) fn theme_tokens(cx: &App) -> ThemeTokens {
    let theme = material_theme(cx);
    let is_dark = is_dark_theme(theme);
    let primary_argb = theme.colors.color(ColorRole::Primary);
    let warning = argb_to_hsla(harmonize_color(
        Argb::from_u32(if is_dark { 0xFFFF_B74D } else { 0xFFB2_6A00 }),
        primary_argb,
    ));
    let warning_container = argb_to_hsla(harmonize_color(
        Argb::from_u32(if is_dark { 0xFF4A_2F00 } else { 0xFFFF_E0B2 }),
        primary_argb,
    ));
    let on_warning_container = argb_to_hsla(harmonize_color(
        Argb::from_u32(if is_dark { 0xFFFF_E0B2 } else { 0xFF4A_2F00 }),
        primary_argb,
    ));

    ThemeTokens {
        is_dark,
        primary: role_color(theme, ColorRole::Primary),
        primary_container: role_color(theme, ColorRole::PrimaryContainer),
        on_primary_container: role_color(theme, ColorRole::OnPrimaryContainer),
        secondary_container: role_color(theme, ColorRole::SecondaryContainer),
        on_secondary_container: role_color(theme, ColorRole::OnSecondaryContainer),
        tertiary_container: role_color(theme, ColorRole::TertiaryContainer),
        on_tertiary_container: role_color(theme, ColorRole::OnTertiaryContainer),
        on_surface: role_color(theme, ColorRole::OnSurface),
        on_surface_variant: role_color(theme, ColorRole::OnSurfaceVariant),
        surface_container_lowest: role_color(theme, ColorRole::SurfaceContainerLowest),
        surface_container_low: role_color(theme, ColorRole::SurfaceContainerLow),
        surface_container: role_color(theme, ColorRole::SurfaceContainer),
        surface_container_high: role_color(theme, ColorRole::SurfaceContainerHigh),
        surface_container_highest: role_color(theme, ColorRole::SurfaceContainerHighest),
        outline_variant: role_color(theme, ColorRole::OutlineVariant),
        error: role_color(theme, ColorRole::Error),
        error_container: role_color(theme, ColorRole::ErrorContainer),
        on_error_container: role_color(theme, ColorRole::OnErrorContainer),
        warning,
        warning_container,
        on_warning_container,
    }
}

/// Resolves the platform monospace font family for code and CSV editing.
pub(crate) fn mono_font_family(_cx: &App) -> SharedString {
    #[cfg(target_os = "windows")]
    {
        SharedString::new_static("Cascadia Mono")
    }
    #[cfg(target_os = "macos")]
    {
        SharedString::new_static("Menlo")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        SharedString::new_static("monospace")
    }
}

/// Material Design 3 syntax highlight palette derived from the active [`MaterialTheme`].
///
/// Colors automatically adapt to Light/Dark appearance and harmonize with the active
/// Material 3 dynamic seed color so code feels native to WT-Wingman's surfaces.
#[derive(Clone, Debug)]
pub struct MaterialHighlightTheme {
    is_dark: bool,
    on_surface: Hsla,
    keyword: Hsla,
    property: Hsla,
    string: Hsla,
    escape: Hsla,
    number: Hsla,
    boolean: Hsla,
    function: Hsla,
    type_name: Hsla,
    builtin: Hsla,
    comment: Hsla,
    operator: Hsla,
    punctuation: Hsla,
    attribute: Hsla,
}

impl MaterialHighlightTheme {
    /// Builds a harmonized syntax palette from `theme`.
    pub fn from_material_theme(theme: &MaterialTheme) -> Self {
        let is_dark = is_dark_theme(theme);
        let primary_argb = theme.colors.color(ColorRole::Primary);

        let harmonized = |light_hex: u32, dark_hex: u32| -> Hsla {
            let base = if is_dark { dark_hex } else { light_hex };
            argb_to_hsla(harmonize_color(Argb::from_u32(base), primary_argb))
        };

        let on_surface = role_color(theme, ColorRole::OnSurface);
        let on_surface_variant = role_color(theme, ColorRole::OnSurfaceVariant);
        let primary = role_color(theme, ColorRole::Primary);
        let tertiary = role_color(theme, ColorRole::Tertiary);

        Self {
            is_dark,
            on_surface,
            keyword: harmonized(0xFF7C_3AED, 0xFFC4_B5FD),
            property: primary,
            string: harmonized(0xFF1B_6E46, 0xFF86_EFAC),
            escape: harmonized(0xFFB4_5309, 0xFFFDE047),
            number: harmonized(0xFFC2_410C, 0xFFFD_BA74),
            boolean: harmonized(0xFF9D_174D, 0xFFF9_A8D4),
            function: harmonized(0xFF1D_4ED8, 0xFF93_C5FD),
            type_name: tertiary,
            builtin: harmonized(0xFF0E_7490, 0xFF67_E8F9),
            comment: on_surface_variant.opacity(if is_dark { 0.72 } else { 0.70 }),
            operator: harmonized(0xFF47_5569, 0xFFCB_D5E1),
            punctuation: on_surface_variant.opacity(if is_dark { 0.82 } else { 0.78 }),
            attribute: harmonized(0xFF6D_28D9, 0xFFD8_B4FE),
        }
    }

    /// Reads the active [`MaterialTheme`] from `cx` and builds a [`MaterialHighlightTheme`].
    pub fn from_cx(cx: &App) -> Self {
        Self::from_material_theme(material_theme(cx))
    }

    /// Returns a cached [`Arc<MaterialHighlightTheme>`] for the active [`MaterialTheme`],
    /// avoiding repeated HCT `harmonize_color` calculations on every render frame.
    pub fn cached_for_cx(cx: &App) -> Arc<Self> {
        #[derive(Clone, Copy, PartialEq, Eq)]
        struct CacheKey {
            is_dark: bool,
            primary: Argb,
            tertiary: Argb,
            on_surface: Argb,
            on_surface_variant: Argb,
        }

        let theme = material_theme(cx);
        let key = CacheKey {
            is_dark: is_dark_theme(theme),
            primary: theme.colors.color(ColorRole::Primary),
            tertiary: theme.colors.color(ColorRole::Tertiary),
            on_surface: theme.colors.color(ColorRole::OnSurface),
            on_surface_variant: theme.colors.color(ColorRole::OnSurfaceVariant),
        };

        thread_local! {
            static CACHE: RefCell<Option<(CacheKey, Arc<MaterialHighlightTheme>)>> =
                const { RefCell::new(None) };
        }

        CACHE.with(|cache| {
            let mut slot = cache.borrow_mut();
            if let Some((cached_key, cached_theme)) = slot.as_ref()
                && *cached_key == key
            {
                return Arc::clone(cached_theme);
            }
            let built = Arc::new(Self::from_material_theme(theme));
            *slot = Some((key, Arc::clone(&built)));
            built
        })
    }

    /// Returns whether this palette was built for a Dark Material theme.
    pub const fn is_dark(&self) -> bool {
        self.is_dark
    }

    fn resolve_exact(&self, name: &str) -> Option<HighlightStyle> {
        let style = match name {
            "keyword" | "keyword.control" | "keyword.function" | "keyword.return" => {
                HighlightStyle {
                    color: Some(self.keyword),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                }
            }
            "keyword.operator" => HighlightStyle::color(self.operator),
            "property" | "tag" | "title" => HighlightStyle::color(self.property),
            "string" | "string.special" | "string.regex" => HighlightStyle::color(self.string),
            "escape" | "string.escape" => HighlightStyle {
                color: Some(self.escape),
                font_weight: Some(FontWeight::MEDIUM),
                ..Default::default()
            },
            "number" | "constant.numeric" => HighlightStyle::color(self.number),
            "boolean" | "constant.builtin" => HighlightStyle {
                color: Some(self.boolean),
                font_weight: Some(FontWeight::MEDIUM),
                ..Default::default()
            },
            "constant" => HighlightStyle::color(self.boolean),
            "function" | "function.method" | "function.builtin" | "constructor" => {
                HighlightStyle::color(self.function)
            }
            "type" | "type.builtin" => HighlightStyle::color(self.type_name),
            "variable.builtin" => HighlightStyle {
                color: Some(self.builtin),
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            "variable" | "embedded" => HighlightStyle::color(self.on_surface),
            "comment" => HighlightStyle {
                color: Some(self.comment),
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            "operator" => HighlightStyle::color(self.operator),
            "punctuation"
            | "punctuation.delimiter"
            | "punctuation.bracket"
            | "punctuation.special" => HighlightStyle::color(self.punctuation),
            "attribute" | "label" => HighlightStyle::color(self.attribute),
            _ => return None,
        };
        Some(style)
    }
}

impl HighlightStyleResolver for MaterialHighlightTheme {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let mut candidate = name;
        loop {
            if let Some(style) = self.resolve_exact(candidate) {
                return Some(style);
            }
            let (prefix, _) = candidate.rsplit_once('.')?;
            candidate = prefix;
        }
    }
}

fn cached_symbol_svg_bytes(symbol: Symbol) -> Arc<[u8]> {
    static CACHE: OnceLock<Mutex<HashMap<Symbol, Arc<[u8]>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(bytes) = guard.get(&symbol)
    {
        return Arc::clone(bytes);
    }

    let rendered: Arc<[u8]> = symbol
        .icon()
        .to_svg()
        .expect("embedded Material Symbol must render SVG")
        .into_bytes()
        .into();

    if let Ok(mut guard) = cache.lock() {
        Arc::clone(guard.entry(symbol).or_insert_with(|| Arc::clone(&rendered)))
    } else {
        rendered
    }
}

/// Converts a Material Symbol into a theme-tinted [`gpui_material::Icon`], reusing cached SVG bytes.
pub(crate) fn symbol_icon(symbol: Symbol) -> Icon {
    Icon::svg_data(cached_symbol_svg_bytes(symbol))
}
