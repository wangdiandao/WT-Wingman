use thiserror::Error;

use crate::encoding::BinaryBlkFormat;

/// Errors produced when decoding, parsing, or patching War Thunder `.blk` files.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BlkError {
    /// Input bytes represent a binary (compiled) `.blk` rather than text `.blk`.
    #[error("binary .blk file detected ({format:?})")]
    BinaryFile {
        /// Detected binary `.blk` format or heuristic.
        format: BinaryBlkFormat,
    },

    /// Input bytes could not be decoded as UTF-8 or GB18030 text.
    #[error("failed to decode .blk text: {0}")]
    DecodeFailed(String),

    /// Syntax error encountered while parsing text `.blk`.
    #[error("parse error at line {line}, column {column}: {message}")]
    ParseError {
        /// 1-based line number.
        line: usize,
        /// 1-based column number.
        column: usize,
        /// Human-readable description of the syntax error.
        message: String,
    },

    /// Invalid patch target (for example, an empty block or key name).
    #[error("invalid patch target: {0}")]
    InvalidPatchTarget(String),
}
