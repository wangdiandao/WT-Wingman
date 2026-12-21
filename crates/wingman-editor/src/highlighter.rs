//! Zero-AST, viewport-only linear syntax highlighters for War Thunder `.csv`, `.blk`,
//! and localization text strings (`{placeholders}`, `%s`, `<color=...>`, `\t`, `U+200B`).
//!
//! Runs in O(visible bytes) with zero AST memory overhead regardless of file size, so even
//! 40,000-line `units.csv` files scroll and edit at 60 fps.

use std::cell::OnceCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{Context, HighlightStyle, SharedString, Window};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit as BaseInputEdit, InputHighlighter,
    InputHighlighterFactory, Rope, RopeExt as _,
};

use crate::language::EditorLanguage;

/// Byte threshold above which documents switch to large-document mode (`96 KiB`).
pub const LARGE_DOCUMENT_MAX_BYTES: usize = 96 * 1024;

/// Line-count threshold above which documents switch to large-document mode (`1,500` lines).
pub const LARGE_DOCUMENT_MAX_LINES: usize = 1_500;

/// Returns `true` when `text` exceeds WT-Wingman's large-document thresholds
/// ([`LARGE_DOCUMENT_MAX_BYTES`] or [`LARGE_DOCUMENT_MAX_LINES`]).
pub fn is_large_document(text: &str) -> bool {
    if text.len() > LARGE_DOCUMENT_MAX_BYTES {
        return true;
    }
    let mut lines = 1usize;
    for &b in text.as_bytes() {
        if b == b'\n' {
            lines += 1;
            if lines > LARGE_DOCUMENT_MAX_LINES {
                return true;
            }
        }
    }
    false
}

/// Returns `true` when `rope` exceeds WT-Wingman's large-document thresholds
/// ([`LARGE_DOCUMENT_MAX_BYTES`] or [`LARGE_DOCUMENT_MAX_LINES`]).
pub fn is_large_rope(rope: &Rope) -> bool {
    rope.len() > LARGE_DOCUMENT_MAX_BYTES || rope.lines_len() > LARGE_DOCUMENT_MAX_LINES
}

/// Returns a cached `gpui-base` [`InputHighlighterFactory`] backed by WT-Wingman's zero-AST
/// linear highlighters.
pub(crate) fn input_highlighter_factory() -> InputHighlighterFactory {
    thread_local! {
        static FACTORY: OnceCell<InputHighlighterFactory> = const { OnceCell::new() };
    }

    FACTORY.with(|cell| {
        cell.get_or_init(|| {
            Rc::new(|language| {
                EditorLanguage::from_name(language).map(|lang| {
                    Box::new(FastWingmanHighlighter::new(lang)) as Box<dyn InputHighlighter>
                })
            })
        })
        .clone()
    })
}

struct FastWingmanHighlighter {
    language: EditorLanguage,
    text: Rope,
}

impl FastWingmanHighlighter {
    fn new(language: EditorLanguage) -> Self {
        Self {
            language,
            text: Rope::new(),
        }
    }
}

impl InputHighlighter for FastWingmanHighlighter {
    fn language(&self) -> SharedString {
        self.language.into()
    }

    fn update(
        &mut self,
        _edit: Option<BaseInputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.text = text.clone();
    }

