//! Desktop application for WT-Wingman built with GPUI, `gpui-material`, and `wingman-core`.

#![warn(missing_docs)]

rust_i18n::i18n!("locales", fallback = "en-US");

pub mod components;
pub mod features;
pub mod i18n;
pub mod icons;
pub mod shell;
pub mod store;
pub mod theme;

pub use i18n::{AppLocale, apply_locale};
pub use shell::{AppShell, main_window_options};
pub use store::{
    AppStore, ManageCategory, ManageTab, SidebarRoute, StatusFilter, parse_cli_data_dir,
};
pub use theme::{ACCENT_COLOR_PRESETS, AccentColorPreset, build_theme, build_theme_with};
