use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, ImageFormat, ImageReader, Limits, RgbaImage};
use serde::{Deserialize, Serialize};
use wingman_config::{ModKind, SkinRecord, atomic_write_raw, validate_relative_path};

use crate::error::ModsError;
use crate::skin::read_dds_header;

/// Maximum accepted raw byte size for an incoming preview image (32 MiB).
pub const MAX_PREVIEW_INPUT_BYTES: usize = 32 * 1024 * 1024;

/// Maximum accepted pixel width or height for an incoming preview image.
pub const MAX_PREVIEW_INPUT_DIM: u32 = 16_384;

/// Maximum pixel allocation budget during image decoding (512 MiB).
const MAX_PREVIEW_DECODE_ALLOC_BYTES: u64 = 512 * 1024 * 1024;

/// Maximum long-edge dimension (in pixels) for stored SideSheet, `4:5` poster card & Lightbox
/// preview images (`1600px` ensures razor-sharp `4:5` cards, `384×480px` 2× HiDPI SideSheets,
/// and Lightbox zoom with a shared GPU texture cache).
pub const MAX_PREVIEW_LONG_EDGE: u32 = 1600;

/// Maximum long-edge dimension (in pixels) for compact list thumbnails (e.g. `44×44px` Audio row
/// covers).
pub const MAX_THUMB_LONG_EDGE: u32 = 640;

/// Maximum bundled preview size read during archive sniffing (16 MiB).
pub const MAX_SNIFF_PREVIEW_BYTES: usize = 16 * 1024 * 1024;

/// Result returned after normalizing and atomically saving a mod's preview image and thumbnail
/// under `<data_root>/previews/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPreview {
    /// Relative path under `<data_root>/previews/` (e.g. `skins/skin-1.webp`).
    pub rel_path: String,
    /// Saved `[width, height]` pixel dimensions of the main preview image.
    pub dimensions: [u32; 2],
}

/// Returns the category subdirectory name used inside `<data_root>/previews/`.
#[must_use]
pub const fn preview_kind_dir(kind: ModKind) -> &'static str {
    match kind {
        ModKind::Skin => "skins",
        ModKind::Sound => "sounds",
        ModKind::Sight => "sights",
        ModKind::Localization => "localization",
        ModKind::Hangar => "hangars",
        ModKind::Mission => "missions",
    }
}

/// Computes the corresponding lightweight thumbnail relative path for a saved preview relative path.
///
/// Example: `"skins/skin-1.webp"` -> `"skins/skin-1.thumb.webp"`.
#[must_use]
pub fn thumb_rel_path(rel_path: &str) -> String {
    let normalized = rel_path.replace('\\', "/");
    let (prefix, file_name) = match normalized.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, normalized.as_str()),
    };

    let thumb_name = if let Some((stem, ext)) = file_name.rsplit_once('.') {
        if stem.ends_with(".thumb") {
            file_name.to_owned()
        } else {
            format!("{stem}.thumb.{ext}")
        }
    } else {
        format!("{file_name}.thumb.webp")
    };

    match prefix {
        Some(dir) if !dir.is_empty() => format!("{dir}/{thumb_name}"),
        _ => thumb_name,
    }
}

/// Decodes, downscales (`max(w, h) <= 1600px`), encodes (WebP with PNG fallback), and atomically
/// saves both the main preview and a `<= 640px` list thumbnail under `previews_dir`.
///
/// Enforces strict byte-size (`32 MiB`) and pixel-dimension (`16384x16384`) caps to prevent OOM.
pub fn save_preview_from_bytes(
    previews_dir: &Path,
    kind: ModKind,
    mod_id: &str,
    raw_bytes: &[u8],
) -> Result<SavedPreview, ModsError> {
    save_preview_from_bytes_with_hint(previews_dir, kind, mod_id, raw_bytes, None)
}

