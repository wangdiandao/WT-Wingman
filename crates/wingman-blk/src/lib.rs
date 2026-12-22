//! Pure Rust War Thunder `.blk` parser, lossless patcher, semantic classifier, and sight geometry
//! extractor.
//!
//! This crate has zero OS, network, or UI dependencies so it can be embedded in headless services,
//! CLI utilities, and UI previewers alike.

pub mod ast;
pub mod binary;
pub mod classifier;
pub mod encoding;
pub mod error;
pub mod parser;
pub mod patcher;
pub mod sight;

pub use ast::{BlkBlock, BlkDocument, BlkItem, BlkProperty, BlkValue, BlkValueType, Span};
pub use binary::{decode_binary_blk, decode_binary_blk_with_namemap};
pub use classifier::{
    BlkKind, HangarBlkInfo, LocalizationBlkInfo, MissionBlkInfo, SightBlkInfo, SkinBlkInfo,
    SkinTextureReplacement, classify_blk_bytes, classify_blk_document,
    extract_vehicle_id_from_skin_filename,
};
pub use encoding::{
    BinaryBlkFormat, DecodedBlkText, TextEncoding, decode_blk_bytes, detect_binary_blk,
    is_binary_blk,
};
pub use error::BlkError;
pub use parser::{parse_blk, parse_blk_bytes};
pub use patcher::{
    ConfigSwitches, HangarParamPatch, STANDARD_GROUND_MATCH_EXP_CLASSES, SightParamPatch,
    ensure_sight_match_exp_class, patch_block_bool, patch_config_blk,
    patch_debug_test_localization, patch_hangar_blk, patch_hangar_params,
    patch_localization_blk_tables, patch_mission_player_unit, patch_root_bool, patch_root_color,
    patch_root_f32, patch_root_string, patch_sight_params, patch_skin_texture_targets,
    patch_sound_enable_mod, read_config_switches, read_root_string, remove_root_key,
};
pub use sight::{
    SightBallisticBullet, SightCircle, SightColor, SightDistanceMark, SightGeometry,
    SightHorRangeMark, SightLine, SightQuad, SightRangefinderConfig, SightText,
    parse_sight_geometry, parse_sight_geometry_from_bytes,
};
