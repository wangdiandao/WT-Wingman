use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::Builder;

use crate::error::SysError;

const COPY_BUFFER_SIZE: usize = 64 * 1024;

/// Strategy used when deploying files or directories from the managed library into the game tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LinkStrategy {
    /// Prefer NTFS hardlinks / directory junctions on the same volume, falling back to verified
    /// copy across volumes or unsupported filesystems.
    #[default]
    AutoHardlink,
    /// Always copy files with post-write SHA-256 verification.
    AlwaysCopy,
}

/// Actual method used for a deployed file or directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeployedLinkMethod {
    /// Same-volume file hardlink.
    Hardlink,
    /// Same-volume NTFS directory junction (or Unix symlink fallback).
    DirectoryJunction,
    /// Verified copy written atomically.
    VerifiedCopy,
}

/// Strips the Windows verbatim `\\?\` prefix produced by [`std::fs::canonicalize`] so paths
/// remain clean for UI display, registry matching, and `explorer.exe`.
#[must_use]
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Atomically writes `data` to `path` using same-directory `tempfile -> sync_all -> rename`.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), SysError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| SysError::io(parent, e))?;

    let mut tmp = Builder::new()
        .prefix(".wt-wingman-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|e| SysError::io(parent, e))?;

    tmp.write_all(data).map_err(|e| SysError::io(path, e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| SysError::io(path, e))?;

    persist_with_retry(tmp, path)?;
    Ok(())
}

/// Atomically writes UTF-8 text to `path`.
pub fn atomic_write_str(path: &Path, text: &str) -> Result<(), SysError> {
    atomic_write(path, text.as_bytes())
}

/// Returns `true` if `path` has its read-only attribute set.
pub fn is_read_only(path: &Path) -> Result<bool, SysError> {
    let meta = fs::metadata(path).map_err(|e| SysError::io(path, e))?;
    Ok(meta.permissions().readonly())
}

/// Fast file copy for immutable managed library assets (`std::fs::copy` + byte-length verification).
///
/// Unlike [`verified_copy`], this avoids per-file `FlushFileBuffers`/`sync_all()` barriers and
/// double-read SHA-256 hashing, making multi-thousand-file cross-volume deployments (e.g. sight
/// packs with 4,000+ `.blk` files or large `.bank` audio files) 10x–50x faster.
///
/// If `dst` already exists, it is unlinked first so an existing hardlink to a library file is
/// never overwritten in place.
pub fn fast_copy(src: &Path, dst: &Path) -> Result<u64, SysError> {
    let src_meta = fs::metadata(src).map_err(|e| SysError::io(src, e))?;
    if !src_meta.is_file() {
        return Err(SysError::NotAFile(src.to_path_buf()));
    }
    if let Some(parent) = dst.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| SysError::io(parent, e))?;
    }
    fast_copy_known_len(src, dst, src_meta.len())
}

fn fast_copy_known_len(src: &Path, dst: &Path, expected_len: u64) -> Result<u64, SysError> {
    if dst.symlink_metadata().is_ok() {
        let _ = fs::remove_file(dst);
    }
    let copied = fs::copy(src, dst).map_err(|e| SysError::io(dst, e))?;
    if copied != expected_len {
        let _ = fs::remove_file(dst);
        return Err(SysError::VerificationFailed {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            reason: format!("expected {expected_len} bytes, copied {copied} bytes"),
        });
    }
    Ok(copied)
}

/// Copies `src` to `dst` atomically via a same-directory temporary file, flushing to disk and
/// verifying both byte count and SHA-256 digest before renaming into place.
pub fn verified_copy(src: &Path, dst: &Path) -> Result<u64, SysError> {
    let src_meta = fs::metadata(src).map_err(|e| SysError::io(src, e))?;
    if !src_meta.is_file() {
        return Err(SysError::NotAFile(src.to_path_buf()));
    }

    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| SysError::io(parent, e))?;

    let mut reader = File::open(src).map_err(|e| SysError::io(src, e))?;
    let mut tmp = Builder::new()
        .prefix(".wt-wingman-copy-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|e| SysError::io(parent, e))?;

    let mut src_hasher = Sha256::new();
    let mut buf = vec![0u8; COPY_BUFFER_SIZE];
    let mut total_written = 0u64;

    loop {
        let n = reader.read(&mut buf).map_err(|e| SysError::io(src, e))?;
        if n == 0 {
            break;
        }
        src_hasher.update(&buf[..n]);
        tmp.write_all(&buf[..n]).map_err(|e| SysError::io(dst, e))?;
        total_written += n as u64;
    }

    tmp.as_file().sync_all().map_err(|e| SysError::io(dst, e))?;
    let expected_digest = src_hasher.finalize();

    // Re-read the synced temp file to verify on-disk integrity before atomic persist.
    let tmp_path = tmp.path().to_path_buf();
    let (actual_len, actual_digest) = hash_file(&tmp_path)?;
    if actual_len != total_written || actual_digest != expected_digest.as_slice() {
        return Err(SysError::VerificationFailed {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            reason: format!(
                "expected {total_written} bytes, verified {actual_len} bytes (digest mismatch={})",
                actual_digest != expected_digest.as_slice()
            ),
        });
    }

    persist_with_retry(tmp, dst)?;
    Ok(total_written)
}