/// Reads an image file from `source_path` (checking file size before loading into memory) and
/// saves its normalized preview and thumbnail under `previews_dir`.
pub fn save_preview_from_path(
    previews_dir: &Path,
    kind: ModKind,
    mod_id: &str,
    source_path: &Path,
) -> Result<SavedPreview, ModsError> {
    let meta = fs::metadata(source_path).map_err(|e| ModsError::io(source_path, e))?;
    if !meta.is_file() {
        return Err(ModsError::NotFound(source_path.display().to_string()));
    }
    if meta.len() == 0 {
        return Err(ModsError::InvalidImport(
            "preview image file is empty".to_owned(),
        ));
    }
    if meta.len() > MAX_PREVIEW_INPUT_BYTES as u64 {
        return Err(ModsError::InvalidImport(format!(
            "preview image exceeds maximum allowed size of {} bytes",
            MAX_PREVIEW_INPUT_BYTES
        )));
    }
    let raw_bytes = fs::read(source_path).map_err(|e| ModsError::io(source_path, e))?;
    let ext_hint = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    save_preview_from_bytes_with_hint(previews_dir, kind, mod_id, &raw_bytes, ext_hint.as_deref())
}

/// Locates the primary diffuse/albedo `.dds` (or `.tga`) texture inside `skin.stored_path` and
/// generates a normalized preview image + thumbnail under `previews_dir`.
///
/// Prefers diffuse (`_c`) textures over normal (`_n`), damage (`_dmg`), or AO maps, and prefers
/// larger resolution textures within the same priority tier.
pub fn generate_skin_dds_preview(
    previews_dir: &Path,
    skin: &SkinRecord,
) -> Result<SavedPreview, ModsError> {
    if !skin.stored_path.is_dir() {
        return Err(ModsError::NotFound(skin.stored_path.display().to_string()));
    }

    let mut files = Vec::new();
    collect_texture_files(&skin.stored_path, &mut files)?;
    if files.is_empty() {
        return Err(ModsError::InvalidImport(
            "no .dds or .tga textures found in skin directory".to_owned(),
        ));
    }

    struct TextureCandidate {
        path: PathBuf,
        priority: u8,
        max_dim: u32,
        byte_size: u64,
        format: String,
    }

    let mut candidates = Vec::with_capacity(files.len());
    for path in files {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let byte_size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if byte_size == 0 || byte_size > MAX_PREVIEW_INPUT_BYTES as u64 {
            continue;
        }
        let (max_dim, format) = if fname.ends_with(".dds") {
            if let Some(info) = read_dds_header(&path, fname.clone()) {
                (info.width.max(info.height), info.format)
            } else {
                (0, "DDS".to_owned())
            }
        } else {
            (0, "TGA".to_owned())
        };
        let priority = classify_skin_texture_priority(&fname);
        candidates.push(TextureCandidate {
            path,
            priority,
            max_dim,
            byte_size,
            format,
        });
    }

    if candidates.is_empty() {
        return Err(ModsError::InvalidImport(
            "skin textures exceed maximum preview size limit".to_owned(),
        ));
    }

    candidates.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| b.max_dim.cmp(&a.max_dim))
            .then_with(|| b.byte_size.cmp(&a.byte_size))
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut last_err: Option<String> = None;
    for cand in &candidates {
        match save_preview_from_path(previews_dir, ModKind::Skin, &skin.id, &cand.path) {
            Ok(saved) => return Ok(saved),
            Err(err) => {
                last_err = Some(format!(
                    "{} ({}): {err}",
                    cand.path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("texture"),
                    cand.format
                ));
            }
        }
    }

    Err(ModsError::InvalidImport(format!(
        "failed to decode any skin texture for preview{}",
        last_err.map(|e| format!(" ({e})")).unwrap_or_default()
    )))
}

/// Safely deletes both the main preview image and its sibling `.thumb` file under `previews_dir`,
/// rejecting any path traversal or absolute paths and ignoring `NotFound` errors.
pub fn remove_preview(previews_dir: &Path, rel_path: &str) {
    let Ok(clean_main) = validate_relative_path(Path::new(rel_path)) else {
        return;
    };
    let main_path = previews_dir.join(&clean_main);
    let _ = fs::remove_file(main_path);

    let thumb_rel = thumb_rel_path(rel_path);
    if let Ok(clean_thumb) = validate_relative_path(Path::new(&thumb_rel)) {
        let thumb_path = previews_dir.join(clean_thumb);
        let _ = fs::remove_file(thumb_path);
    }
}

