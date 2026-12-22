//! Pure-Rust read-only decoder for War Thunder / Dagor Engine binary `.blk` formats.
//!
//! Supported formats:
//! - Dagor Fat binary BLK (`0x01` uncompressed, `0x02` Zstd-framed raw/RLE blocks)
//! - Dagor Slim binary BLK (`0x03` uncompressed, `0x04` Zstd-framed raw/RLE blocks)
//! - Dagor legacy BBF3 (`\x00BBF` version 3)
//! - Raw Zstandard frame (`0x28 0xB5 0x2F 0xFD`, raw/RLE blocks) wrapping binary or text `.blk`
//!
//! Unsupported compressed variants (e.g. FSE/Huffman-compressed Zstd blocks, dictionary-compressed
//! Slim `0x05`, or legacy `\x00BBz` zlib streams) gracefully return [`BlkError::BinaryFile`].

use encoding_rs::GB18030;

use crate::ast::{BlkBlock, BlkDocument, BlkItem, BlkProperty, BlkValue, BlkValueType, Span};
use crate::encoding::{BinaryBlkFormat, detect_binary_blk};
use crate::error::BlkError;
use crate::parser::parse_blk;

const MAGIC_BBF: &[u8] = b"\x00BBF";
const MAGIC_BBZ: &[u8] = b"\x00BBz";
const MAGIC_ZSTD: &[u8] = b"\x28\xB5\x2F\xFD";

const MAX_BINARY_DEPTH: usize = 64;
const MAX_ITEMS_LIMIT: usize = 500_000;
const MAX_ZSTD_UNCOMPRESSED_SIZE: usize = 32 * 1024 * 1024;

// Dagor DataBlock parameter type IDs (1..=13).
const TYPE_STRING: u8 = 1;
const TYPE_INT: u8 = 2;
const TYPE_REAL: u8 = 3;
const TYPE_POINT2: u8 = 4;
const TYPE_POINT3: u8 = 5;
const TYPE_POINT4: u8 = 6;
const TYPE_IPOINT2: u8 = 7;
const TYPE_IPOINT3: u8 = 8;
const TYPE_BOOL: u8 = 9;
const TYPE_E3DCOLOR: u8 = 10;
const TYPE_MATRIX: u8 = 11;
const TYPE_INT64: u8 = 12;
const TYPE_IPOINT4: u8 = 13;

/// Decodes a binary War Thunder `.blk` buffer into a [`BlkDocument`].
///
/// All AST byte spans in the resulting document are set to `Span::new(0, 0)` since binary `.blk`
/// files have no original text offsets. Returns [`BlkError::BinaryFile`] if the format is
/// unsupported or the binary payload is malformed/truncated.
pub fn decode_binary_blk(bytes: &[u8]) -> Result<BlkDocument, BlkError> {
    decode_binary_blk_with_namemap(bytes, None)
}

/// Decodes a binary War Thunder `.blk` buffer into a [`BlkDocument`], optionally using an external
/// shared NameMap (needed for Slim binary `.blk` files extracted from VROMFS archives).
pub fn decode_binary_blk_with_namemap(
    bytes: &[u8],
    external_names: Option<&[String]>,
) -> Result<BlkDocument, BlkError> {
    decode_binary_blk_inner(bytes, external_names, 0)
}