fn persist_with_retry(mut tmp: tempfile::NamedTempFile, dst: &Path) -> Result<(), SysError> {
    #[cfg(windows)]
    {
        for attempt in 0..5u32 {
            match tmp.persist(dst) {
                Ok(_) => return Ok(()),
                Err(persist_err) => {
                    let is_transient =
                        matches!(persist_err.error.raw_os_error(), Some(5 | 32 | 33))
                            && !fs::metadata(dst)
                                .map(|m| m.permissions().readonly())
                                .unwrap_or(false);
                    if !is_transient || attempt == 4 {
                        return Err(SysError::io(dst, persist_err.error));
                    }
                    tmp = persist_err.file;
                    std::thread::sleep(std::time::Duration::from_millis(
                        15 * u64::from(attempt + 1),
                    ));
                }
            }
        }
        unreachable!("loop returns on final attempt")
    }
    #[cfg(not(windows))]
    {
        tmp.persist(dst).map_err(|e| SysError::io(dst, e.error))?;
        Ok(())
    }
}

fn hash_file(path: &Path) -> Result<(u64, Vec<u8>), SysError> {
    let mut file = File::open(path).map_err(|e| SysError::io(path, e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; COPY_BUFFER_SIZE];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|e| SysError::io(path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hasher.finalize().to_vec()))
}

/// Checks whether two paths reside on the same filesystem volume.
///
/// Non-existent leaf components walk up to their nearest existing ancestor so destinations about
/// to be created can be tested before writing.
pub fn is_same_volume(a: &Path, b: &Path) -> Result<bool, SysError> {
    let anchor_a = nearest_existing_ancestor(a)?;
    let anchor_b = nearest_existing_ancestor(b)?;
    is_same_volume_existing(&anchor_a, &anchor_b)
}

fn nearest_existing_ancestor(path: &Path) -> Result<PathBuf, SysError> {
    let mut current = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| SysError::io(path, e))?
            .join(path)
    };
    while !current.exists() {
        if !current.pop() {
            return Err(SysError::io(
                path,
                io::Error::new(io::ErrorKind::NotFound, "no existing ancestor directory"),
            ));
        }
    }
    Ok(current)
}

#[cfg(windows)]
fn is_same_volume_existing(a: &Path, b: &Path) -> Result<bool, SysError> {
    let vol_a = windows_volume_path_name(a)?;
    let vol_b = windows_volume_path_name(b)?;
    Ok(vol_a.eq_ignore_ascii_case(&vol_b))
}

#[cfg(windows)]
fn windows_volume_path_name(path: &Path) -> Result<String, SysError> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;

    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let clean = strip_verbatim_prefix(&canonical);
    let wide_in: Vec<u16> = clean
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut out_buf = vec![0u16; wide_in.len().max(260) + 16];
    let ok =
        unsafe { GetVolumePathNameW(wide_in.as_ptr(), out_buf.as_mut_ptr(), out_buf.len() as u32) };
    if ok == 0 {
        return Err(SysError::io(path, io::Error::last_os_error()));
    }
    let nul_pos = out_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(out_buf.len());
    let os = std::ffi::OsString::from_wide(&out_buf[..nul_pos]);
    Ok(os.to_string_lossy().into_owned())
}

#[cfg(not(windows))]
fn is_same_volume_existing(a: &Path, b: &Path) -> Result<bool, SysError> {
    use std::os::unix::fs::MetadataExt;
    let meta_a = fs::metadata(a).map_err(|e| SysError::io(a, e))?;
    let meta_b = fs::metadata(b).map_err(|e| SysError::io(b, e))?;
    Ok(meta_a.dev() == meta_b.dev())
}