fn save_preview_from_bytes_with_hint(
    previews_dir: &Path,
    kind: ModKind,
    mod_id: &str,
    raw_bytes: &[u8],
    ext_hint: Option<&str>,
) -> Result<SavedPreview, ModsError> {
    if raw_bytes.is_empty() {
        return Err(ModsError::InvalidImport(
            "preview image data is empty".to_owned(),
        ));
    }
    if raw_bytes.len() > MAX_PREVIEW_INPUT_BYTES {
        return Err(ModsError::InvalidImport(format!(
            "preview image exceeds maximum allowed size of {} bytes",
            MAX_PREVIEW_INPUT_BYTES
        )));
    }

    let safe_stem = sanitize_preview_stem(mod_id)?;
    let decoded = decode_image_with_limits(raw_bytes, ext_hint)?;
    let (w, h) = (decoded.width(), decoded.height());
    if w == 0 || h == 0 || w > MAX_PREVIEW_INPUT_DIM || h > MAX_PREVIEW_INPUT_DIM {
        return Err(ModsError::InvalidImport(format!(
            "preview image dimensions {w}x{h} outside allowed bounds (1..={MAX_PREVIEW_INPUT_DIM})"
        )));
    }

    let main_img = downscale_if_needed(&decoded, MAX_PREVIEW_LONG_EDGE);
    // Single-pass downscale directly from `decoded` (never re-resampling `main_img`) to avoid
    // cumulative softening on compact list thumbnails.
    let thumb_img = downscale_if_needed(&decoded, MAX_THUMB_LONG_EDGE);
    let dimensions = [main_img.width(), main_img.height()];

    let (main_res, thumb_webp_res) = std::thread::scope(|scope| {
        let thumb_handle = scope.spawn(|| encode_webp(&thumb_img));
        let main_res = encode_webp_or_png(&main_img);
        let thumb_webp_res = thumb_handle
            .join()
            .expect("preview thumbnail encoder thread panicked");
        (main_res, thumb_webp_res)
    });
    let (ext, main_encoded) = main_res?;
    let thumb_encoded = if ext == "webp" {
        thumb_webp_res?
    } else {
        encode_png(&thumb_img)?
    };

    let kind_dir = preview_kind_dir(kind);
    let target_dir = previews_dir.join(kind_dir);
    fs::create_dir_all(&target_dir).map_err(|e| ModsError::io(&target_dir, e))?;

    let rel_path = format!("{kind_dir}/{safe_stem}.{ext}");
    let thumb_rel = thumb_rel_path(&rel_path);
    let main_path = previews_dir.join(rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
    let thumb_path = previews_dir.join(thumb_rel.replace('/', std::path::MAIN_SEPARATOR_STR));

    atomic_write_raw(&main_path, &main_encoded)?;
    atomic_write_raw(&thumb_path, &thumb_encoded)?;

    // Clean up any stale alternate extension from previous saves.
    let alt_ext = if ext == "webp" { "png" } else { "webp" };
    let _ = fs::remove_file(target_dir.join(format!("{safe_stem}.{alt_ext}")));
    let _ = fs::remove_file(target_dir.join(format!("{safe_stem}.thumb.{alt_ext}")));

    Ok(SavedPreview {
        rel_path,
        dimensions,
    })
}

fn sanitize_preview_stem(mod_id: &str) -> Result<String, ModsError> {
    let trimmed = mod_id.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return Err(ModsError::InvalidImport(format!(
            "invalid mod_id for preview filename: '{mod_id}'"
        )));
    }
    let stem: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() || stem.chars().all(|c| c == '_') {
        return Err(ModsError::InvalidImport(format!(
            "invalid mod_id for preview filename: '{mod_id}'"
        )));
    }
    Ok(stem)
}

fn decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PREVIEW_INPUT_DIM);
    limits.max_image_height = Some(MAX_PREVIEW_INPUT_DIM);
    limits.max_alloc = Some(MAX_PREVIEW_DECODE_ALLOC_BYTES);
    limits
}

