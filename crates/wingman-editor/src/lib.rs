//! Native Material Design 3 code and localization text editor for WT-Wingman.
//!
//! Adapted from `verve-editor` and built directly on `gpui-base` and `gpui-material`,
//! providing zero-AST O(visible bytes) syntax highlighting for War Thunder `.csv`, `.blk`,
//! and localization text strings (`{placeholders}`, `%s`, `<color=...>`, `\t`, `U+200B`),
//! Material 3 harmonized syntax colors, Find & Replace, and inline diagnostics with
//! jump-to-line navigation.

#![warn(missing_docs)]

pub mod diagnostics;
pub mod editor;
pub mod gutter;
pub mod highlighter;
pub mod labels;
pub mod language;
pub mod overlay;
pub mod popovers;
pub mod search;
pub mod theme;

pub use diagnostics::{
    EditorDiagnostic, EditorDiagnosticSeverity, apply_diagnostics, clear_diagnostics, jump_to_line,
};
pub use editor::{
    A11Y_VALUE_EXPOSE_MAX_BYTES, CodeEditor, EditorStateExt, create_editor_state,
    editor_equals_str, editor_is_dirty, editor_is_large_document, set_soft_wrap,
};
pub use gpui_base::input::{EditorState, InputEvent};
pub use gutter::GutterStyle;
pub use highlighter::{
    LARGE_DOCUMENT_MAX_BYTES, LARGE_DOCUMENT_MAX_LINES, is_large_document, is_large_rope,
};
pub use labels::{EditorLabels, set_editor_labels};
pub use language::{EditorLanguage, init};
pub use theme::MaterialHighlightTheme;
