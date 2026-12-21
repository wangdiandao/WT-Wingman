//! Diagnostics projection and jump-to-line helpers for [`EditorState`].

use gpui::{App, Entity, Window};
use gpui_base::input::{Diagnostic, DiagnosticSeverity, EditorState, Position, Rope, RopeExt as _};

/// Diagnostic severity level displayed as squiggly underlines and diagnostic popovers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditorDiagnosticSeverity {
    /// Fatal syntax or validation error.
    Error,
    /// Non-fatal warning (e.g. missing `{placeholder}`).
    Warning,
    /// Informational message.
    Info,
    /// Subtle suggestion or hint.
    Hint,
}

impl From<EditorDiagnosticSeverity> for DiagnosticSeverity {
    fn from(severity: EditorDiagnosticSeverity) -> Self {
        match severity {
            EditorDiagnosticSeverity::Error => Self::Error,
            EditorDiagnosticSeverity::Warning => Self::Warning,
            EditorDiagnosticSeverity::Info => Self::Info,
            EditorDiagnosticSeverity::Hint => Self::Hint,
        }
    }
}

/// Validator diagnostic positioned in 1-based `(line, column)` coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorDiagnostic {
    /// 1-based line number in the document (`1` is the first line).
    pub line: usize,
    /// Optional 1-based character column within `line`. When omitted, the entire line is underlined.
    pub column: Option<usize>,
    /// Visual and semantic severity level.
    pub severity: EditorDiagnosticSeverity,
    /// Human-readable diagnostic message.
    pub message: String,
    /// Optional diagnostic source label (for example `"wingman-loc"`).
    pub source: Option<String>,
}

pub(crate) fn to_base_diagnostic(text: &Rope, diag: &EditorDiagnostic) -> Diagnostic {
    let line_count = text.lines_len().max(1);
    let zero_line = diag.line.saturating_sub(1).min(line_count - 1);
    let line_slice = text.slice_line(zero_line);
    let line_chars = line_slice.len_chars();

    let (start_char, end_char) = if line_chars == 0 {
        (0, 0)
    } else if let Some(col_1_based) = diag.column {
        let start = col_1_based.saturating_sub(1).min(line_chars - 1);
        let end = (start + 1).min(line_chars);
        (start, end)
    } else {
        let leading_ws = line_slice
            .chars()
            .take_while(|ch| ch.is_whitespace())
            .count();
        let start = if leading_ws < line_chars {
            leading_ws
        } else {
            0
        };
        (start, line_chars)
    };

    let start = Position::new(zero_line as u32, start_char as u32);
    let end = Position::new(zero_line as u32, end_char as u32);

    let mut base = Diagnostic::new(start..end, diag.message.clone()).with_severity(diag.severity);
    if let Some(source) = &diag.source {
        base = base.with_source(source.clone());
    }
    base
}

/// Replaces all diagnostics on `state` with `diagnostics`.
pub fn apply_diagnostics(
    state: &Entity<EditorState>,
    diagnostics: &[EditorDiagnostic],
    cx: &mut App,
) {
    state.update(cx, |editor, cx| {
        let text = editor.text().clone();
        let converted: Vec<Diagnostic> = diagnostics
            .iter()
            .map(|diag| to_base_diagnostic(&text, diag))
            .collect();
        if let Some(set) = editor.diagnostics_mut() {
            set.reset(&text);
            set.extend(converted);
        }
        editor.clear_diagnostic_popover(cx);
        cx.notify();
    });
}

/// Clears all diagnostics and dismisses any active diagnostic popover on `state`.
pub fn clear_diagnostics(state: &Entity<EditorState>, cx: &mut App) {
    state.update(cx, |editor, cx| {
        if let Some(set) = editor.diagnostics_mut() {
            set.clear();
        }
        editor.clear_diagnostic_popover(cx);
        cx.notify();
    });
}

/// Moves the caret to a 1-based `(line, optional column)` location and scrolls it into view.
pub fn jump_to_line(
    state: &Entity<EditorState>,
    line_1_based: usize,
    column_1_based: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) {
    state.update(cx, |editor, cx| {
        let text = editor.text();
        let line_count = text.lines_len().max(1);
        let zero_line = line_1_based.saturating_sub(1).min(line_count - 1);
        let line_chars = text.slice_line(zero_line).len_chars();
        let zero_col = column_1_based
            .unwrap_or(1)
            .saturating_sub(1)
            .min(line_chars);
        let pos = Position::new(zero_line as u32, zero_col as u32);
        editor.set_cursor_position(pos, window, cx);
    });
}