fn decode_image_with_limits(
    raw_bytes: &[u8],
    ext_hint: Option<&str>,
) -> Result<DynamicImage, ModsError> {
    // 1. Explicit DDS path: try `image`'s DXT1/DXT3/DXT5 decoder first, then uncompressed RGBA/BGRA DDS.
    if raw_bytes.len() >= 4 && &raw_bytes[0..4] == b"DDS " {
        let mut reader = ImageReader::with_format(Cursor::new(raw_bytes), ImageFormat::Dds);
        reader.limits(decode_limits());
        if let Ok(img) = reader.decode() {
            return Ok(img);
        }
        if let Ok(img) = decode_uncompressed_dds(raw_bytes) {
            return Ok(img);
        }
        return Err(ModsError::InvalidImport(
            "unsupported or unreadable DDS texture format (only DXT1/DXT3/DXT5/BC1-3 and uncompressed RGBA/RGB DDS are supported)"
                .to_owned(),
        ));
    }

    // 2. Magic-byte format guessing (PNG, JPEG, WebP, BMP, GIF, etc.)
    if let Ok(mut guessed) = ImageReader::new(Cursor::new(raw_bytes)).with_guessed_format()
        && guessed.format().is_some()
    {
        guessed.limits(decode_limits());
        return guessed
            .decode()
            .map_err(|e| ModsError::InvalidImport(format!("failed to decode preview image: {e}")));
    }

    // 3. Extension-hint fallback (essential for TGA, which has no fixed leading magic bytes).
    if let Some(ext) = ext_hint
        && let Some(fmt) = ImageFormat::from_extension(ext)
    {
        let mut reader = ImageReader::with_format(Cursor::new(raw_bytes), fmt);
        reader.limits(decode_limits());
        if let Ok(img) = reader.decode() {
            return Ok(img);
        }
    }

    // 4. Last-resort TGA probe for raw byte slices (when caller had no filename hint).
    if looks_like_tga(raw_bytes) {
        let mut reader = ImageReader::with_format(Cursor::new(raw_bytes), ImageFormat::Tga);
        reader.limits(decode_limits());
        if let Ok(img) = reader.decode() {
            return Ok(img);
        }
    }

    Err(ModsError::InvalidImport(
        "unsupported or corrupt preview image format".to_owned(),
    ))
}

fn looks_like_tga(bytes: &[u8]) -> bool {
    if bytes.len() < 18 {
        return false;
    }
    let color_map_type = bytes[1];
    let image_type = bytes[2];
    let width = u16::from_le_bytes([bytes[12], bytes[13]]) as u32;
    let height = u16::from_le_bytes([bytes[14], bytes[15]]) as u32;
    let pixel_depth = bytes[16];
    color_map_type <= 1
        && matches!(image_type, 1 | 2 | 3 | 9 | 10 | 11)
        && width > 0
        && height > 0
        && width <= MAX_PREVIEW_INPUT_DIM
        && height <= MAX_PREVIEW_INPUT_DIM
        && matches!(pixel_depth, 8 | 15 | 16 | 24 | 32)
}

