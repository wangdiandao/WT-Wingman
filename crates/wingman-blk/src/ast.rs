use serde::{Deserialize, Serialize};

/// Half-open byte span `[start, end)` into the original `.blk` text source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Span {
    /// Inclusive start byte offset.
    pub start: usize,
    /// Exclusive end byte offset.
    pub end: usize,
}

impl Span {
    /// Creates a new byte span.
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Slices the corresponding substring from `source`.
    #[must_use]
    pub fn slice<'a>(&self, source: &'a str) -> &'a str {
        source.get(self.start..self.end).unwrap_or("")
    }
}

/// Type tag on a War Thunder `.blk` property (`key:<type> = value`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlkValueType {
    /// String (`t`).
    Text,
    /// Boolean (`b`).
    Bool,
    /// 32-bit integer (`i`).
    Int,
    /// 64-bit integer (`i64`).
    Int64,
    /// Floating-point number (`r`, or community `f`).
    Real,
    /// 2D floating-point point/vector (`p2`).
    Point2,
    /// 3D floating-point point/vector (`p3`).
    Point3,
    /// 4D floating-point point/vector (`p4`).
    Point4,
    /// 2D integer point/vector (`ip2`).
    IntPoint2,
    /// 3D integer point/vector (`ip3`).
    IntPoint3,
    /// 4D integer point/vector (`ip4`).
    IntPoint4,
    /// RGBA color (`c`).
    Color,
    /// 3x4 transformation matrix (`m`).
    Matrix,
    /// Any other type tag preserved verbatim.
    Unknown(String),
}

impl BlkValueType {
    /// Parses a `.blk` type tag string.
    #[must_use]
    pub fn from_tag(tag: &str) -> Self {
        match tag.trim().to_ascii_lowercase().as_str() {
            "t" => Self::Text,
            "b" => Self::Bool,
            "i" => Self::Int,
            "i64" => Self::Int64,
            "r" | "f" => Self::Real,
            "p2" => Self::Point2,
            "p3" => Self::Point3,
            "p4" => Self::Point4,
            "ip2" => Self::IntPoint2,
            "ip3" => Self::IntPoint3,
            "ip4" => Self::IntPoint4,
            "c" => Self::Color,
            "m" => Self::Matrix,
            other => Self::Unknown(other.to_owned()),
        }
    }
}

/// Parsed typed value of a `.blk` property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BlkValue {
    /// Unescaped string value.
    Text(String),
    /// Boolean value (`yes`/`no`, `true`/`false`, `1`/`0`).
    Bool(bool),
    /// Integer value (`i` or `i64`).
    Int(i64),
    /// Floating-point value (`r`/`f`).
    Real(f64),
    /// 2-component float tuple (`p2`).
    Point2([f64; 2]),
    /// 3-component float tuple (`p3`).
    Point3([f64; 3]),
    /// 4-component float tuple (`p4`).
    Point4([f64; 4]),
    /// 2-component integer tuple (`ip2`).
    IntPoint2([i64; 2]),
    /// 3-component integer tuple (`ip3`).
    IntPoint3([i64; 3]),
    /// 4-component integer tuple (`ip4`).
    IntPoint4([i64; 4]),
    /// 4-channel RGBA color (`c`).
    Color([u8; 4]),
    /// Raw unparsed text (matrices or malformed values preserved safely).
    Raw(String),
}

