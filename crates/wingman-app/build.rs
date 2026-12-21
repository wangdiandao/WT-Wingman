//! Embeds the multi-resolution WT-Wingman Windows application icon (`assets/logo.ico`) as
//! Win32 resource ID `1` (`RT_GROUP_ICON`) when targeting Windows MSVC, so Windows Explorer,
//! the taskbar, Alt+Tab, and `gpui_platform_windows::load_icon()` all pick it up automatically.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const MAIN_ICON_GROUP_ID: u16 = 1;
const RES_MEMORY_FLAGS: u16 = 0x1030; // MOVEABLE | PURE | DISCARDABLE
const LANG_EN_US: u16 = 0x0409;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("logo.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let res_bytes = build_icon_res(&ico_path).expect("failed to build Windows icon .res resource");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("wingman-app-icon.res");
    fs::write(&res_path, res_bytes).expect("failed to write wingman-app-icon.res");

    println!(
        "cargo:rustc-link-arg-bin=wingman-app={}",
        res_path.display()
    );
}

fn build_icon_res(ico_path: &Path) -> Result<Vec<u8>, String> {
    let ico = fs::read(ico_path).map_err(|err| format!("read {}: {err}", ico_path.display()))?;
    if ico.len() < 6 {
        return Err("ICO file is smaller than ICONDIR header".into());
    }

    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    if reserved != 0 || ico_type != 1 || count == 0 {
        return Err(format!(
            "invalid ICO header: reserved={reserved}, type={ico_type}, count={count}"
        ));
    }

    let dir_end = 6usize + usize::from(count) * 16usize;
    if ico.len() < dir_end {
        return Err("ICO directory entries truncated".into());
    }

    let mut res = Vec::with_capacity(ico.len() + 512);
    // Standard 32-byte empty header required at the start of every 32-bit Win32 .res file.
    write_resource_entry(&mut res, 0, 0, 0, 0, &[]);

    let mut group_payload = Vec::with_capacity(6 + usize::from(count) * 14);
    group_payload.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group_payload.extend_from_slice(&1u16.to_le_bytes()); // idType (icon)
    group_payload.extend_from_slice(&count.to_le_bytes()); // idCount

    for index in 0..count {
        let entry_offset = 6 + usize::from(index) * 16;
        let entry = &ico[entry_offset..entry_offset + 16];
        let bytes_in_res = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let image_offset =
            u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let image_end = image_offset
            .checked_add(bytes_in_res)
            .ok_or_else(|| "ICO entry offset overflow".to_string())?;
        if image_end > ico.len() {
            return Err(format!("ICO image #{index} payload out of bounds"));
        }

        let icon_id = index + 1;
        write_resource_entry(
            &mut res,
            RT_ICON,
            icon_id,
            RES_MEMORY_FLAGS,
            LANG_EN_US,
            &ico[image_offset..image_end],
        );

        // GRPICONDIRENTRY copies the first 12 bytes of ICONDIRENTRY and replaces the 4-byte file
        // offset with the 2-byte RT_ICON numeric resource ID.
        group_payload.extend_from_slice(&entry[0..12]);
        group_payload.extend_from_slice(&icon_id.to_le_bytes());
    }

    write_resource_entry(
        &mut res,
        RT_GROUP_ICON,
        MAIN_ICON_GROUP_ID,
        RES_MEMORY_FLAGS,
        LANG_EN_US,
        &group_payload,
    );

    Ok(res)
}

fn write_resource_entry(
    out: &mut Vec<u8>,
    res_type: u16,
    res_id: u16,
    memory_flags: u16,
    language_id: u16,
    data: &[u8],
) {
    let data_size = u32::try_from(data.len()).expect("resource payload fits in u32");
    out.extend_from_slice(&data_size.to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize (fixed 32 bytes for ordinal IDs)
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Ordinal TYPE marker
    out.extend_from_slice(&res_type.to_le_bytes()); // TYPE ordinal
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Ordinal NAME marker
    out.extend_from_slice(&res_id.to_le_bytes()); // NAME ordinal
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&memory_flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&language_id.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);

    let rem = data.len() % 4;
    if rem != 0 {
        out.resize(out.len() + (4 - rem), 0);
    }
}
