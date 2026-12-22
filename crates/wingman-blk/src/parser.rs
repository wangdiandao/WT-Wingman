use crate::ast::{BlkBlock, BlkDocument, BlkItem, BlkProperty, BlkValue, BlkValueType, Span};
use crate::binary::decode_binary_blk;
use crate::encoding::{DecodedBlkText, TextEncoding, decode_blk_bytes, detect_binary_blk};
use crate::error::BlkError;

const MAX_NESTING_DEPTH: usize = 64;

/// Parses a text `.blk` string into a lossless, span-annotated [`BlkDocument`].
pub fn parse_blk(source: &str) -> Result<BlkDocument, BlkError> {
    let mut parser = Parser::new(source);
    let items = parser.parse_items(false, 0)?;
    Ok(BlkDocument { items })
}

/// Decodes raw `.blk` bytes (UTF-8 / UTF-8 BOM / GB18030, or supported binary `.blk` formats)
/// and parses them into a [`BlkDocument`].
pub fn parse_blk_bytes(bytes: &[u8]) -> Result<(BlkDocument, DecodedBlkText), BlkError> {
    if let Some(format) = detect_binary_blk(bytes) {
        return match decode_binary_blk(bytes) {
            Ok(doc) => Ok((
                doc,
                DecodedBlkText {
                    text: String::new(),
                    encoding: TextEncoding::Binary(format),
                },
            )),
            Err(_) => Err(BlkError::BinaryFile { format }),
        };
    }
    let decoded = decode_blk_bytes(bytes)?;
    let doc = parse_blk(&decoded.text)?;
    Ok((doc, decoded))
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn line_col(&self, offset: usize) -> (usize, usize) {
        let clamped = offset.min(self.src.len());
        let prefix = &self.src[..clamped];
        let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
        let last_nl = prefix.rfind('\n').map_or(0, |idx| idx + 1);
        let col = clamped.saturating_sub(last_nl) + 1;
        (line, col)
    }

    fn err(&self, offset: usize, message: impl Into<String>) -> BlkError {
        let (line, column) = self.line_col(offset);
        BlkError::ParseError {
            line,
            column,
            message: message.into(),
        }
    }

    /// Skips whitespace, `;` separators, `//` line comments, and `/* */` block comments.
    fn skip_trivia(&mut self) -> Result<(), BlkError> {
        while !self.is_eof() {
            match self.peek() {
                Some(b) if b.is_ascii_whitespace() || b == b';' => {
                    self.pos += 1;
                }
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    self.pos += 2;
                    while let Some(b) = self.peek() {
                        if b == b'\n' || b == b'\r' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    let start = self.pos;
                    self.pos += 2;
                    let mut closed = false;
                    while self.pos + 1 < self.bytes.len() {
                        if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                            self.pos += 2;
                            closed = true;
                            break;
                        }
                        self.pos += 1;
                    }
                    if !closed {
                        return Err(self.err(start, "unterminated block comment"));
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }

    /// Skips horizontal spaces/tabs and comments within a statement before `:` / `{` / `=`.
    fn skip_inline_ws_and_comments(&mut self) -> Result<(), BlkError> {
        while !self.is_eof() {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    self.pos += 2;
                    while let Some(b) = self.peek() {
                        if b == b'\n' || b == b'\r' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    let start = self.pos;
                    self.pos += 2;
                    let mut closed = false;
                    while self.pos + 1 < self.bytes.len() {
                        if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                            self.pos += 2;
                            closed = true;
                            break;
                        }
                        self.pos += 1;
                    }
                    if !closed {
                        return Err(self.err(start, "unterminated block comment"));
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }

    fn skip_horizontal_ws(&mut self) {
        while let Some(b' ' | b'\t') = self.peek() {
            self.pos += 1;
        }
    }

    fn parse_items(&mut self, inside_block: bool, depth: usize) -> Result<Vec<BlkItem>, BlkError> {
        if depth > MAX_NESTING_DEPTH {
            return Err(self.err(self.pos, "maximum block nesting depth exceeded"));
        }

        let mut items = Vec::new();
        loop {
            self.skip_trivia()?;
            match self.peek() {
                None => {
                    if inside_block {
                        return Err(self.err(self.pos, "unexpected end of file inside block"));
                    }
                    break;
                }
                Some(b'}') => {
                    if inside_block {
                        break;
                    }
                    return Err(self.err(self.pos, "unexpected closing brace '}'"));
                }
                Some(_) => {}
            }

            let item_start = self.pos;
            let (name, name_span) = self.parse_ident_or_quoted()?;

            // Handle top-level `include "file.blk"` directives gracefully.
            if name.eq_ignore_ascii_case("include") {
                let saved = self.pos;
                self.skip_horizontal_ws();
                if matches!(self.peek(), Some(b'"' | b'\'')) {
                    let _ = self.parse_quoted_string()?;
                    continue;
                }
                self.pos = saved;
            }

            self.skip_inline_ws_and_comments()?;
            match self.peek() {
                Some(b'{') => {
                    let open_brace = self.pos;
                    self.pos += 1;
                    let children = self.parse_items(true, depth + 1)?;
                    self.skip_trivia()?;
                    if self.peek() != Some(b'}') {
                        return Err(self.err(open_brace, "expected closing '}' for block"));
                    }
                    let close_brace = self.pos;
                    self.pos += 1;
                    items.push(BlkItem::Block(BlkBlock {
                        name,
                        name_span,
                        open_brace,
                        close_brace,
                        span: Span::new(item_start, close_brace + 1),
                        items: children,
                    }));
                }
                Some(b':') => {
                    self.pos += 1;
                    self.skip_horizontal_ws();
                    let type_start = self.pos;
                    while let Some(b) = self.peek() {
                        if b.is_ascii_alphanumeric() || b == b'_' {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    if self.pos == type_start {
                        return Err(self.err(type_start, "expected property type tag after ':'"));
                    }
                    let type_tag = &self.src[type_start..self.pos];
                    let value_type = BlkValueType::from_tag(type_tag);

                    self.skip_horizontal_ws();
                    if self.peek() != Some(b'=') {
                        return Err(self.err(self.pos, "expected '=' after property type tag"));
                    }
                    self.pos += 1;
                    self.skip_horizontal_ws();

                    let (value, value_span) = self.parse_value(&value_type)?;
                    items.push(BlkItem::Property(BlkProperty {
                        key: name,
                        key_span: name_span,
                        value_type,
                        value,
                        value_span,
                        span: Span::new(item_start, value_span.end),
                    }));
                }
                Some(b'=') => {
                    // Untyped assignment occasionally appears in community configs; treat as Raw/Text.
                    self.pos += 1;
                    self.skip_horizontal_ws();
                    let value_type = BlkValueType::Unknown(String::new());
                    let (value, value_span) = self.parse_value(&value_type)?;
                    items.push(BlkItem::Property(BlkProperty {
                        key: name,
                        key_span: name_span,
                        value_type,
                        value,
                        value_span,
                        span: Span::new(item_start, value_span.end),
                    }));
                }
                _ => {
                    return Err(self.err(
                        self.pos,
                        format!("expected '{{' or ':type=' after identifier '{name}'"),
                    ));
                }
            }
        }
        Ok(items)
    }

    fn parse_ident_or_quoted(&mut self) -> Result<(String, Span), BlkError> {
        let start = self.pos;
        match self.peek() {
            Some(b'"' | b'\'') => {
                let (text, span) = self.parse_quoted_string()?;
                Ok((text, span))
            }
            Some(_) => {
                while let Some(b) = self.peek() {
                    if b.is_ascii_whitespace()
                        || matches!(b, b':' | b'=' | b'{' | b'}' | b';' | b'"' | b'\'')
                    {
                        break;
                    }
                    if b == b'/' && matches!(self.peek_at(1), Some(b'/' | b'*')) {
                        break;
                    }
                    self.pos += 1;
                }
                if self.pos == start {
                    return Err(self.err(start, "expected identifier or block name"));
                }
                let span = Span::new(start, self.pos);
                Ok((self.src[start..self.pos].to_owned(), span))
            }
            None => Err(self.err(start, "unexpected end of file")),
        }
    }

    fn parse_quoted_string(&mut self) -> Result<(String, Span), BlkError> {
        let start = self.pos;
        let quote = self
            .peek()
            .ok_or_else(|| self.err(start, "expected quote"))?;
        self.pos += 1;
        let mut out = String::new();
        while !self.is_eof() {
            let b = self.bytes[self.pos];
            if b == quote {
                self.pos += 1;
                return Ok((out, Span::new(start, self.pos)));
            }
            if b == b'~' || b == b'\\' {
                // Dagor BLK uses backslash (or occasionally tilde) escapes in strings;
                // preserve normal Windows path backslashes unless escaping quote/backslash.
                if b == b'\\'
                    && let Some(next) = self.peek_at(1)
                {
                    if next == quote || next == b'\\' {
                        out.push(next as char);
                        self.pos += 2;
                        continue;
                    }
                    if next == b'n' {
                        out.push('\n');
                        self.pos += 2;
                        continue;
                    }
                    if next == b'r' {
                        out.push('\r');
                        self.pos += 2;
                        continue;
                    }
                    if next == b't' {
                        out.push('\t');
                        self.pos += 2;
                        continue;
                    }
                }
            }
            let ch = self.src[self.pos..]
                .chars()
                .next()
                .ok_or_else(|| self.err(self.pos, "invalid UTF-8 boundary"))?;
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(self.err(start, "unterminated string literal"))
    }

    fn parse_value(&mut self, value_type: &BlkValueType) -> Result<(BlkValue, Span), BlkError> {
        if matches!(self.peek(), Some(b'"' | b'\'')) {
            let (s, span) = self.parse_quoted_string()?;
            return Ok((BlkValue::Text(s), span));
        }

        if matches!(value_type, BlkValueType::Matrix) && self.peek() == Some(b'[') {
            let start = self.pos;
            let mut bracket_depth = 0usize;
            while let Some(b) = self.peek() {
                if b == b'[' {
                    bracket_depth += 1;
                } else if b == b']' {
                    bracket_depth = bracket_depth.saturating_sub(1);
                    self.pos += 1;
                    if bracket_depth == 0 {
                        break;
                    }
                    continue;
                }
                self.pos += 1;
            }
            let raw = self.src[start..self.pos].trim().to_owned();
            return Ok((BlkValue::Raw(raw), Span::new(start, self.pos)));
        }

        let start = self.pos;
        while let Some(b) = self.peek() {
            if matches!(b, b'\n' | b'\r' | b';' | b'}') {
                break;
            }
            if b == b'/' && matches!(self.peek_at(1), Some(b'/' | b'*')) {
                break;
            }
            self.pos += 1;
        }

        let raw_slice = &self.src[start..self.pos];
        let trimmed = raw_slice.trim_end();
        let end = start + trimmed.len();
        let span = Span::new(start, end);
        let value = parse_typed_unquoted(trimmed, value_type);
        Ok((value, span))
    }
}

fn parse_typed_unquoted(raw: &str, value_type: &BlkValueType) -> BlkValue {
    match value_type {
        BlkValueType::Text => BlkValue::Text(raw.to_owned()),
        BlkValueType::Bool => match raw.to_ascii_lowercase().as_str() {
            "yes" | "true" | "1" => BlkValue::Bool(true),
            "no" | "false" | "0" => BlkValue::Bool(false),
            _ => BlkValue::Raw(raw.to_owned()),
        },
        BlkValueType::Int | BlkValueType::Int64 => raw
            .parse::<i64>()
            .map(BlkValue::Int)
            .unwrap_or_else(|_| BlkValue::Raw(raw.to_owned())),
        BlkValueType::Real => raw
            .parse::<f64>()
            .map(BlkValue::Real)
            .unwrap_or_else(|_| BlkValue::Raw(raw.to_owned())),
        BlkValueType::Point2 => parse_f64_array::<2>(raw)
            .map(BlkValue::Point2)
            .unwrap_or_else(|| BlkValue::Raw(raw.to_owned())),
        BlkValueType::Point3 => parse_f64_array::<3>(raw)
            .map(BlkValue::Point3)
            .unwrap_or_else(|| BlkValue::Raw(raw.to_owned())),
        BlkValueType::Point4 => parse_f64_array::<4>(raw)
            .map(BlkValue::Point4)
            .unwrap_or_else(|| BlkValue::Raw(raw.to_owned())),
        BlkValueType::IntPoint2 => parse_i64_array::<2>(raw)
            .map(BlkValue::IntPoint2)
            .unwrap_or_else(|| BlkValue::Raw(raw.to_owned())),
        BlkValueType::IntPoint3 => parse_i64_array::<3>(raw)
            .map(BlkValue::IntPoint3)
            .unwrap_or_else(|| BlkValue::Raw(raw.to_owned())),
        BlkValueType::IntPoint4 => parse_i64_array::<4>(raw)
            .map(BlkValue::IntPoint4)
            .unwrap_or_else(|| BlkValue::Raw(raw.to_owned())),
        BlkValueType::Color => parse_color(raw)
            .map(BlkValue::Color)
            .unwrap_or_else(|| BlkValue::Raw(raw.to_owned())),
        BlkValueType::Matrix | BlkValueType::Unknown(_) => BlkValue::Raw(raw.to_owned()),
    }
}

fn parse_f64_array<const N: usize>(raw: &str) -> Option<[f64; N]> {
    let mut out = [0.0; N];
    let mut count = 0usize;
    for part in raw.split(',') {
        if count >= N {
            return None;
        }
        out[count] = part.trim().parse::<f64>().ok()?;
        count += 1;
    }
    if count == N { Some(out) } else { None }
}

fn parse_i64_array<const N: usize>(raw: &str) -> Option<[i64; N]> {
    let mut out = [0; N];
    let mut count = 0usize;
    for part in raw.split(',') {
        if count >= N {
            return None;
        }
        out[count] = part.trim().parse::<i64>().ok()?;
        count += 1;
    }
    if count == N { Some(out) } else { None }
}

fn parse_color(raw: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut count = 0usize;
    for part in raw.split(',') {
        if count >= 4 {
            return None;
        }
        let val = part.trim().parse::<i64>().ok()?;
        out[count] = val.clamp(0, 255) as u8;
        count += 1;
    }
    if count == 4 { Some(out) } else { None }
}
