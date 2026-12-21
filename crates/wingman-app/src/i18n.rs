//! Bilingual localization state (`zh-CN` / `en-US`) backed by `rust-i18n` and `MaterialStrings`.

use gpui::App;
use gpui_material::{MaterialStrings, set_material_strings};
use wingman_core::Language;
use wingman_editor::{EditorLabels, set_editor_labels};

/// Supported UI locales for WT-Wingman.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AppLocale {
    /// Simplified Chinese (`zh-CN`).
    #[default]
    ZhCn,
    /// English (`en-US`).
    EnUs,
}

impl AppLocale {
    /// Converts a persisted [`Language`] into an [`AppLocale`].
    pub const fn from_language(language: Language) -> Self {
        match language {
            Language::ZhCn => Self::ZhCn,
            Language::EnUs => Self::EnUs,
        }
    }

    /// Converts this [`AppLocale`] into the persisted [`Language`] enum.
    pub const fn to_language(self) -> Language {
        match self {
            Self::ZhCn => Language::ZhCn,
            Self::EnUs => Language::EnUs,
        }
    }

    /// Parses a locale identifier (`"zh-CN"` / `"en-US"`).
    pub fn from_id(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
        match normalized.as_str() {
            "zh" | "zh-cn" => Some(Self::ZhCn),
            "en" | "en-us" => Some(Self::EnUs),
            _ => None,
        }
    }

    /// Canonical BCP 47 tag.
    pub const fn as_tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }
}

/// Applies `locale` to `rust-i18n` and synchronizes `gpui-material`'s built-in strings.
pub fn apply_locale(locale: AppLocale, cx: &mut App) {
    let tag = locale.as_tag();
    rust_i18n::set_locale(tag);
    let strings = MaterialStrings::default()
        .dismiss(rust_i18n::t!("material.dismiss", locale = tag).into_owned())
        .dismiss_message(rust_i18n::t!("material.dismiss_message", locale = tag).into_owned())
        .dismiss_overlay(rust_i18n::t!("material.dismiss_overlay", locale = tag).into_owned())
        .close(rust_i18n::t!("material.close", locale = tag).into_owned())
        .cancel(rust_i18n::t!("material.cancel", locale = tag).into_owned())
        .confirm(rust_i18n::t!("material.confirm", locale = tag).into_owned())
        .clear(rust_i18n::t!("material.clear", locale = tag).into_owned())
        .open_options(rust_i18n::t!("material.open_options", locale = tag).into_owned())
        .close_options(rust_i18n::t!("material.close_options", locale = tag).into_owned())
        .more_actions(rust_i18n::t!("material.more_actions", locale = tag).into_owned())
        .expand(rust_i18n::t!("material.expand", locale = tag).into_owned())
        .collapse(rust_i18n::t!("material.collapse", locale = tag).into_owned())
        .minimize(rust_i18n::t!("app.window.minimize", locale = tag).into_owned())
        .maximize(rust_i18n::t!("app.window.maximize", locale = tag).into_owned())
        .restore(rust_i18n::t!("app.window.restore", locale = tag).into_owned());
    set_material_strings(strings, cx);
    set_editor_labels(
        EditorLabels {
            find: rust_i18n::t!("editor.find", locale = tag)
                .into_owned()
                .into(),
            replace: rust_i18n::t!("editor.replace", locale = tag)
                .into_owned()
                .into(),
            match_case: rust_i18n::t!("editor.match_case", locale = tag)
                .into_owned()
                .into(),
            previous_match: rust_i18n::t!("editor.previous_match", locale = tag)
                .into_owned()
                .into(),
            next_match: rust_i18n::t!("editor.next_match", locale = tag)
                .into_owned()
                .into(),
            toggle_replace: rust_i18n::t!("editor.toggle_replace", locale = tag)
                .into_owned()
                .into(),
            close_search: rust_i18n::t!("editor.close_search", locale = tag)
                .into_owned()
                .into(),
            replace_one: rust_i18n::t!("editor.replace_one", locale = tag)
                .into_owned()
                .into(),
            replace_all: rust_i18n::t!("editor.replace_all", locale = tag)
                .into_owned()
                .into(),
            severity_error: rust_i18n::t!("editor.severity_error", locale = tag)
                .into_owned()
                .into(),
            severity_warning: rust_i18n::t!("editor.severity_warning", locale = tag)
                .into_owned()
                .into(),
            severity_info: rust_i18n::t!("editor.severity_info", locale = tag)
                .into_owned()
                .into(),
            severity_hint: rust_i18n::t!("editor.severity_hint", locale = tag)
                .into_owned()
                .into(),
        },
        cx,
    );
}
