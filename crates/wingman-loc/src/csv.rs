use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use encoding_rs::GB18030;
use serde::{Deserialize, Serialize};

use crate::LocError;

/// Character encoding detected when reading a War Thunder CSV file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DetectedEncoding {
    Utf8,
    Utf8Bom,
    Gb18030,
}

/// Dominant record line ending detected in a CSV file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    Crlf,
    Lf,
    Cr,
}

impl LineEnding {
    /// Returns the line ending string sequence.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crlf => "\r\n",
            Self::Lf => "\n",
            Self::Cr => "\r",
        }
    }
}

/// A single row in a War Thunder semicolon-delimited CSV table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvRow {
    pub cells: Vec<String>,
}

impl CsvRow {
    /// Returns the localization key (column 0), or an empty string if the row is empty.
    pub fn key(&self) -> &str {
        self.cells.first().map(String::as_str).unwrap_or("")
    }

    /// Returns the value at column `idx`, if present.
    pub fn get(&self, idx: usize) -> Option<&str> {
        self.cells.get(idx).map(String::as_str)
    }

    /// Sets the value at column `idx`, growing the row with empty cells if necessary.
    ///
    /// Preserves every character verbatim (including `\t`, literal `\\t`, and `\u{200B}`).
    pub fn set(&mut self, idx: usize, value: String) {
        if self.cells.len() <= idx {
            self.cells.resize(idx + 1, String::new());
        }
        self.cells[idx] = value;
    }

    /// Returns `true` if this row has an empty key or no non-empty values in any language column
    /// (such as community section dividers like `美空;;;` or `<CUSTOM_TOOLTIP>;`).
    pub fn is_blank_or_divider(&self, lang_col_indices: &[usize]) -> bool {
        let key = self.key();
        if key.trim().is_empty() {
            return true;
        }
        if key.starts_with('<') && key.ends_with('>') {
            return true;
        }
        if lang_col_indices.is_empty() {
            return self.cells.iter().skip(1).all(|c| c.is_empty());
        }
        lang_col_indices
            .iter()
            .all(|&idx| self.get(idx).is_none_or(str::is_empty))
    }
}

/// Parsed War Thunder semicolon (`;`) localization CSV table.
///
/// Guarantees:
/// - Decodes UTF-8, UTF-8 with BOM (`\u{FEFF}`), and GB18030 fallback.
/// - Handles `\r\n`, `\n`, and standalone `\r` record separators.
/// - Handles quoted fields containing `;`, embedded newlines, and `""` quote escapes.
/// - Handles fullwidth vertical bars in headers such as `<ID｜readonly｜noverify>`.
/// - **NEVER** strips or normalizes `\t`, literal `\t` (`\\t`), or zero-width spaces (`\u{200B}`)
///   inside cell values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvTable {
    pub encoding: DetectedEncoding,
    pub line_ending: LineEnding,
    pub headers: Vec<String>,
    pub rows: Vec<CsvRow>,
    /// True when the source CSV quotes every field (e.g. NaoFu WT Hub `#9603` bundles).
    pub quote_all: bool,
}

impl CsvTable {
    /// Creates a new minimal UTF-8 table with the given headers (e.g. `["<ID|readonly|noverify>", "<Chinese>"]`).
    pub fn new(headers: Vec<String>) -> Self {
        Self {
            encoding: DetectedEncoding::Utf8,
            line_ending: LineEnding::Crlf,
            headers,
            rows: Vec::new(),
            quote_all: false,
        }
    }

    /// Reads and parses a War Thunder CSV file from disk.
    pub fn parse_file(path: &Path) -> Result<Self, LocError> {
        let bytes = fs::read(path).map_err(|e| LocError::io(path, e))?;
        Self::parse_bytes_with_context(&bytes, &path.display().to_string())
    }

