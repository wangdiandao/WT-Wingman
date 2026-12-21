//! Editor language definitions, editing rules, and `gpui-base` [`LanguageProvider`] registration.

use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::LazyLock;

use gpui::{App, SharedString};
use gpui_base::input::language_config::LanguageConfig;
use gpui_base::input::{
    AutoClosingPair, BracketPair, IndentationRules, LanguageProvider, SyntaxContext,
    SyntaxContextProvider, set_language_provider,
};
use regex::Regex;

/// Languages natively supported by WT-Wingman's code and localization editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditorLanguage {
    /// War Thunder semicolon-delimited localization `.csv`.
    Csv,
    /// War Thunder `.blk` configuration / sight / hangar / mission script.
    Blk,
    /// Localization string cell editor with `{placeholder}`, `%s`, `<color=...>`, `\t`, and `U+200B` highlights.
    PlainText,
}

impl EditorLanguage {
    /// Canonical lowercase language identifier registered with `gpui-base`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "wt-csv",
            Self::Blk => "wt-blk",
            Self::PlainText => "wt-text",
        }
    }

    /// Human-readable display label for toolbars and accessibility descriptions.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Blk => "BLK",
            Self::PlainText => "Text",
        }
    }

    /// Resolves a language name or common alias (`csv`, `wt-csv`, `blk`, `wt-blk`, `text`, `plain`),
    /// case-insensitively.
    pub fn from_name(name: &str) -> Option<Self> {
        let trimmed = name.trim();
        if trimmed.eq_ignore_ascii_case("wt-csv") || trimmed.eq_ignore_ascii_case("csv") {
            Some(Self::Csv)
        } else if trimmed.eq_ignore_ascii_case("wt-blk") || trimmed.eq_ignore_ascii_case("blk") {
            Some(Self::Blk)
        } else if trimmed.eq_ignore_ascii_case("wt-text")
            || trimmed.eq_ignore_ascii_case("text")
            || trimmed.eq_ignore_ascii_case("plain")
        {
            Some(Self::PlainText)
        } else {
            None
        }
    }
}

impl From<EditorLanguage> for SharedString {
    fn from(language: EditorLanguage) -> Self {
        SharedString::new_static(language.as_str())
    }
}

/// Registers WT-Wingman's [`LanguageProvider`] with `gpui-base`.
///
/// Call once at application startup before creating [`crate::CodeEditor`] instances.
pub fn init(cx: &mut App) {
    set_language_provider(Rc::new(WingmanLanguageProvider::new()), cx);
}

struct WingmanLanguageProvider {
    csv: OnceCell<Rc<LanguageConfig>>,
    blk: OnceCell<Rc<LanguageConfig>>,
    plain: OnceCell<Rc<LanguageConfig>>,
}

impl WingmanLanguageProvider {
    fn new() -> Self {
        Self {
            csv: OnceCell::new(),
            blk: OnceCell::new(),
            plain: OnceCell::new(),
        }
    }
}

impl LanguageProvider for WingmanLanguageProvider {
    fn language_name(&self, name: &str) -> SharedString {
        if let Some(lang) = EditorLanguage::from_name(name) {
            SharedString::new_static(lang.as_str())
        } else {
            name.trim().to_ascii_lowercase().into()
        }
    }

    fn config(&self, name: &str) -> Rc<LanguageConfig> {
        match EditorLanguage::from_name(name) {
            Some(EditorLanguage::Csv) => self
                .csv
                .get_or_init(|| Rc::new(csv_language_config()))
                .clone(),
            Some(EditorLanguage::Blk) => self
                .blk
                .get_or_init(|| Rc::new(blk_language_config()))
                .clone(),
            Some(EditorLanguage::PlainText) | None => self
                .plain
                .get_or_init(|| Rc::new(LanguageConfig::default()))
                .clone(),
        }
    }

    fn syntax_context_provider(&self, _name: &str) -> Option<Rc<dyn SyntaxContextProvider>> {
        None
    }
}

fn csv_language_config() -> LanguageConfig {
    LanguageConfig::default().brackets([BracketPair::new("<", ">")])
}

fn blk_language_config() -> LanguageConfig {
    static BLK_INDENT: LazyLock<IndentationRules> = LazyLock::new(|| {
        IndentationRules::new(
            Regex::new(r"\{\s*$").expect("valid BLK increase-indent regex"),
            Regex::new(r"^\s*\}").expect("valid BLK decrease-indent regex"),
        )
    });

    LanguageConfig::default()
        .brackets([BracketPair::new("{", "}"), BracketPair::new("(", ")")])
        .auto_closing_pairs(
            [
                AutoClosingPair::new("{", "}"),
                AutoClosingPair::new("(", ")"),
                AutoClosingPair::new("\"", "\""),
            ]
            .into_iter()
            .map(|pair| pair.not_in([SyntaxContext::String, SyntaxContext::Comment])),
        )
        .indentation_rules(BLK_INDENT.clone())
}
