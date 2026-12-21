//! Cached Material Symbols icon helpers and embedded WT-Wingman brand logo image.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use gpui::{Image, ImageFormat};
use gpui_material::Icon;
use gpui_material_symbols::{Style as SymbolStyle, Symbol};

const BRAND_LOGO_SVG: &[u8] = include_bytes!("../../../assets/logo.svg");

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