    /// Parses a War Thunder CSV from raw bytes.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, LocError> {
        Self::parse_bytes_with_context(bytes, "<bytes>")
    }

    fn parse_bytes_with_context(bytes: &[u8], context: &str) -> Result<Self, LocError> {
        let (text, encoding) = decode_text(bytes);
        let line_ending = detect_line_ending(&text);
        let quote_all = detect_quote_all(&text);

        let mut records = parse_semicolon_records(&text);

        // Drop completely empty trailing records caused by trailing newlines.
        while records
            .last()
            .is_some_and(|r| r.len() == 1 && r[0].is_empty())
        {
            records.pop();
        }

        if records.is_empty() {
            return Err(LocError::InvalidCsv {
                context: context.to_string(),
                message: "CSV file is empty".to_string(),
            });
        }

        let headers = records.remove(0);
        if headers.is_empty() || !is_id_header(&headers[0]) {
            return Err(LocError::InvalidCsv {
                context: context.to_string(),
                message: format!(
                    "expected War Thunder ID header in column 0, found {:?}",
                    headers.first()
                ),
            });
        }

        let rows = records
            .into_iter()
            .filter(|cells| !(cells.len() == 1 && cells[0].is_empty()))
            .map(|cells| CsvRow { cells })
            .collect();

        Ok(Self {
            encoding,
            line_ending,
            headers,
            rows,
            quote_all,
        })
    }

    /// Finds a column index by name (case-insensitive, ignoring optional `<...>` angle brackets).
    pub fn find_column(&self, name: &str) -> Option<usize> {
        let target = normalize_header_name(name);
        self.headers
            .iter()
            .position(|h| normalize_header_name(h) == target)
    }

    /// Ensures a column exists (adding `<Name>` if missing) and returns its column index.
    pub fn ensure_column(&mut self, name: &str) -> usize {
        if let Some(idx) = self.find_column(name) {
            return idx;
        }
        let formatted = if name.starts_with('<') && name.ends_with('>') {
            name.to_string()
        } else {
            format!("<{name}>")
        };
        // Insert before trailing empty column if the header ended with a stray semicolon.
        if self.headers.last().is_some_and(String::is_empty) {
            let idx = self.headers.len() - 1;
            self.headers.insert(idx, formatted);
            idx
        } else {
            self.headers.push(formatted);
            self.headers.len() - 1
        }
    }

    /// Returns all translation language columns as `(column_index, canonical_name)` pairs,
    /// skipping column 0 (ID), `<Comments>`, `<max_chars>`, and empty trailing columns.
    pub fn language_columns(&self) -> Vec<(usize, String)> {
        self.headers
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(idx, raw)| {
                let name = strip_angle_brackets(raw).trim();
                if name.is_empty() {
                    return None;
                }
                let lower = name.to_ascii_lowercase();
                if matches!(lower.as_str(), "comments" | "max_chars" | "comment" | "id") {
                    return None;
                }
                Some((idx, name.to_string()))
            })
            .collect()
    }

    /// Builds a key -> row index lookup map (if duplicate keys exist, the last occurrence wins,
    /// matching War Thunder's runtime loader).
    pub fn key_index(&self) -> BTreeMap<String, usize> {
        let mut map = BTreeMap::new();
        for (idx, row) in self.rows.iter().enumerate() {
            let k = row.key();
            if !k.is_empty() {
                map.insert(k.to_string(), idx);
            }
        }
        map
    }

    /// Serializes the table back into War Thunder semicolon CSV bytes.
    ///
    /// Preserves UTF-8 BOM if the original table had one, preserves the detected line ending,
    /// and never strips or normalizes `\t`, literal `\\t`, or `\u{200B}` in any cell.
    pub fn to_bytes(&self) -> Vec<u8> {
        let bom_len = if self.encoding == DetectedEncoding::Utf8Bom {
            3
        } else {
            0
        };
        let mut out = String::with_capacity(self.estimate_csv_capacity() + bom_len);
        if self.encoding == DetectedEncoding::Utf8Bom {
            out.push('\u{FEFF}');
        }
        self.write_csv_into(&mut out);
        out.into_bytes()
    }

    /// Serializes the table to a UTF-8 string (without BOM).
    pub fn to_csv_string(&self) -> String {
        let mut out = String::with_capacity(self.estimate_csv_capacity());
        self.write_csv_into(&mut out);
        out
    }

    fn estimate_csv_capacity(&self) -> usize {
        let eol_len = self.line_ending.as_str().len();
        let quote_overhead = if self.quote_all { 2 } else { 0 };
        let header_bytes: usize = self
            .headers
            .iter()
            .map(|h| h.len() + 1 + quote_overhead)
            .sum::<usize>()
            + eol_len;
        let rows_bytes: usize = self
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|c| c.len() + 1 + quote_overhead)
                    .sum::<usize>()
                    + eol_len
            })
            .sum();
        header_bytes + rows_bytes
    }

    fn write_csv_into(&self, out: &mut String) {
        let eol = self.line_ending.as_str();
        write_csv_record(out, &self.headers, self.quote_all);
        out.push_str(eol);
        for row in &self.rows {
            write_csv_record(out, &row.cells, self.quote_all);
            out.push_str(eol);
        }
    }
}