/// Lightweight decoder for uncompressed RGBA8/BGRA8/RGB24/BGR24 DDS textures (both legacy
/// `DDPF_RGB` and DX10 headers with DXGI RGBA8/BGRA8 formats).
fn decode_uncompressed_dds(bytes: &[u8]) -> Result<DynamicImage, ModsError> {
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return Err(ModsError::InvalidImport("invalid DDS header".to_owned()));
    }
    let header_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if header_size != 124 {
        return Err(ModsError::InvalidImport(
            "invalid DDS header size".to_owned(),
        ));
    }
    let height = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
    let width = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    if width == 0 || height == 0 || width > MAX_PREVIEW_INPUT_DIM || height > MAX_PREVIEW_INPUT_DIM
    {
        return Err(ModsError::InvalidImport(
            "DDS dimensions out of bounds".to_owned(),
        ));
    }
    let pixel_count = (width as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| ModsError::InvalidImport("DDS pixel count overflow".to_owned()))?;
    if pixel_count.saturating_mul(4) > MAX_PREVIEW_DECODE_ALLOC_BYTES {
        return Err(ModsError::InvalidImport(
            "DDS exceeds decode memory budget".to_owned(),
        ));
    }

    let pf_flags = u32::from_le_bytes(bytes[80..84].try_into().unwrap());
    let fourcc = &bytes[84..88];
    let rgb_bit_count = u32::from_le_bytes(bytes[88..92].try_into().unwrap());
    let r_mask = u32::from_le_bytes(bytes[92..96].try_into().unwrap());
    let g_mask = u32::from_le_bytes(bytes[96..100].try_into().unwrap());
    let b_mask = u32::from_le_bytes(bytes[100..104].try_into().unwrap());
    let a_mask = u32::from_le_bytes(bytes[104..108].try_into().unwrap());

    const DDPF_FOURCC: u32 = 0x4;
    const DDPF_RGB: u32 = 0x40;

    // DX10 uncompressed RGBA8 / BGRA8
    if (pf_flags & DDPF_FOURCC) != 0 && fourcc == b"DX10" && bytes.len() >= 148 {
        let dxgi = u32::from_le_bytes(bytes[128..132].try_into().unwrap());
        let data = &bytes[148..];
        let needed = (pixel_count as usize).saturating_mul(4);
        if data.len() < needed {
            return Err(ModsError::InvalidImport(
                "truncated DX10 DDS data".to_owned(),
            ));
        }
        let mut rgba = Vec::with_capacity(needed);
        match dxgi {
            // R8G8B8A8_TYPELESS / UNORM / UNORM_SRGB
            27..=29 => {
                rgba.extend_from_slice(&data[..needed]);
            }
            // B8G8R8A8_UNORM / UNORM_SRGB / TYPELESS
            87 | 90 | 91 => {
                for px in data[..needed].as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                }
            }
            // B8G8R8X8_UNORM / UNORM_SRGB
            88 | 93 => {
                for px in data[..needed].as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                }
            }
            _ => {
                return Err(ModsError::InvalidImport(format!(
                    "unsupported DX10 DDS format {dxgi}"
                )));
            }
        }
        let img = RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| ModsError::InvalidImport("failed to construct RGBA image".to_owned()))?;
        return Ok(DynamicImage::ImageRgba8(img));
    }

    // Legacy uncompressed DDPF_RGB (24-bit or 32-bit)
    if (pf_flags & DDPF_RGB) != 0 && matches!(rgb_bit_count, 24 | 32) {
        let bpp = (rgb_bit_count / 8) as usize;
        let data = &bytes[128..];
        let needed = (pixel_count as usize).saturating_mul(bpp);
        if data.len() < needed {
            return Err(ModsError::InvalidImport(
                "truncated RGB DDS data".to_owned(),
            ));
        }
        let mut rgba = Vec::with_capacity((pixel_count as usize).saturating_mul(4));
        let r_shift = r_mask.trailing_zeros();
        let g_shift = g_mask.trailing_zeros();
        let b_shift = b_mask.trailing_zeros();
        let a_shift = a_mask.trailing_zeros();

        for px in data[..needed].chunks_exact(bpp) {
            let word = if bpp == 4 {
                u32::from_le_bytes([px[0], px[1], px[2], px[3]])
            } else {
                u32::from_le_bytes([px[0], px[1], px[2], 0])
            };
            let r = if r_mask != 0 {
                ((word & r_mask) >> r_shift) as u8
            } else {
                px[0]
            };
            let g = if g_mask != 0 {
                ((word & g_mask) >> g_shift) as u8
            } else {
                px[1]
            };
            let b = if b_mask != 0 {
                ((word & b_mask) >> b_shift) as u8
            } else {
                px[2]
            };
            let a = if bpp == 4 && a_mask != 0 {
                ((word & a_mask) >> a_shift) as u8
            } else {
                255
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
        let img = RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| ModsError::InvalidImport("failed to construct RGBA image".to_owned()))?;
        return Ok(DynamicImage::ImageRgba8(img));
    }

    Err(ModsError::InvalidImport(
        "unsupported uncompressed DDS pixel format".to_owned(),
    ))
}

fn downscale_if_needed(img: &DynamicImage, max_long_edge: u32) -> DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w <= max_long_edge && h <= max_long_edge {
        return img.clone();
    }
    // Use crisp bicubic (`CatmullRom`) for very large (>4K) textures instead of soft linear
    // (`Triangle`), and `Lanczos3` for standard inputs to maximize edge sharpness.
    let filter = if w.max(h) > 4096 {
        FilterType::CatmullRom
    } else {
        FilterType::Lanczos3
    };
    img.resize(max_long_edge, max_long_edge, filter)
}

fn encode_webp_or_png(img: &DynamicImage) -> Result<(&'static str, Vec<u8>), ModsError> {
    if let Ok(bytes) = encode_webp(img) {
        return Ok(("webp", bytes));
    }
    let bytes = encode_png(img)?;
    Ok(("png", bytes))
}

