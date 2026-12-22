//! Cached Material Symbols icon helpers and embedded WT-Wingman brand logo image.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use gpui::{Image, ImageFormat};
use gpui_material::Icon;
use gpui_material_symbols::{Style as SymbolStyle, Symbol};

const BRAND_LOGO_SVG: &[u8] = include_bytes!("../../../assets/logo.svg");

const GITHUB_MARK_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12"/></svg>"#;

type SymbolCacheKey = (Symbol, SymbolStyle, bool);

thread_local! {
    static LOCAL_SYMBOL_CACHE: RefCell<HashMap<SymbolCacheKey, Arc<[u8]>>> =
        RefCell::new(HashMap::new());
}

fn cached_symbol_svg_bytes(symbol: Symbol, style: SymbolStyle, filled: bool) -> Arc<[u8]> {
    let key = (symbol, style, filled);
    if let Some(bytes) = LOCAL_SYMBOL_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return bytes;
    }

    static GLOBAL_CACHE: OnceLock<RwLock<HashMap<SymbolCacheKey, Arc<[u8]>>>> = OnceLock::new();
    let cache = GLOBAL_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = cache.read()
        && let Some(bytes) = guard.get(&key)
    {
        let shared = Arc::clone(bytes);
        LOCAL_SYMBOL_CACHE.with(|local| {
            local.borrow_mut().insert(key, Arc::clone(&shared));
        });
        return shared;
    }

    let rendered: Arc<[u8]> = symbol
        .icon()
        .style(style)
        .filled(filled)
        .to_svg()
        .or_else(|_| symbol.icon().filled(filled).to_svg())
        .or_else(|_| symbol.icon().to_svg())
        .expect("embedded Material Symbol must render SVG")
        .into_bytes()
        .into();

    let canonical = if let Ok(mut guard) = cache.write() {
        Arc::clone(guard.entry(key).or_insert_with(|| Arc::clone(&rendered)))
    } else {
        rendered
    };
    LOCAL_SYMBOL_CACHE.with(|local| {
        local.borrow_mut().insert(key, Arc::clone(&canonical));
    });
    canonical
}

/// Returns a rounded outlined Material Symbol [`Icon`].
pub fn symbol_icon(symbol: Symbol) -> Icon {
    Icon::svg_data(cached_symbol_svg_bytes(symbol, SymbolStyle::Rounded, false))
}

/// Returns a rounded filled (`FILL=1`) Material Symbol [`Icon`].
pub fn symbol_icon_filled(symbol: Symbol) -> Icon {
    Icon::svg_data(cached_symbol_svg_bytes(symbol, SymbolStyle::Rounded, true))
}

/// Returns the cached full-color WT-Wingman brand logo [`Image`] backed by `assets/logo.svg`.
pub fn brand_logo_image() -> Arc<Image> {
    static BRAND_LOGO: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(
        BRAND_LOGO
            .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, BRAND_LOGO_SVG.to_vec()))),
    )
}

/// Returns the GitHub Octocat vector [`Icon`].
pub fn github_icon() -> Icon {
    static GITHUB_SVG: OnceLock<Arc<[u8]>> = OnceLock::new();
    Icon::svg_data(Arc::clone(
        GITHUB_SVG.get_or_init(|| Arc::from(GITHUB_MARK_SVG)),
    ))
}