fn decode_binary_blk_inner(
    bytes: &[u8],
    external_names: Option<&[String]>,
    wrapper_depth: usize,
) -> Result<BlkDocument, BlkError> {
    if wrapper_depth > 4 || bytes.is_empty() {
        return Err(BlkError::BinaryFile {
            format: detect_binary_blk(bytes).unwrap_or(BinaryBlkFormat::ControlBytes),
        });
    }

    if bytes.starts_with(MAGIC_BBF) {
        return decode_bbf3(bytes).map_err(|_| BlkError::BinaryFile {
            format: BinaryBlkFormat::Bbf,
        });
    }

    if bytes.starts_with(MAGIC_BBZ) {
        // Legacy compressed BBz; if the payload happens to be a raw Zstd frame, attempt unwrap.
        if bytes.len() > 4 && bytes[4..].starts_with(MAGIC_ZSTD) {
            let unwrapped =
                unwrap_zstd_raw_frame(&bytes[4..]).map_err(|_| BlkError::BinaryFile {
                    format: BinaryBlkFormat::Bbz,
                })?;
            return decode_unwrapped_payload(&unwrapped, external_names, wrapper_depth + 1)
                .map_err(|_| BlkError::BinaryFile {
                    format: BinaryBlkFormat::Bbz,
                });
        }
        return Err(BlkError::BinaryFile {
            format: BinaryBlkFormat::Bbz,
        });
    }

    if bytes.starts_with(MAGIC_ZSTD) {
        let unwrapped = unwrap_zstd_raw_frame(bytes).map_err(|_| BlkError::BinaryFile {
            format: BinaryBlkFormat::Zstd,
        })?;
        return decode_unwrapped_payload(&unwrapped, external_names, wrapper_depth + 1).map_err(
            |_| BlkError::BinaryFile {
                format: BinaryBlkFormat::Zstd,
            },
        );
    }

    match bytes[0] {
        // Dagor Fat uncompressed
        0x01 => {
            decode_modern_blk(&bytes[1..], true, external_names).map_err(|_| BlkError::BinaryFile {
                format: BinaryBlkFormat::Fat,
            })
        }
        // Dagor Fat Zstd-framed
        0x02 => {
            let unwrapped =
                unwrap_zstd_raw_frame(&bytes[1..]).map_err(|_| BlkError::BinaryFile {
                    format: BinaryBlkFormat::Fat,
                })?;
            decode_modern_blk(&unwrapped, true, external_names).map_err(|_| BlkError::BinaryFile {
                format: BinaryBlkFormat::Fat,
            })
        }
        // Dagor Slim uncompressed
        0x03 => decode_modern_blk(&bytes[1..], false, external_names).map_err(|_| {
            BlkError::BinaryFile {
                format: BinaryBlkFormat::Slim,
            }
        }),
        // Dagor Slim Zstd-framed
        0x04 => {
            let unwrapped =
                unwrap_zstd_raw_frame(&bytes[1..]).map_err(|_| BlkError::BinaryFile {
                    format: BinaryBlkFormat::Slim,
                })?;
            decode_modern_blk(&unwrapped, false, external_names).map_err(|_| BlkError::BinaryFile {
                format: BinaryBlkFormat::Slim,
            })
        }
        // Dagor Slim Zstd with external dictionary (unsupported without dict + FSE decoder)
        0x05 => Err(BlkError::BinaryFile {
            format: BinaryBlkFormat::Slim,
        }),
        _ => Err(BlkError::BinaryFile {
            format: detect_binary_blk(bytes).unwrap_or(BinaryBlkFormat::ControlBytes),
        }),
    }
}

fn decode_unwrapped_payload(
    payload: &[u8],
    external_names: Option<&[String]>,
    wrapper_depth: usize,
) -> Result<BlkDocument, BlkError> {
    if detect_binary_blk(payload).is_some() {
        decode_binary_blk_inner(payload, external_names, wrapper_depth)
    } else if let Ok(text) = std::str::from_utf8(payload) {
        parse_blk(text)
    } else {
        let (decoded, _) = GB18030.decode_without_bom_handling(payload);
        parse_blk(&decoded)
    }
}