fn encode_webp(img: &DynamicImage) -> Result<Vec<u8>, ModsError> {
    let mut out = Vec::new();
    let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut out);

    if !img.color().has_alpha() {
        if let Some(rgb) = img.as_rgb8() {
            encoder
                .encode(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    ExtendedColorType::Rgb8,
                )
                .map_err(|e| ModsError::InvalidImport(format!("WebP encode failed: {e}")))?;
        } else {
            let rgb = img.to_rgb8();
            encoder
                .encode(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    ExtendedColorType::Rgb8,
                )
                .map_err(|e| ModsError::InvalidImport(format!("WebP encode failed: {e}")))?;
        }
        return Ok(out);
    }

    let rgba_owned;
    let rgba = match img.as_rgba8() {
        Some(buf) => buf,
        None => {
            rgba_owned = img.to_rgba8();
            &rgba_owned
        }
    };
    let is_opaque = rgba.pixels().all(|p| p[3] == 255);
    if is_opaque {
        let mut rgb_raw =
            Vec::with_capacity((rgba.width() as usize) * (rgba.height() as usize) * 3);
        for px in rgba.as_raw().as_chunks::<4>().0 {
            rgb_raw.extend_from_slice(&px[..3]);
        }
        encoder
            .encode(
                &rgb_raw,
                rgba.width(),
                rgba.height(),
                ExtendedColorType::Rgb8,
            )
            .map_err(|e| ModsError::InvalidImport(format!("WebP encode failed: {e}")))?;
    } else {
        encoder
            .encode(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                ExtendedColorType::Rgba8,
            )
            .map_err(|e| ModsError::InvalidImport(format!("WebP encode failed: {e}")))?;
    }
    Ok(out)
}

fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, ModsError> {
    let mut cursor = Cursor::new(Vec::new());
    img.write_to(&mut cursor, ImageFormat::Png)
        .map_err(|e| ModsError::InvalidImport(format!("PNG encode failed: {e}")))?;
    Ok(cursor.into_inner())
}

fn collect_texture_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ModsError> {
    for entry in fs::read_dir(dir).map_err(|e| ModsError::io(dir, e))? {
        let entry = entry.map_err(|e| ModsError::io(dir, e))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| ModsError::io(&path, e))?;
        if ft.is_dir() {
            collect_texture_files(&path, out)?;
        } else if ft.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            if matches!(ext.as_deref(), Some("dds" | "tga")) {
                out.push(path);
            }
        }
    }
    Ok(())
}

