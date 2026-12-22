use encoding_rs::GB18030;
use serde::{Deserialize, Serialize};

use crate::error::BlkError;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";
const MAGIC_BBF: &[u8] = b"\x00BBF";
const MAGIC_BBZ: &[u8] = b"\x00BBz";
const MAGIC_ZSTD: &[u8] = b"\x28\xB5\x2F\xFD";

/// Character encoding detected when decoding a `.blk` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextEncoding {
    /// Plain UTF-8 without BOM.
    Utf8,
    /// UTF-8 with leading BOM (`0xEF 0xBB 0xBF`).
    Utf8Bom,
    /// GB18030 fallback (commonly encountered in Chinese community sights).
    Gb18030,
    /// Decoded directly from a binary `.blk` container.
    Binary(BinaryBlkFormat),
}

/// Binary `.blk` format signature or binary heuristic match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BinaryBlkFormat {
    /// Compiled uncompressed Dagor binary BLK (`\x00BBF`).
    Bbf,
    /// Compiled compressed Dagor binary BLK (`\x00BBz`).
    Bbz,
    /// Dagor modern Fat binary BLK (`0x01` raw or `0x02` zstd-framed).
    Fat,
    /// Dagor modern Slim binary BLK (`0x03` raw, `0x04` zstd-framed, or `0x05` zstd+dict).
    Slim,
    /// Raw Zstandard-framed binary BLK (`0x28 0xB5 0x2F 0xFD`).
    Zstd,
    /// Contains raw NUL (`0x00`) bytes.
    NulBytes,
    /// High ratio (> 2%) of non-whitespace ASCII control bytes.
    ControlBytes,
}

/// Result of decoding raw `.blk` bytes into UTF-8 text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedBlkText {
    /// Decoded text with any leading UTF-8 BOM stripped.
    pub text: String,
    /// Encoding used to decode the bytes.
    pub encoding: TextEncoding,
}

/// Detects whether raw bytes belong to a binary `.blk` file rather than text `.blk`.
#[must_use]
pub fn detect_binary_blk(bytes: &[u8]) -> Option<BinaryBlkFormat> {
    if bytes.starts_with(MAGIC_BBF) {
        return Some(BinaryBlkFormat::Bbf);
    }
    if bytes.starts_with(MAGIC_BBZ) {
        return Some(BinaryBlkFormat::Bbz);
    }
    if bytes.starts_with(MAGIC_ZSTD) {
        return Some(BinaryBlkFormat::Zstd);
    }
    if let Some(&first) = bytes.first() {
        if first == 0x02 && bytes.len() >= 5 && &bytes[1..5] == MAGIC_ZSTD {
            return Some(BinaryBlkFormat::Fat);
        }
        if matches!(first, 0x04 | 0x05) && bytes.len() >= 5 && &bytes[1..5] == MAGIC_ZSTD {
            return Some(BinaryBlkFormat::Slim);
        }
        if first == 0x01 && bytes.len() >= 2 {
            return Some(BinaryBlkFormat::Fat);
        }
        if first == 0x03 && bytes.len() >= 2 {
            return Some(BinaryBlkFormat::Slim);
        }
    }
    if bytes.contains(&0) {
        return Some(BinaryBlkFormat::NulBytes);
    }
    if !bytes.is_empty() {
        let control_count = bytes
            .iter()
            .filter(|&&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))
            .count();
        if control_count * 50 > bytes.len() {
            return Some(BinaryBlkFormat::ControlBytes);
        }
    }
    None
}

/// Returns `true` if the bytes appear to be a binary `.blk` file.
#[must_use]
pub fn is_binary_blk(bytes: &[u8]) -> bool {
    detect_binary_blk(bytes).is_some()
}

/// Decodes raw `.blk` bytes as UTF-8, UTF-8 with BOM, or GB18030 fallback.
///
/// Rejects binary `.blk` files (`\x00BBF`, `\x00BBz`, NUL bytes, or binary control ratios).
pub fn decode_blk_bytes(bytes: &[u8]) -> Result<DecodedBlkText, BlkError> {
    if let Some(format) = detect_binary_blk(bytes) {
        return Err(BlkError::BinaryFile { format });
    }

    if let Some(rest) = bytes.strip_prefix(UTF8_BOM)
        && let Ok(text) = std::str::from_utf8(rest)
    {
        return Ok(DecodedBlkText {
            text: text.to_owned(),
            encoding: TextEncoding::Utf8Bom,
        });
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(DecodedBlkText {
            text: text.to_owned(),
            encoding: TextEncoding::Utf8,
        });
    }

    if let Some(decoded) = GB18030.decode_without_bom_handling_and_without_replacement(bytes) {
        return Ok(DecodedBlkText {
            text: decoded.into_owned(),
            encoding: TextEncoding::Gb18030,
        });
    }

    // Community .blk files occasionally contain mixed legacy bytes inside comments.
    // If strict GB18030 replacement check failed, decode lossily with GB18030 so callers
    // still get usable text unless the input was already flagged as binary above.
    let (decoded, _had_errors) = GB18030.decode_without_bom_handling(bytes);
    if decoded.is_empty() && !bytes.is_empty() {
        return Err(BlkError::DecodeFailed(
            "unable to decode bytes as UTF-8 or GB18030".to_owned(),
        ));
    }
    Ok(DecodedBlkText {
        text: decoded.into_owned(),
        encoding: TextEncoding::Gb18030,
    })
}
