//! Desktop UI prototype for WT-Wingman built with GPUI and `gpui-material`.

#![warn(missing_docs)]

rust_i18n::i18n!("locales", fallback = "en-US");

pub mod features;
pub mod i18n;
pub mod icons;
pub mod mock;
pub mod shell;
pub mod theme;

pub use i18n::{AppLocale, apply_locale};
pub use shell::{AppShell, main_window_options};
pub use theme::build_theme;