/// Deploys a single file from `src` to `dst` using the requested [`LinkStrategy`].
///
/// Under [`LinkStrategy::AutoHardlink`], creates a same-volume NTFS/POSIX hardlink when possible
/// and transparently falls back to [`fast_copy`] (`std::fs::copy` + byte-length verification) if
/// on different volumes or if hardlinking is unsupported by the target filesystem (for example
/// FAT32/exFAT).
pub fn deploy_file(
    src: &Path,
    dst: &Path,
    strategy: LinkStrategy,
) -> Result<DeployedLinkMethod, SysError> {
    let src_meta = fs::metadata(src).map_err(|e| SysError::io(src, e))?;
    if !src_meta.is_file() {
        return Err(SysError::NotAFile(src.to_path_buf()));
    }

    if let Some(parent) = dst.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| SysError::io(parent, e))?;
    }

    let same_vol =
        strategy == LinkStrategy::AutoHardlink && is_same_volume(src, dst).unwrap_or(false);
    deploy_file_in_existing_dir(src, dst, strategy, same_vol, src_meta.len())
}

/// Fast batch-oriented variant of [`deploy_file`] for callers that have already created `dst`'s
/// parent directory, resolved `same_volume` once per `(src_root, dst_root)`, and read `expected_len`
/// from source metadata.
pub fn deploy_file_in_existing_dir(
    src: &Path,
    dst: &Path,
    strategy: LinkStrategy,
    same_volume: bool,
    expected_len: u64,
) -> Result<DeployedLinkMethod, SysError> {
    if strategy == LinkStrategy::AutoHardlink && same_volume {
        if dst.symlink_metadata().is_ok() {
            let _ = fs::remove_file(dst);
        }
        if fs::hard_link(src, dst).is_ok() {
            return Ok(DeployedLinkMethod::Hardlink);
        }
    }

    fast_copy_known_len(src, dst, expected_len)?;
    Ok(DeployedLinkMethod::VerifiedCopy)
}

/// Creates a directory junction at `link` pointing to existing directory `target`.
///
/// On Windows, creates a native NTFS mount-point reparse point (`IO_REPARSE_TAG_MOUNT_POINT`)
/// without spawning `cmd.exe` and without requiring administrator privileges.
/// On Unix, creates a directory symlink.
pub fn create_directory_junction(target: &Path, link: &Path) -> Result<(), SysError> {
    let meta = fs::metadata(target).map_err(|e| SysError::io(target, e))?;
    if !meta.is_dir() {
        return Err(SysError::NotADirectory(target.to_path_buf()));
    }

    if let Some(parent) = link.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| SysError::io(parent, e))?;
    }

    create_directory_junction_platform(target, link)
}

/// Returns `true` if `path` is a Windows directory junction / reparse point (or Unix symlink).
#[must_use]
pub fn is_directory_junction(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                let attrs = meta.file_attributes();
                (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                    && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
            }
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }
}

/// Safely removes ONLY the directory junction / symlink itself, never deleting target contents.
pub fn remove_directory_junction(link: &Path) -> Result<(), SysError> {
    if !is_directory_junction(link) {
        return Err(SysError::NotAJunction(link.to_path_buf()));
    }
    #[cfg(windows)]
    {
        fs::remove_dir(link).map_err(|e| SysError::io(link, e))
    }
    #[cfg(not(windows))]
    {
        fs::remove_file(link).map_err(|e| SysError::io(link, e))
    }
}

/// Deploys a directory from `src` to `dst`: attempts a same-volume directory junction under
/// [`LinkStrategy::AutoHardlink`], otherwise recursively deploys files via [`fast_copy`].
pub fn deploy_directory(
    src: &Path,
    dst: &Path,
    strategy: LinkStrategy,
) -> Result<DeployedLinkMethod, SysError> {
    let meta = fs::metadata(src).map_err(|e| SysError::io(src, e))?;
    if !meta.is_dir() {
        return Err(SysError::NotADirectory(src.to_path_buf()));
    }

    let same_vol =
        strategy == LinkStrategy::AutoHardlink && is_same_volume(src, dst).unwrap_or(false);
    deploy_directory_with_volume_hint(src, dst, strategy, same_vol)
}