/// Checks whether a header cell is a valid War Thunder localization ID column header.
///
/// Accepts standard `<ID|readonly|noverify>`, fullwidth `<ID｜readonly｜noverify>` (`#7701`),
/// plain `<ID>`, or `ID`.
pub fn is_id_header(raw: &str) -> bool {
    let trimmed = strip_angle_brackets(raw.trim());
    let first_part = trimmed.split(['|', '\u{FF5C}']).next().unwrap_or("").trim();
    first_part.eq_ignore_ascii_case("id")
}

/// Strips surrounding `<` and `>` from a War Thunder CSV header name.
pub fn strip_angle_brackets(raw: &str) -> &str {
    let s = raw.trim();
    if let Some(inner) = s.strip_prefix('<').and_then(|v| v.strip_suffix('>')) {
        inner
    } else {
        s
    }
}

fn normalize_header_name(raw: &str) -> String {
    strip_angle_brackets(raw).trim().to_ascii_lowercase()
}

fn decode_text(bytes: &[u8]) -> (Cow<'_, str>, DetectedEncoding) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF])
        && let Ok(s) = std::str::from_utf8(rest)
    {
        return (Cow::Borrowed(s), DetectedEncoding::Utf8Bom);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (Cow::Borrowed(s), DetectedEncoding::Utf8);
    }
    let (decoded, _, _) = GB18030.decode(bytes);
    (decoded, DetectedEncoding::Gb18030)
}

fn detect_line_ending(text: &str) -> LineEnding {
    let bytes = text.as_bytes();
    let mut crlf = 0usize;
    let mut lf = 0usize;
    let mut cr = 0usize;
    let mut i = 0;
    let limit = bytes.len().min(16_384);
    while i < limit {
        match bytes[i] {
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    crlf += 1;
                    i += 2;
                    continue;
                }
                cr += 1;
            }
            b'\n' => lf += 1,
            _ => {}
        }
        i += 1;
    }
    if crlf >= lf && crlf >= cr && crlf > 0 {
        LineEnding::Crlf
    } else if cr > lf && cr > 0 {
        LineEnding::Cr
    } else if lf > 0 {
        LineEnding::Lf
    } else {
        LineEnding::Crlf
    }
}

fn detect_quote_all(text: &str) -> bool {
    text.starts_with("\"<")
}