/// Priority ranking for skin texture files when picking a primary diffuse/albedo preview texture.
/// Lower value = higher preference.
fn classify_skin_texture_priority(lower_filename: &str) -> u8 {
    let stem = lower_filename
        .strip_suffix(".dds")
        .or_else(|| lower_filename.strip_suffix(".tga"))
        .unwrap_or(lower_filename);

    let is_dmg = stem.ends_with("_dmg")
        || stem.contains("_dmg_")
        || stem.ends_with("_c_dmg")
        || stem.ends_with("_n_dmg");
    let is_normal = stem.ends_with("_n")
        || stem.contains("_normal")
        || stem.ends_with("_nm")
        || stem.ends_with("_bump");
    let is_aux = stem.ends_with("_ao")
        || stem.ends_with("_spec")
        || stem.ends_with("_rough")
        || stem.ends_with("_mask");
    let is_diffuse = stem.ends_with("_c") || stem.ends_with("_a") || stem.contains("_albedo");

    if is_diffuse && !is_dmg && !is_normal && !is_aux {
        0
    } else if !is_dmg && !is_normal && !is_aux {
        1
    } else if is_diffuse && is_dmg {
        2
    } else if is_dmg && !is_normal {
        3
    } else {
        4
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};
    use tempfile::TempDir;

    fn make_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        let mut cursor = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut cursor, ImageFormat::Png)
            .unwrap();
        cursor.into_inner()
    }

    fn make_uncompressed_rgba_dds(width: u32, height: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 128 + (width as usize * height as usize * 4)];
        buf[0..4].copy_from_slice(b"DDS ");
        buf[4..8].copy_from_slice(&124u32.to_le_bytes());
        // DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PIXELFORMAT
        buf[8..12].copy_from_slice(&(0x1u32 | 0x2 | 0x4 | 0x1000).to_le_bytes());
        buf[12..16].copy_from_slice(&height.to_le_bytes());
        buf[16..20].copy_from_slice(&width.to_le_bytes());
        // PixelFormat at offset 76: dwSize = 32, dwFlags = DDPF_RGB | DDPF_ALPHAPIXELS
        buf[76..80].copy_from_slice(&32u32.to_le_bytes());
        buf[80..84].copy_from_slice(&(0x40u32 | 0x1).to_le_bytes());
        buf[88..92].copy_from_slice(&32u32.to_le_bytes());
        buf[92..96].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        buf[96..100].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        buf[100..104].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        buf[104..108].copy_from_slice(&0xFF00_0000u32.to_le_bytes());
        for px in buf[128..].as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[80, 140, 200, 255]);
        }
        buf
    }

    #[test]
    fn save_preview_resizes_writes_thumb_and_removes_cleanly() {
        let dir = TempDir::new().unwrap();
        let previews_dir = dir.path().join("previews");

        // Landscape 2560x1440 -> resized to 1600x900 + thumb 640x360
        let png = make_png_bytes(2560, 1440);
        let saved =
            save_preview_from_bytes(&previews_dir, ModKind::Skin, "skin-j35", &png).unwrap();
        assert_eq!(saved.dimensions, [1600, 900]);
        assert_eq!(saved.rel_path, "skins/skin-j35.webp");

        let main_file = previews_dir.join(&saved.rel_path);
        let thumb_file = previews_dir.join(thumb_rel_path(&saved.rel_path));
        assert!(main_file.is_file());
        assert!(thumb_file.is_file());

        let thumb_img = image::open(&thumb_file).unwrap();
        assert_eq!(thumb_img.width(), 640);
        assert_eq!(thumb_img.height(), 360);

        // Portrait 1000x2000 -> resized to 800x1600 + thumb 320x640
        let portrait_png = make_png_bytes(1000, 2000);
        let saved_portrait =
            save_preview_from_bytes(&previews_dir, ModKind::Skin, "skin-j35", &portrait_png)
                .unwrap();
        assert_eq!(saved_portrait.dimensions, [800, 1600]);
        let thumb_portrait = image::open(&thumb_file).unwrap();
        assert_eq!(thumb_portrait.width(), 320);
        assert_eq!(thumb_portrait.height(), 640);

        // Remove cleans both main and thumb
        remove_preview(&previews_dir, &saved_portrait.rel_path);
        assert!(!main_file.exists());
        assert!(!thumb_file.exists());
    }

    #[test]
    fn generate_skin_dds_preview_prefers_diffuse_over_normal_and_dmg() {
        let dir = TempDir::new().unwrap();
        let skin_dir = dir.path().join("skin-1");
        fs::create_dir_all(&skin_dir).unwrap();
        let previews_dir = dir.path().join("previews");

        fs::write(
            skin_dir.join("body_n.dds"),
            make_uncompressed_rgba_dds(64, 64),
        )
        .unwrap();
        fs::write(
            skin_dir.join("body_c_dmg.dds"),
            make_uncompressed_rgba_dds(64, 64),
        )
        .unwrap();
        fs::write(
            skin_dir.join("body_c.dds"),
            make_uncompressed_rgba_dds(128, 64),
        )
        .unwrap();

        let rec = SkinRecord {
            id: "skin-1".into(),
            display_name: "Test Skin".into(),
            stored_path: skin_dir,
            byte_size: 1024,
            imported_at: 1,
            deploy_folder_name: None,
            vehicle_ids: vec![],
            blk_files: vec![],
            missing_textures: vec![],
            preview_image: None,
            preview_dimensions: None,
            favorite: false,
            tags: vec![],
            source_url: None,
            dds_summary: None,
        };

        let saved = generate_skin_dds_preview(&previews_dir, &rec).unwrap();
        assert_eq!(saved.dimensions, [128, 64]);
        assert!(previews_dir.join(&saved.rel_path).is_file());
    }

    #[test]
    fn rejects_oversized_or_corrupt_preview_and_traversal_remove() {
        let dir = TempDir::new().unwrap();
        let previews_dir = dir.path().join("previews");

        assert!(save_preview_from_bytes(&previews_dir, ModKind::Skin, "m1", b"").is_err());
        assert!(
            save_preview_from_bytes(&previews_dir, ModKind::Skin, "m1", b"not-an-image").is_err()
        );
        assert!(save_preview_from_bytes(&previews_dir, ModKind::Skin, "../bad", b"x").is_err());

        // Path traversal on remove_preview must never delete sibling files
        let sentinel = dir.path().join("sentinel.txt");
        fs::write(&sentinel, b"keep").unwrap();
        remove_preview(&previews_dir, "../sentinel.txt");
        assert!(sentinel.is_file());
    }
}