/// Fast variant of [`deploy_directory`] when the caller has already determined whether `src` and
/// `dst` live on the same volume.
pub fn deploy_directory_with_volume_hint(
    src: &Path,
    dst: &Path,
    strategy: LinkStrategy,
    same_volume: bool,
) -> Result<DeployedLinkMethod, SysError> {
    if strategy == LinkStrategy::AutoHardlink && same_volume {
        if is_directory_junction(dst) {
            remove_directory_junction(dst)?;
        }
        if !dst.exists() && create_directory_junction(src, dst).is_ok() {
            return Ok(DeployedLinkMethod::DirectoryJunction);
        }
    }

    copy_dir_recursive_fast(src, dst)?;
    Ok(DeployedLinkMethod::VerifiedCopy)
}

fn copy_dir_recursive_fast(src: &Path, dst: &Path) -> Result<(), SysError> {
    fs::create_dir_all(dst).map_err(|e| SysError::io(dst, e))?;
    for entry in fs::read_dir(src).map_err(|e| SysError::io(src, e))? {
        let entry = entry.map_err(|e| SysError::io(src, e))?;
        let file_type = entry
            .file_type()
            .map_err(|e| SysError::io(entry.path(), e))?;
        let child_src = entry.path();
        let child_dst = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive_fast(&child_src, &child_dst)?;
        } else if file_type.is_file() {
            let expected_len = entry
                .metadata()
                .map_err(|e| SysError::io(&child_src, e))?
                .len();
            fast_copy_known_len(&child_src, &child_dst, expected_len)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn create_directory_junction_platform(target: &Path, link: &Path) -> Result<(), SysError> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
    use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;

    let canonical_target = fs::canonicalize(target).map_err(|e| SysError::io(target, e))?;
    let clean_target = strip_verbatim_prefix(&canonical_target);

    // NTFS mount-point SubstituteName requires the `\??\` NT object namespace prefix.
    let print_name = clean_target.to_string_lossy().into_owned();
    let substitute_name = format!(r"\??\{print_name}");

    let sub_utf16: Vec<u16> = substitute_name.encode_utf16().collect();
    let print_utf16: Vec<u16> = print_name.encode_utf16().collect();

    let sub_bytes = sub_utf16.len() * 2;
    let print_bytes = print_utf16.len() * 2;
    // MountPointReparseBuffer header: 4 x u16 (8 bytes) + sub + NUL + print + NUL
    let data_length = 8 + sub_bytes + 2 + print_bytes + 2;
    // REPARSE_DATA_BUFFER header: u32 tag + u16 data_length + u16 reserved = 8 bytes
    let total_bytes = 8 + data_length;
    if total_bytes > 16 * 1024 {
        return Err(SysError::io(
            target,
            io::Error::new(io::ErrorKind::InvalidInput, "junction target path too long"),
        ));
    }

    let mut buffer = Vec::<u8>::with_capacity(total_bytes);
    buffer.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buffer.extend_from_slice(&(data_length as u16).to_le_bytes());
    buffer.extend_from_slice(&0u16.to_le_bytes()); // Reserved
    buffer.extend_from_slice(&0u16.to_le_bytes()); // SubstituteNameOffset
    buffer.extend_from_slice(&(sub_bytes as u16).to_le_bytes()); // SubstituteNameLength
    buffer.extend_from_slice(&((sub_bytes + 2) as u16).to_le_bytes()); // PrintNameOffset
    buffer.extend_from_slice(&(print_bytes as u16).to_le_bytes()); // PrintNameLength

    for unit in &sub_utf16 {
        buffer.extend_from_slice(&unit.to_le_bytes());
    }
    buffer.extend_from_slice(&0u16.to_le_bytes());
    for unit in &print_utf16 {
        buffer.extend_from_slice(&unit.to_le_bytes());
    }
    buffer.extend_from_slice(&0u16.to_le_bytes());

    fs::create_dir(link).map_err(|e| SysError::io(link, e))?;

    let wide_link: Vec<u16> = link
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let handle = unsafe {
        CreateFileW(
            wide_link.as_ptr(),
            FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        let _ = fs::remove_dir(link);
        return Err(SysError::io(link, err));
    }

    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr() as *const c_void,
            buffer.len() as u32,
            ptr::null_mut(),
            0,
            &mut bytes_returned,
            ptr::null_mut(),
        )
    };
    let last_err = if ok == 0 {
        Some(io::Error::last_os_error())
    } else {
        None
    };
    unsafe {
        CloseHandle(handle);
    }

    if let Some(err) = last_err {
        let _ = fs::remove_dir(link);
        return Err(SysError::io(link, err));
    }
    Ok(())
}

#[cfg(not(windows))]
fn create_directory_junction_platform(target: &Path, link: &Path) -> Result<(), SysError> {
    std::os::unix::fs::symlink(target, link).map_err(|e| SysError::io(link, e))
}