/// Cursor helper over a byte slice with strict bounds checking.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_u8(&mut self) -> Result<u8, ()> {
        let b = *self.data.get(self.pos).ok_or(())?;
        self.pos += 1;
        Ok(b)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], ()> {
        let end = self.pos.checked_add(len).ok_or(())?;
        if end > self.data.len() {
            return Err(());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u16_le(&mut self) -> Result<u16, ()> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32_le(&mut self) -> Result<u32, ()> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_uleb128(&mut self) -> Result<u32, ()> {
        let mut result: u32 = 0;
        let mut shift: u32 = 0;
        for _ in 0..5 {
            let byte = self.read_u8()?;
            let low = u32::from(byte & 0x7F);
            if shift == 28 && (low > 0x0F) {
                return Err(());
            }
            result |= low << shift;
            if (byte & 0x80) == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(())
    }
}

/// Minimal pure-Rust RFC 8878 Zstd frame decoder supporting Raw (type 0) and RLE (type 1) blocks.
///
/// Compressed blocks (type 2) or frames requiring an external dictionary return `Err(())` so
/// callers fall back cleanly to `BlkError::BinaryFile`.
fn unwrap_zstd_raw_frame(bytes: &[u8]) -> Result<Vec<u8>, ()> {
    let mut cur = Cursor::new(bytes);
    let magic = cur.read_bytes(4)?;
    if magic != MAGIC_ZSTD {
        return Err(());
    }

    let fhd = cur.read_u8()?;
    let fcs_flag = (fhd >> 6) & 0x03;
    let single_segment = (fhd & 0x20) != 0;
    let unused_bit = (fhd & 0x10) != 0;
    let reserved_bit = (fhd & 0x08) != 0;
    let checksum_flag = (fhd & 0x04) != 0;
    let dict_id_flag = fhd & 0x03;

    if unused_bit || reserved_bit || dict_id_flag != 0 {
        return Err(());
    }

    if !single_segment {
        let _window_desc = cur.read_u8()?;
    }

    let fcs_len = match (fcs_flag, single_segment) {
        (0, false) => 0,
        (0, true) => 1,
        (1, _) => 2,
        (2, _) => 4,
        (3, _) => 8,
        _ => return Err(()),
    };
    if fcs_len > 0 {
        let _ = cur.read_bytes(fcs_len)?;
    }

    let mut out = Vec::new();
    loop {
        let hdr_bytes = cur.read_bytes(3)?;
        let hdr = u32::from(hdr_bytes[0])
            | (u32::from(hdr_bytes[1]) << 8)
            | (u32::from(hdr_bytes[2]) << 16);
        let last_block = (hdr & 1) != 0;
        let block_type = (hdr >> 1) & 3;
        let block_size = (hdr >> 3) as usize;

        if out.len().saturating_add(block_size) > MAX_ZSTD_UNCOMPRESSED_SIZE {
            return Err(());
        }

        match block_type {
            // Raw_Block
            0 => {
                let raw = cur.read_bytes(block_size)?;
                out.extend_from_slice(raw);
            }
            // RLE_Block
            1 => {
                let b = cur.read_u8()?;
                out.resize(out.len() + block_size, b);
            }
            // Compressed_Block (2) or Reserved (3)
            _ => return Err(()),
        }

        if last_block {
            break;
        }
    }

    if checksum_flag {
        let _ = cur.read_bytes(4)?;
    }

    Ok(out)
}

/// Decodes Dagor modern binary BLK payload (Fat when `has_embedded_names == true`, Slim otherwise).
fn decode_modern_blk(
    payload: &[u8],
    has_embedded_names: bool,
    external_names: Option<&[String]>,
) -> Result<BlkDocument, ()> {
    let mut cur = Cursor::new(payload);

    let embedded_names: Vec<String> = if has_embedded_names {
        let names_count = cur.read_uleb128()? as usize;
        if names_count > MAX_ITEMS_LIMIT {
            return Err(());
        }
        if names_count == 0 {
            Vec::new()
        } else {
            let names_data_size = cur.read_uleb128()? as usize;
            let names_data = cur.read_bytes(names_data_size)?;
            parse_nul_string_table(names_data, names_count)?
        }
    } else {
        Vec::new()
    };

    let names: &[String] = if has_embedded_names {
        &embedded_names
    } else {
        external_names.unwrap_or(&[])
    };

    let blocks_count = cur.read_uleb128()? as usize;
    let params_count = cur.read_uleb128()? as usize;
    let complex_data_size = cur.read_uleb128()? as usize;

    if blocks_count > MAX_ITEMS_LIMIT
        || params_count > MAX_ITEMS_LIMIT
        || complex_data_size > MAX_ZSTD_UNCOMPRESSED_SIZE
    {
        return Err(());
    }

    let complex_data = cur.read_bytes(complex_data_size)?;

    let mut params = Vec::with_capacity(params_count);
    for _ in 0..params_count {
        let id_and_type = cur.read_u32_le()?;
        let raw_val = cur.read_u32_le()?;
        let name_id = (id_and_type & 0x00FF_FFFF) as usize;
        let param_type = ((id_and_type >> 24) & 0xFF) as u8;
        let key = resolve_name(names, name_id);
        let (value_type, value) = decode_param_value(param_type, raw_val, complex_data, names)?;
        params.push(BlkProperty {
            key,
            key_span: Span::new(0, 0),
            value_type,
            value,
            value_span: Span::new(0, 0),
            span: Span::new(0, 0),
        });
    }

    if blocks_count == 0 {
        // Root-only document with no block descriptors: attach all params at root.
        let items = params.into_iter().map(BlkItem::Property).collect();
        return Ok(BlkDocument { items });
    }

    struct RawBlockDesc {
        name_id: usize,
        param_start: usize,
        param_count: usize,
        first_child: usize,
        child_count: usize,
    }

    let mut block_descs = Vec::with_capacity(blocks_count);
    let mut param_cursor = 0usize;
    for _ in 0..blocks_count {
        let name_id = cur.read_uleb128()? as usize;
        let p_count = cur.read_uleb128()? as usize;
        let b_count = cur.read_uleb128()? as usize;
        let first_child = if b_count > 0 {
            cur.read_uleb128()? as usize
        } else {
            0
        };
        let next_param_cursor = param_cursor.checked_add(p_count).ok_or(())?;
        if next_param_cursor > params.len() {
            return Err(());
        }
        if b_count > 0 {
            let child_end = first_child.checked_add(b_count).ok_or(())?;
            if child_end > blocks_count {
                return Err(());
            }
        }
        block_descs.push(RawBlockDesc {
            name_id,
            param_start: param_cursor,
            param_count: p_count,
            first_child,
            child_count: b_count,
        });
        param_cursor = next_param_cursor;
    }

    fn build_items(
        block_idx: usize,
        descs: &[RawBlockDesc],
        params: &[BlkProperty],
        names: &[String],
        visited: &mut [bool],
        depth: usize,
    ) -> Result<Vec<BlkItem>, ()> {
        if depth > MAX_BINARY_DEPTH || block_idx >= descs.len() || visited[block_idx] {
            return Err(());
        }
        visited[block_idx] = true;
        let desc = &descs[block_idx];
        let mut items = Vec::with_capacity(desc.param_count + desc.child_count);
        for p in &params[desc.param_start..desc.param_start + desc.param_count] {
            items.push(BlkItem::Property(p.clone()));
        }
        for child_offset in 0..desc.child_count {
            let child_idx = desc.first_child + child_offset;
            let child_desc = &descs[child_idx];
            // In Dagor Fat/Slim, block name_id is 1-based (0 = root), so child name index is name_id - 1.
            let child_name = if child_desc.name_id > 0 {
                resolve_name(names, child_desc.name_id - 1)
            } else {
                format!("block_{child_idx}")
            };
            let child_items = build_items(child_idx, descs, params, names, visited, depth + 1)?;
            items.push(BlkItem::Block(BlkBlock {
                name: child_name,
                name_span: Span::new(0, 0),
                open_brace: 0,
                close_brace: 0,
                span: Span::new(0, 0),
                items: child_items,
            }));
        }
        Ok(items)
    }

    let mut visited = vec![false; blocks_count];
    let root_items = build_items(0, &block_descs, &params, names, &mut visited, 0)?;
    Ok(BlkDocument { items: root_items })
}

/// Decodes legacy Dagor BBF3 (`\x00BBF`, version 3) binary `.blk`.
///
/// Layout:
/// - `[0..4]`: `\x00BBF`
/// - `[4..8]`: `version: u32` LE (`version & 0xFFFF == 3`)
/// - `[8..12]`: `names_count: u32` LE
/// - `names_count` entries of `(len: u16 LE, bytes[len])`
/// - Recursive root block:
///   - `param_count: u16 LE`, `block_count: u16 LE`
///   - `param_count` entries:
///     - `id_and_type: u32 LE` (`name_id = low 24 bits`, `param_type = high 8 bits`)
///     - value payload (inline 4 bytes for INT/REAL/BOOL/E3DCOLOR; length-prefixed `u16` string for
///       STRING; 8/12/16/48 bytes for Point/IPoint/Int64/Matrix)
///   - `block_count` child blocks:
///     - `name_id: u32 LE` followed by recursive block payload
fn decode_bbf3(bytes: &[u8]) -> Result<BlkDocument, ()> {
    let mut cur = Cursor::new(bytes);
    let magic = cur.read_bytes(4)?;
    if magic != MAGIC_BBF {
        return Err(());
    }
    let version = cur.read_u32_le()?;
    if (version & 0xFFFF) != 3 {
        return Err(());
    }

    let names_count = cur.read_u32_le()? as usize;
    if names_count > MAX_ITEMS_LIMIT {
        return Err(());
    }
    let mut names = Vec::with_capacity(names_count);
    for _ in 0..names_count {
        let len = cur.read_u16_le()? as usize;
        let raw = cur.read_bytes(len)?;
        names.push(decode_bytes_to_string(raw));
    }

    let items = read_bbf3_block_items(&mut cur, &names, 0)?;
    Ok(BlkDocument { items })
}

fn read_bbf3_block_items(
    cur: &mut Cursor<'_>,
    names: &[String],
    depth: usize,
) -> Result<Vec<BlkItem>, ()> {
    if depth > MAX_BINARY_DEPTH {
        return Err(());
    }
    let param_count = cur.read_u16_le()? as usize;
    let block_count = cur.read_u16_le()? as usize;
    if param_count > MAX_ITEMS_LIMIT || block_count > MAX_ITEMS_LIMIT {
        return Err(());
    }

    let mut items = Vec::with_capacity(param_count + block_count);
    for _ in 0..param_count {
        let id_and_type = cur.read_u32_le()?;
        let name_id = (id_and_type & 0x00FF_FFFF) as usize;
        let param_type = ((id_and_type >> 24) & 0xFF) as u8;
        let key = resolve_name(names, name_id);
        let (value_type, value) = read_bbf3_param_value(cur, param_type)?;
        items.push(BlkItem::Property(BlkProperty {
            key,
            key_span: Span::new(0, 0),
            value_type,
            value,
            value_span: Span::new(0, 0),
            span: Span::new(0, 0),
        }));
    }

    for _ in 0..block_count {
        let name_id = cur.read_u32_le()? as usize;
        let name = resolve_name(names, name_id);
        let children = read_bbf3_block_items(cur, names, depth + 1)?;
        items.push(BlkItem::Block(BlkBlock {
            name,
            name_span: Span::new(0, 0),
            open_brace: 0,
            close_brace: 0,
            span: Span::new(0, 0),
            items: children,
        }));
    }

    Ok(items)
}

fn read_bbf3_param_value(
    cur: &mut Cursor<'_>,
    param_type: u8,
) -> Result<(BlkValueType, BlkValue), ()> {
    match param_type {
        TYPE_STRING => {
            let len = cur.read_u16_le()? as usize;
            let raw = cur.read_bytes(len)?;
            Ok((
                BlkValueType::Text,
                BlkValue::Text(decode_bytes_to_string(raw)),
            ))
        }
        TYPE_INT => {
            let v = cur.read_u32_le()? as i32;
            Ok((BlkValueType::Int, BlkValue::Int(i64::from(v))))
        }
        TYPE_REAL => {
            let v = f32::from_bits(cur.read_u32_le()?);
            Ok((BlkValueType::Real, BlkValue::Real(f64::from(v))))
        }
        TYPE_POINT2 => {
            let x = f32::from_bits(cur.read_u32_le()?);
            let y = f32::from_bits(cur.read_u32_le()?);
            Ok((
                BlkValueType::Point2,
                BlkValue::Point2([f64::from(x), f64::from(y)]),
            ))
        }
        TYPE_POINT3 => {
            let x = f32::from_bits(cur.read_u32_le()?);
            let y = f32::from_bits(cur.read_u32_le()?);
            let z = f32::from_bits(cur.read_u32_le()?);
            Ok((
                BlkValueType::Point3,
                BlkValue::Point3([f64::from(x), f64::from(y), f64::from(z)]),
            ))
        }
        TYPE_POINT4 => {
            let x = f32::from_bits(cur.read_u32_le()?);
            let y = f32::from_bits(cur.read_u32_le()?);
            let z = f32::from_bits(cur.read_u32_le()?);
            let w = f32::from_bits(cur.read_u32_le()?);
            Ok((
                BlkValueType::Point4,
                BlkValue::Point4([f64::from(x), f64::from(y), f64::from(z), f64::from(w)]),
            ))
        }
        TYPE_IPOINT2 => {
            let x = cur.read_u32_le()? as i32;
            let y = cur.read_u32_le()? as i32;
            Ok((
                BlkValueType::IntPoint2,
                BlkValue::IntPoint2([i64::from(x), i64::from(y)]),
            ))
        }
        TYPE_IPOINT3 => {
            let x = cur.read_u32_le()? as i32;
            let y = cur.read_u32_le()? as i32;
            let z = cur.read_u32_le()? as i32;
            Ok((
                BlkValueType::IntPoint3,
                BlkValue::IntPoint3([i64::from(x), i64::from(y), i64::from(z)]),
            ))
        }
        TYPE_BOOL => {
            let v = cur.read_u32_le()?;
            Ok((BlkValueType::Bool, BlkValue::Bool(v != 0)))
        }
        TYPE_E3DCOLOR => {
            let raw = cur.read_u32_le()?;
            Ok((BlkValueType::Color, BlkValue::Color(e3dcolor_to_rgba(raw))))
        }
        TYPE_MATRIX => {
            let mut vals = [0.0f32; 12];
            for slot in &mut vals {
                *slot = f32::from_bits(cur.read_u32_le()?);
            }
            Ok((BlkValueType::Matrix, BlkValue::Raw(format_matrix(&vals))))
        }
        TYPE_INT64 => {
            let b = cur.read_bytes(8)?;
            let v = i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            Ok((BlkValueType::Int64, BlkValue::Int(v)))
        }
        TYPE_IPOINT4 => {
            let x = cur.read_u32_le()? as i32;
            let y = cur.read_u32_le()? as i32;
            let z = cur.read_u32_le()? as i32;
            let w = cur.read_u32_le()? as i32;
            Ok((
                BlkValueType::IntPoint4,
                BlkValue::IntPoint4([i64::from(x), i64::from(y), i64::from(z), i64::from(w)]),
            ))
        }
        _ => Err(()),
    }
}

fn decode_param_value(
    param_type: u8,
    raw_val: u32,
    complex_data: &[u8],
    names: &[String],
) -> Result<(BlkValueType, BlkValue), ()> {
    match param_type {
        TYPE_STRING => {
            if (raw_val & 0x8000_0000) != 0 {
                let idx = (raw_val & 0x7FFF_FFFF) as usize;
                Ok((BlkValueType::Text, BlkValue::Text(resolve_name(names, idx))))
            } else {
                let offset = raw_val as usize;
                let s = read_cstr(complex_data, offset)?;
                Ok((BlkValueType::Text, BlkValue::Text(s)))
            }
        }
        TYPE_INT => Ok((BlkValueType::Int, BlkValue::Int(i64::from(raw_val as i32)))),
        TYPE_REAL => Ok((
            BlkValueType::Real,
            BlkValue::Real(f64::from(f32::from_bits(raw_val))),
        )),
        TYPE_BOOL => Ok((BlkValueType::Bool, BlkValue::Bool(raw_val != 0))),
        TYPE_E3DCOLOR => Ok((
            BlkValueType::Color,
            BlkValue::Color(e3dcolor_to_rgba(raw_val)),
        )),
        TYPE_POINT2 => {
            let vals = read_f32_slice::<2>(complex_data, raw_val as usize)?;
            Ok((
                BlkValueType::Point2,
                BlkValue::Point2([f64::from(vals[0]), f64::from(vals[1])]),
            ))
        }
        TYPE_POINT3 => {
            let vals = read_f32_slice::<3>(complex_data, raw_val as usize)?;
            Ok((
                BlkValueType::Point3,
                BlkValue::Point3([f64::from(vals[0]), f64::from(vals[1]), f64::from(vals[2])]),
            ))
        }
        TYPE_POINT4 => {
            let vals = read_f32_slice::<4>(complex_data, raw_val as usize)?;
            Ok((
                BlkValueType::Point4,
                BlkValue::Point4([
                    f64::from(vals[0]),
                    f64::from(vals[1]),
                    f64::from(vals[2]),
                    f64::from(vals[3]),
                ]),
            ))
        }
        TYPE_IPOINT2 => {
            let vals = read_i32_slice::<2>(complex_data, raw_val as usize)?;
            Ok((
                BlkValueType::IntPoint2,
                BlkValue::IntPoint2([i64::from(vals[0]), i64::from(vals[1])]),
            ))
        }
        TYPE_IPOINT3 => {
            let vals = read_i32_slice::<3>(complex_data, raw_val as usize)?;
            Ok((
                BlkValueType::IntPoint3,
                BlkValue::IntPoint3([i64::from(vals[0]), i64::from(vals[1]), i64::from(vals[2])]),
            ))
        }
        TYPE_MATRIX => {
            let vals = read_f32_slice::<12>(complex_data, raw_val as usize)?;
            Ok((BlkValueType::Matrix, BlkValue::Raw(format_matrix(&vals))))
        }
        TYPE_INT64 => {
            let offset = raw_val as usize;
            let end = offset.checked_add(8).ok_or(())?;
            let b = complex_data.get(offset..end).ok_or(())?;
            let v = i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            Ok((BlkValueType::Int64, BlkValue::Int(v)))
        }
        TYPE_IPOINT4 => {
            let vals = read_i32_slice::<4>(complex_data, raw_val as usize)?;
            Ok((
                BlkValueType::IntPoint4,
                BlkValue::IntPoint4([
                    i64::from(vals[0]),
                    i64::from(vals[1]),
                    i64::from(vals[2]),
                    i64::from(vals[3]),
                ]),
            ))
        }
        _ => Err(()),
    }
}

fn parse_nul_string_table(data: &[u8], expected_count: usize) -> Result<Vec<String>, ()> {
    let mut names = Vec::with_capacity(expected_count);
    let mut start = 0usize;
    while names.len() < expected_count && start <= data.len() {
        let Some(rel_nul) = data[start..].iter().position(|&b| b == 0) else {
            // Allow final string without trailing NUL if it fills the buffer cleanly.
            if start < data.len() && names.len() + 1 == expected_count {
                names.push(decode_bytes_to_string(&data[start..]));
                break;
            }
            return Err(());
        };
        names.push(decode_bytes_to_string(&data[start..start + rel_nul]));
        start += rel_nul + 1;
    }
    if names.len() == expected_count {
        Ok(names)
    } else {
        Err(())
    }
}

fn read_cstr(data: &[u8], offset: usize) -> Result<String, ()> {
    if offset >= data.len() {
        return Err(());
    }
    let slice = &data[offset..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Ok(decode_bytes_to_string(&slice[..end]))
}

fn read_f32_slice<const N: usize>(data: &[u8], offset: usize) -> Result<[f32; N], ()> {
    let byte_len = N.checked_mul(4).ok_or(())?;
    let end = offset.checked_add(byte_len).ok_or(())?;
    let slice = data.get(offset..end).ok_or(())?;
    let mut out = [0.0f32; N];
    for (i, &chunk) in slice.as_chunks::<4>().0.iter().enumerate() {
        out[i] = f32::from_le_bytes(chunk);
    }
    Ok(out)
}

fn read_i32_slice<const N: usize>(data: &[u8], offset: usize) -> Result<[i32; N], ()> {
    let byte_len = N.checked_mul(4).ok_or(())?;
    let end = offset.checked_add(byte_len).ok_or(())?;
    let slice = data.get(offset..end).ok_or(())?;
    let mut out = [0i32; N];
    for (i, &chunk) in slice.as_chunks::<4>().0.iter().enumerate() {
        out[i] = i32::from_le_bytes(chunk);
    }
    Ok(out)
}

fn resolve_name(names: &[String], id: usize) -> String {
    names
        .get(id)
        .cloned()
        .unwrap_or_else(|| format!("name_{id}"))
}

fn decode_bytes_to_string(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_owned()
    } else {
        let (decoded, _) = GB18030.decode_without_bom_handling(bytes);
        decoded.into_owned()
    }
}

/// Converts Dagor `E3DCOLOR` (little-endian BGRA) into `[r, g, b, a]`.
fn e3dcolor_to_rgba(raw: u32) -> [u8; 4] {
    let [b, g, r, a] = raw.to_le_bytes();
    [r, g, b, a]
}

fn format_matrix(m: &[f32; 12]) -> String {
    format!(
        "[[{}, {}, {}] [{}, {}, {}] [{}, {}, {}] [{}, {}, {}]]",
        m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8], m[9], m[10], m[11]
    )
}