    fn update_batch(
        &mut self,
        edits: &[(BaseInputEdit, Rope)],
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        if let Some((_, text)) = edits.last() {
            self.text = text.clone();
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        highlight_range(self.language, &self.text, range, resolver)
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }

    fn fold_ranges_for_edit(&self, _range: Range<usize>, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

struct Palette {
    default: HighlightStyle,
    property: HighlightStyle,
    string: HighlightStyle,
    escape: HighlightStyle,
    number: HighlightStyle,
    boolean: HighlightStyle,
    type_name: HighlightStyle,
    comment: HighlightStyle,
    punctuation: HighlightStyle,
    attribute: HighlightStyle,
}

impl Palette {
    fn from_resolver(resolver: &dyn HighlightStyleResolver) -> Self {
        let get = |name: &str| resolver.style(name).unwrap_or_default();
        Self {
            default: HighlightStyle::default(),
            property: get("property"),
            string: get("string"),
            escape: get("escape"),
            number: get("number"),
            boolean: get("boolean"),
            type_name: get("type"),
            comment: get("comment"),
            punctuation: get("punctuation.delimiter"),
            attribute: get("attribute"),
        }
    }
}

fn floor_char_boundary(text: &Rope, offset: usize) -> usize {
    let mut pos = offset.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn ceil_char_boundary(text: &Rope, offset: usize) -> usize {
    let len = text.len();
    let mut pos = offset.min(len);
    while pos < len && !text.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

pub(crate) fn highlight_range(
    language: EditorLanguage,
    text: &Rope,
    range: &Range<usize>,
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if range.is_empty() || text.len() == 0 {
        return Vec::new();
    }

    let start = floor_char_boundary(text, range.start);
    let end = ceil_char_boundary(text, range.end);
    if start >= end {
        return Vec::new();
    }

    let palette = Palette::from_resolver(resolver);
    let slice_str = text.slice(start..end).to_string();
    let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(64);

    match language {
        EditorLanguage::PlainText => {
            highlight_loc_text(&slice_str, start, palette.default, &palette, &mut runs);
        }
        EditorLanguage::Csv => {
            let bytes = slice_str.as_bytes();
            let mut line_rel = 0usize;
            while line_rel < bytes.len() {
                let nl = bytes[line_rel..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map(|p| line_rel + p + 1)
                    .unwrap_or(bytes.len());
                let line = &slice_str[line_rel..nl];
                let content_len = line.trim_end_matches(['\r', '\n']).len();
                let abs = start + line_rel;
                highlight_csv_line(&line[..content_len], abs, abs == 0, &palette, &mut runs);
                if content_len < line.len() {
                    push_run(
                        &mut runs,
                        (abs + content_len)..(abs + line.len()),
                        palette.default,
                    );
                }
                line_rel = nl;
            }
        }
        EditorLanguage::Blk => {
            let bytes = slice_str.as_bytes();
            let mut line_rel = 0usize;
            while line_rel < bytes.len() {
                let nl = bytes[line_rel..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map(|p| line_rel + p + 1)
                    .unwrap_or(bytes.len());
                let line = &slice_str[line_rel..nl];
                let content_len = line.trim_end_matches(['\r', '\n']).len();
                let abs = start + line_rel;
                highlight_blk_line(&line[..content_len], abs, &palette, &mut runs);
                if content_len < line.len() {
                    push_run(
                        &mut runs,
                        (abs + content_len)..(abs + line.len()),
                        palette.default,
                    );
                }
                line_rel = nl;
            }
        }
    }

    if runs.is_empty() {
        runs.push((start..end, palette.default));
    }
    runs
}

/// Highlights War Thunder localization text runs: `{placeholders}`, `%s`/`%d`, `<color=...>`,
/// `\t`, literal `\\t`, and zero-width space `\u{200B}`.
fn highlight_loc_text(
    text: &str,
    abs_start: usize,
    base_style: HighlightStyle,
    palette: &Palette,
    runs: &mut Vec<(Range<usize>, HighlightStyle)>,
) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut plain_start = 0usize;

    let flush_plain =
        |runs: &mut Vec<(Range<usize>, HighlightStyle)>, p_start: usize, end: usize| {
            if p_start < end {
                push_run(runs, (abs_start + p_start)..(abs_start + end), base_style);
            }
        };

    while i < len {
        // Tab character or literal `\t`
        if bytes[i] == b'\t' {
            flush_plain(runs, plain_start, i);
            push_run(runs, (abs_start + i)..(abs_start + i + 1), palette.escape);
            i += 1;
            plain_start = i;
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < len && matches!(bytes[i + 1], b't' | b'n' | b'r') {
            flush_plain(runs, plain_start, i);
            push_run(runs, (abs_start + i)..(abs_start + i + 2), palette.escape);
            i += 2;
            plain_start = i;
            continue;
        }
        // UTF-8 zero-width space U+200B (`0xE2 0x80 0x8B`)
        if i + 2 < len && bytes[i] == 0xE2 && bytes[i + 1] == 0x80 && bytes[i + 2] == 0x8B {
            flush_plain(runs, plain_start, i);
            push_run(runs, (abs_start + i)..(abs_start + i + 3), palette.escape);
            i += 3;
            plain_start = i;
            continue;
        }
        // `{placeholder}`
        if bytes[i] == b'{'
            && let Some(rel_end) = text[i..].find('}')
            && (2..=48).contains(&rel_end)
            && !text[i..=i + rel_end].contains('\n')
        {
            flush_plain(runs, plain_start, i);
            push_run(
                runs,
                (abs_start + i)..(abs_start + i + rel_end + 1),
                palette.attribute,
            );
            i += rel_end + 1;
            plain_start = i;
            continue;
        }
        // `%s`, `%d`, `%f`, `%i`, `%u`
        if bytes[i] == b'%'
            && i + 1 < len
            && matches!(bytes[i + 1], b's' | b'd' | b'f' | b'i' | b'u')
        {
            flush_plain(runs, plain_start, i);
            push_run(
                runs,
                (abs_start + i)..(abs_start + i + 2),
                palette.attribute,
            );
            i += 2;
            plain_start = i;
            continue;
        }
        // `<color=...>` or `</color>`
        if bytes[i] == b'<'
            && (text[i..].starts_with("<color=") || text[i..].starts_with("</color>"))
            && let Some(rel_end) = text[i..].find('>')
            && rel_end <= 32
        {
            flush_plain(runs, plain_start, i);
            push_run(
                runs,
                (abs_start + i)..(abs_start + i + rel_end + 1),
                palette.type_name,
            );
            i += rel_end + 1;
            plain_start = i;
            continue;
        }

        // Advance to next UTF-8 char boundary safely
        let step = text[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }

    flush_plain(runs, plain_start, len);
}

fn highlight_csv_line(
    line: &str,
    abs_start: usize,
    is_header: bool,
    palette: &Palette,
    runs: &mut Vec<(Range<usize>, HighlightStyle)>,
) {
    if line.is_empty() {
        return;
    }
    if is_header && line.trim_start().starts_with('<') {
        push_run(runs, abs_start..(abs_start + line.len()), palette.type_name);
        return;
    }

    let bytes = line.as_bytes();
    let mut col_idx = 0usize;
    let mut field_start = 0usize;
    let mut in_quotes = false;
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes && bytes[i] == b';' {
            let field = &line[field_start..i];
            let style = if col_idx == 0 {
                palette.property
            } else {
                palette.string
            };
            if !field.is_empty() {
                highlight_loc_text(field, abs_start + field_start, style, palette, runs);
            }
            push_run(
                runs,
                (abs_start + i)..(abs_start + i + 1),
                palette.punctuation,
            );
            col_idx += 1;
            field_start = i + 1;
        }
        i += 1;
    }

    if field_start < line.len() {
        let field = &line[field_start..];
        let style = if col_idx == 0 {
            palette.property
        } else {
            palette.string
        };
        highlight_loc_text(field, abs_start + field_start, style, palette, runs);
    }
}

fn highlight_blk_line(
    line: &str,
    abs_start: usize,
    palette: &Palette,
    runs: &mut Vec<(Range<usize>, HighlightStyle)>,
) {
    if line.is_empty() {
        return;
    }
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        push_run(runs, abs_start..(abs_start + line.len()), palette.comment);
        return;
    }

    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            push_run(
                runs,
                (abs_start + i)..(abs_start + bytes.len()),
                palette.comment,
            );
            break;
        }
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push_run(runs, (abs_start + start)..(abs_start + i), palette.string);
            continue;
        }
        if bytes[i] == b':' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            push_run(
                runs,
                (abs_start + start)..(abs_start + i),
                palette.type_name,
            );
            continue;
        }
        if matches!(bytes[i], b'{' | b'}' | b'=' | b',' | b';') {
            push_run(
                runs,
                (abs_start + i)..(abs_start + i + 1),
                palette.punctuation,
            );
            i += 1;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &line[start..i];
            let style = if matches!(ident, "yes" | "no" | "true" | "false") {
                palette.boolean
            } else {
                palette.property
            };
            push_run(runs, (abs_start + start)..(abs_start + i), style);
            continue;
        }
        if bytes[i].is_ascii_digit()
            || (bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            push_run(runs, (abs_start + start)..(abs_start + i), palette.number);
            continue;
        }

        let step = line[i..].chars().next().map_or(1, char::len_utf8);
        push_run(
            runs,
            (abs_start + i)..(abs_start + i + step),
            palette.default,
        );
        i += step;
    }
}

fn push_run(
    runs: &mut Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    style: HighlightStyle,
) {
    if range.is_empty() {
        return;
    }
    if let Some((last_range, last_style)) = runs.last_mut()
        && last_range.end == range.start
        && *last_style == style
    {
        last_range.end = range.end;
        return;
    }
    runs.push((range, style));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::hsla;

    struct TestResolver;

    impl HighlightStyleResolver for TestResolver {
        fn style(&self, name: &str) -> Option<HighlightStyle> {
            let hue = match name {
                "property" => 0.1,
                "string" => 0.2,
                "escape" => 0.3,
                "number" => 0.4,
                "boolean" => 0.5,
                "type" => 0.6,
                "comment" => 0.7,
                "punctuation.delimiter" => 0.8,
                "attribute" => 0.9,
                _ => return None,
            };
            Some(HighlightStyle::color(hsla(hue, 0.7, 0.6, 1.0)))
        }
    }

    #[test]
    fn csv_highlighter_covers_full_utf8_range_and_highlights_special_tokens() {
        let src = "\"<ID|readonly|noverify>\";\"<Chinese>\"\r\n\"exp_reasons/kill\";\"摧毁 {target} <color=@good>OK</color> \\t\u{200B}\"\r\n";
        let rope = Rope::from(src);
        let resolver = TestResolver;
        let runs = highlight_range(EditorLanguage::Csv, &rope, &(0..src.len()), &resolver);

        assert!(!runs.is_empty());
        assert_eq!(runs.first().unwrap().0.start, 0);
        assert_eq!(runs.last().unwrap().0.end, src.len());
        for pair in runs.windows(2) {
            assert_eq!(pair[0].0.end, pair[1].0.start, "runs must be contiguous");
        }
        assert!(
            runs.iter()
                .any(|(_, s)| Some(*s) == resolver.style("attribute"))
        );
        assert!(runs.iter().any(|(_, s)| Some(*s) == resolver.style("type")));
        assert!(
            runs.iter()
                .any(|(_, s)| Some(*s) == resolver.style("escape"))
        );
    }

    #[test]
    fn blk_and_plaintext_highlighters_are_utf8_safe() {
        let blk = "// comment\nlocTable {\n  file:t=\"%lang/menu.csv\"\n  count:i=42\n  testLocalization:b=yes\n}\n";
        let rope = Rope::from(blk);
        let resolver = TestResolver;
        let blk_runs = highlight_range(EditorLanguage::Blk, &rope, &(0..blk.len()), &resolver);
        assert_eq!(blk_runs.first().unwrap().0.start, 0);
        assert_eq!(blk_runs.last().unwrap().0.end, blk.len());
        assert!(
            blk_runs
                .iter()
                .any(|(_, s)| Some(*s) == resolver.style("comment"))
        );
        assert!(
            blk_runs
                .iter()
                .any(|(_, s)| Some(*s) == resolver.style("string"))
        );
        assert!(
            blk_runs
                .iter()
                .any(|(_, s)| Some(*s) == resolver.style("number"))
        );
        assert!(
            blk_runs
                .iter()
                .any(|(_, s)| Some(*s) == resolver.style("boolean"))
        );

        let plain = "击毁目标 %s + {player} \t完成";
        let plain_rope = Rope::from(plain);
        let plain_runs = highlight_range(
            EditorLanguage::PlainText,
            &plain_rope,
            &(0..plain.len()),
            &resolver,
        );
        assert_eq!(plain_runs.first().unwrap().0.start, 0);
        assert_eq!(plain_runs.last().unwrap().0.end, plain.len());
        assert!(
            plain_runs
                .iter()
                .any(|(_, s)| Some(*s) == resolver.style("attribute"))
        );
        assert!(
            plain_runs
                .iter()
                .any(|(_, s)| Some(*s) == resolver.style("escape"))
        );
    }
}