/// High-throughput byte-slice semicolon CSV state-machine parser preserving all in-cell
/// characters (`\t`, `\\t`, `\u{200B}`, embedded newlines in quoted fields) and handling
/// `\r\n`, `\n`, and standalone `\r`.
///
/// All delimiters and syntax tokens (`;`, `"`, `\r`, `\n`, ` `) are single-byte ASCII (`< 0x80`),
/// so they never occur inside multi-byte UTF-8 sequences and byte-index slicing is always valid.
fn parse_semicolon_records(input: &str) -> Vec<Vec<String>> {
    let bytes = input.as_bytes();
    let len = bytes.len();

    let mut records: Vec<Vec<String>> = Vec::with_capacity((len / 80).clamp(16, 131_072));
    let mut expected_cols = 4usize;
    let mut current_row: Vec<String> = Vec::with_capacity(expected_cols);
    let mut current_field = String::new();

    let mut i = 0usize;
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut just_closed_quote = false;

    while i < len {
        if in_quotes {
            let start = i;
            while i < len && bytes[i] != b'"' {
                i += 1;
            }
            if i < len {
                // `bytes[i] == b'"'`
                if i + 1 < len && bytes[i + 1] == b'"' {
                    // Escaped quote `""` -> include the first `"` in the slice and skip the second.
                    current_field.push_str(&input[start..=i]);
                    i += 2;
                } else {
                    if i > start {
                        if current_field.is_empty() {
                            current_field = input[start..i].to_owned();
                        } else {
                            current_field.push_str(&input[start..i]);
                        }
                    }
                    i += 1;
                    in_quotes = false;
                    just_closed_quote = true;
                }
            } else if i > start {
                // Unclosed quote at EOF: preserve remaining content verbatim.
                if current_field.is_empty() {
                    current_field = input[start..i].to_owned();
                } else {
                    current_field.push_str(&input[start..i]);
                }
            }
            continue;
        }

        if just_closed_quote {
            // Ignore stray ASCII spaces between closing quote and `;` or EOL (seen in #7190).
            while i < len && bytes[i] == b' ' {
                i += 1;
            }
            if i >= len {
                break;
            }
            match bytes[i] {
                b';' => {
                    current_row.push(std::mem::take(&mut current_field));
                    at_field_start = true;
                    just_closed_quote = false;
                    i += 1;
                }
                b'\r' => {
                    i += 1;
                    if i < len && bytes[i] == b'\n' {
                        i += 1;
                    }
                    current_row.push(std::mem::take(&mut current_field));
                    if records.is_empty() && !current_row.is_empty() {
                        expected_cols = current_row.len();
                    }
                    records.push(std::mem::replace(
                        &mut current_row,
                        Vec::with_capacity(expected_cols),
                    ));
                    at_field_start = true;
                    just_closed_quote = false;
                }
                b'\n' => {
                    i += 1;
                    current_row.push(std::mem::take(&mut current_field));
                    if records.is_empty() && !current_row.is_empty() {
                        expected_cols = current_row.len();
                    }
                    records.push(std::mem::replace(
                        &mut current_row,
                        Vec::with_capacity(expected_cols),
                    ));
                    at_field_start = true;
                    just_closed_quote = false;
                }
                _ => {
                    // Lenient fallback if text follows a closing quote without delimiter;
                    // `at_field_start` is already `false`, so re-entering the unquoted scan
                    // copies all bytes (including any `"`) until `;`, `\r`, or `\n`.
                    just_closed_quote = false;
                }
            }
            continue;
        }

        if at_field_start && bytes[i] == b'"' {
            in_quotes = true;
            at_field_start = false;
            i += 1;
            continue;
        }

        // Fast unquoted run: scan forward until `;`, `\r`, or `\n`.
        let start = i;
        while i < len && !matches!(bytes[i], b';' | b'\r' | b'\n') {
            i += 1;
        }
        if i > start {
            at_field_start = false;
        }

        if i < len {
            let field = if current_field.is_empty() {
                if i > start {
                    input[start..i].to_owned()
                } else {
                    String::new()
                }
            } else {
                if i > start {
                    current_field.push_str(&input[start..i]);
                }
                std::mem::take(&mut current_field)
            };

            match bytes[i] {
                b';' => {
                    current_row.push(field);
                    at_field_start = true;
                    i += 1;
                }
                b'\r' => {
                    i += 1;
                    if i < len && bytes[i] == b'\n' {
                        i += 1;
                    }
                    current_row.push(field);
                    if records.is_empty() && !current_row.is_empty() {
                        expected_cols = current_row.len();
                    }
                    records.push(std::mem::replace(
                        &mut current_row,
                        Vec::with_capacity(expected_cols),
                    ));
                    at_field_start = true;
                }
                b'\n' => {
                    i += 1;
                    current_row.push(field);
                    if records.is_empty() && !current_row.is_empty() {
                        expected_cols = current_row.len();
                    }
                    records.push(std::mem::replace(
                        &mut current_row,
                        Vec::with_capacity(expected_cols),
                    ));
                    at_field_start = true;
                }
                _ => unreachable!("loop only breaks on ';', '\\r', or '\\n'"),
            }
        } else if i > start {
            if current_field.is_empty() {
                current_field = input[start..i].to_owned();
            } else {
                current_field.push_str(&input[start..i]);
            }
        }
    }

    if !current_field.is_empty() || !current_row.is_empty() {
        current_row.push(current_field);
        records.push(current_row);
    }

    records
}

fn write_csv_record(out: &mut String, cells: &[String], quote_all: bool) {
    for (i, cell) in cells.iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        write_csv_cell(out, cell, quote_all);
    }
}