impl BlkValue {
    /// Returns string slice if this value is [`BlkValue::Text`].
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns boolean if this value is [`BlkValue::Bool`].
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns integer if this value is [`BlkValue::Int`].
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns float if this value is [`BlkValue::Real`] or [`BlkValue::Int`].
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Real(v) => Some(*v),
            Self::Int(v) => Some(*v as f64),
            _ => None,
        }
    }

    /// Returns 2D point if this value is [`BlkValue::Point2`].
    #[must_use]
    pub fn as_p2(&self) -> Option<[f64; 2]> {
        match self {
            Self::Point2(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns 3D point if this value is [`BlkValue::Point3`].
    #[must_use]
    pub fn as_p3(&self) -> Option<[f64; 3]> {
        match self {
            Self::Point3(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns 4D point if this value is [`BlkValue::Point4`].
    #[must_use]
    pub fn as_p4(&self) -> Option<[f64; 4]> {
        match self {
            Self::Point4(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns RGBA color if this value is [`BlkValue::Color`].
    #[must_use]
    pub fn as_color(&self) -> Option<[u8; 4]> {
        match self {
            Self::Color(v) => Some(*v),
            _ => None,
        }
    }
}

/// A single typed key-value property in a `.blk` document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlkProperty {
    /// Property key name.
    pub key: String,
    /// Byte span of the key token.
    pub key_span: Span,
    /// Declared type tag.
    pub value_type: BlkValueType,
    /// Parsed value.
    pub value: BlkValue,
    /// Byte span of the raw value expression (after `=`, trimmed of whitespace/comments).
    pub value_span: Span,
    /// Full byte span from key start through value end.
    pub span: Span,
}

/// A named `{ ... }` block in a `.blk` document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlkBlock {
    /// Block name.
    pub name: String,
    /// Byte span of the block name token.
    pub name_span: Span,
    /// Byte offset of the opening `{`.
    pub open_brace: usize,
    /// Byte offset of the closing `}`.
    pub close_brace: usize,
    /// Full byte span from block name start through closing `}` (exclusive end).
    pub span: Span,
    /// Child items in source order.
    pub items: Vec<BlkItem>,
}

/// An item inside a `.blk` document or block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BlkItem {
    /// A key-value property.
    Property(BlkProperty),
    /// A nested named block.
    Block(BlkBlock),
}

/// Root parsed `.blk` document preserving exact source spans.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BlkDocument {
    /// Top-level items in source order.
    pub items: Vec<BlkItem>,
}

macro_rules! impl_item_lookups {
    ($ty:ty) => {
        impl $ty {
            /// Iterates over direct child properties.
            pub fn properties(&self) -> impl DoubleEndedIterator<Item = &BlkProperty> {
                self.items.iter().filter_map(|item| match item {
                    BlkItem::Property(prop) => Some(prop),
                    BlkItem::Block(_) => None,
                })
            }

            /// Iterates over direct child blocks.
            pub fn blocks(&self) -> impl DoubleEndedIterator<Item = &BlkBlock> {
                self.items.iter().filter_map(|item| match item {
                    BlkItem::Block(block) => Some(block),
                    BlkItem::Property(_) => None,
                })
            }

            /// Returns the first direct property with an exact matching key.
            #[must_use]
            pub fn get_property(&self, key: &str) -> Option<&BlkProperty> {
                self.properties().find(|p| p.key == key)
            }

            /// Returns the last direct property with a case-insensitive matching key.
            ///
            /// War Thunder applies later duplicate definitions in `.blk` files over earlier ones.
            #[must_use]
            pub fn get_property_ci(&self, key: &str) -> Option<&BlkProperty> {
                self.properties()
                    .rev()
                    .find(|p| p.key.eq_ignore_ascii_case(key))
            }

            /// Iterates over all direct properties with a case-insensitive matching key.
            pub fn all_properties_ci<'a>(
                &'a self,
                key: &'a str,
            ) -> impl DoubleEndedIterator<Item = &'a BlkProperty> {
                self.properties()
                    .filter(move |p| p.key.eq_ignore_ascii_case(key))
            }

            /// Returns the first direct block with an exact matching name.
            #[must_use]
            pub fn get_block(&self, name: &str) -> Option<&BlkBlock> {
                self.blocks().find(|b| b.name == name)
            }

            /// Returns the first direct block with a case-insensitive matching name.
            #[must_use]
            pub fn get_block_ci(&self, name: &str) -> Option<&BlkBlock> {
                self.blocks().find(|b| b.name.eq_ignore_ascii_case(name))
            }

            /// Iterates over all direct blocks with a case-insensitive matching name.
            pub fn all_blocks_ci<'a>(
                &'a self,
                name: &'a str,
            ) -> impl DoubleEndedIterator<Item = &'a BlkBlock> {
                self.blocks()
                    .filter(move |b| b.name.eq_ignore_ascii_case(name))
            }
        }
    };
}

impl_item_lookups!(BlkDocument);
impl_item_lookups!(BlkBlock);