pub(crate) fn write_csv_cell(out: &mut String, cell: &str, quote_all: bool) {
    let bytes = cell.as_bytes();
    let mut needs_quote = quote_all;
    let mut has_quote = false;
    for &b in bytes {
        match b {
            b'"' => {
                needs_quote = true;
                has_quote = true;
                break;
            }
            b';' | b'\n' | b'\r' => {
                needs_quote = true;
            }
            _ => {}
        }
    }
    if needs_quote {
        out.push('"');
        if has_quote {
            let mut start = 0usize;
            for (idx, &b) in bytes.iter().enumerate() {
                if b == b'"' {
                    out.push_str(&cell[start..=idx]);
                    out.push('"');
                    start = idx + 1;
                }
            }
            out.push_str(&cell[start..]);
        } else {
            out.push_str(cell);
        }
        out.push('"');
    } else {
        out.push_str(cell);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_slice_csv_edge_cases_and_round_trip() {
        // Tabs, literal \t, ZWSP, escaped quotes, lone quoted quote, multiline quoted cell,
        // stray spaces after closing quote (#7190), lenient text/quote after closing quote,
        // and trailing empty cells.
        let raw = "<ID|readonly|noverify>;<Chinese>;<English>;<Comments>\r\n\
                   key/special;新\\t改\t进\u{200B}文;\"Quoted;with\"\"quotes\"\"\nline2\u{200B}\\t\t\";\r\n\
                   key/single_quote;\"\"\"\";\"\"\"a\"\"\";\r\n\
                   \"key/spaces\"   ;\"值带空格后\"  ;  plain  ; \r\n\
                   key/lenient;\"前\"中文;\"a\" \"b\";end\r\n\
                   key/mid_quote;unquoted\"quote;ok;";

        let table = CsvTable::parse_bytes(raw.as_bytes()).unwrap();
        assert_eq!(table.line_ending, LineEnding::Crlf);
        assert_eq!(table.rows.len(), 5);

        assert_eq!(table.rows[0].key(), "key/special");
        assert_eq!(table.rows[0].get(1), Some("新\\t改\t进\u{200B}文"));
        assert_eq!(
            table.rows[0].get(2),
            Some("Quoted;with\"quotes\"\nline2\u{200B}\\t\t")
        );
        assert_eq!(table.rows[0].get(3), Some(""));

        assert_eq!(table.rows[1].get(1), Some("\""));
        assert_eq!(table.rows[1].get(2), Some("\"a\""));

        assert_eq!(table.rows[2].key(), "key/spaces");
        assert_eq!(table.rows[2].get(1), Some("值带空格后"));
        assert_eq!(table.rows[2].get(2), Some("  plain  "));
        assert_eq!(table.rows[2].get(3), Some(" "));

        assert_eq!(table.rows[3].get(1), Some("前中文"));
        assert_eq!(table.rows[3].get(2), Some("a\"b\""));
        assert_eq!(table.rows[3].get(3), Some("end"));

        assert_eq!(table.rows[4].get(1), Some("unquoted\"quote"));
        assert_eq!(table.rows[4].get(2), Some("ok"));
        assert_eq!(table.rows[4].get(3), Some(""));

        // Round-trip serialization preserves every cell verbatim.
        let bytes = table.to_bytes();
        let reparsed = CsvTable::parse_bytes(&bytes).unwrap();
        assert_eq!(reparsed, table);

        // Standalone \r (#7190) + trailing spaces after closing quote + LF + quote_all + BOM.
        let cr_raw =
            "\"<ID|readonly|noverify>\";\"<Chinese>\"\r\"k1\"  ;\"值1\"   \r\"k2\";\"值\u{200B}2\"";
        let mut bom_cr = vec![0xEF, 0xBB, 0xBF];
        bom_cr.extend_from_slice(cr_raw.as_bytes());
        let cr_table = CsvTable::parse_bytes(&bom_cr).unwrap();
        assert_eq!(cr_table.encoding, DetectedEncoding::Utf8Bom);
        assert_eq!(cr_table.line_ending, LineEnding::Cr);
        assert!(cr_table.quote_all);
        assert_eq!(cr_table.rows.len(), 2);
        assert_eq!(cr_table.rows[0].key(), "k1");
        assert_eq!(cr_table.rows[0].get(1), Some("值1"));
        assert_eq!(cr_table.rows[1].key(), "k2");
        assert_eq!(cr_table.rows[1].get(1), Some("值\u{200B}2"));

        let cr_bytes = cr_table.to_bytes();
        assert!(cr_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let cr_reparsed = CsvTable::parse_bytes(&cr_bytes).unwrap();
        assert_eq!(cr_reparsed, cr_table);

        // Unclosed quote at EOF still preserves trailing text without panicking.
        let unclosed = "<ID>;<Chinese>\nk_eof;\"未闭合\u{200B}文本";
        let unclosed_table = CsvTable::parse_bytes(unclosed.as_bytes()).unwrap();
        assert_eq!(unclosed_table.line_ending, LineEnding::Lf);
        assert_eq!(unclosed_table.rows[0].get(1), Some("未闭合\u{200B}文本"));
    }
}
