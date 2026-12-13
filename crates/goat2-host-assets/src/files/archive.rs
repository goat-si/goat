//! Safe read-only ZIP archive inspection (`files-archive`, PRD Part 3 §2).
//!
//! Guarantees zero disk extraction and strict defense-in-depth against zip-slip and zip-bomb
//! attacks:
//! - Workspace confinement mirrors `file_io::read_anchored`: lexical + canonical
//!   `policy::is_sensitive_path(..., AccessPurpose::WorkspaceConfined)`, `InternalGuard` (GOAT
//!   internal data folder exclusion), `.git` exclusion, Windows reserved device-name checks,
//!   Unix `O_NOFOLLOW` anchored walk (`#[cfg(unix)]`) + canonicalized fallback (`#[cfg(not(unix))]`).
//! - Bounded snapshot read (`Read::take(ARCHIVE_MAX_BYTES + 1)`) into memory before parsing so a
//!   file growing concurrently via TOCTOU can never exceed 50 MiB.
//! - Zip-slip guards: rejects empty names, NUL/C0/DEL/C1/bidi/tag-block chars, leading `/` or `\`,
//!   backslashes, drive/stream `:` chars, `.` / `..` traversal segments, Windows reserved device
//!   names (`goat2_thread_store::is_windows_reserved_device_name`), path length > 1024, depth > 32,
//!   case-folded duplicate & file-vs-directory collisions, and Unix symlink/special file modes
//!   (`0o120000`, FIFO/char/block/socket).
//! - Zip-bomb guards: archive file cap (50 MiB), entry count cap (2,048), per-entry cap (10 MiB),
//!   aggregate uncompressed cap (50 MiB), compression ratio cap (200x above 64 KiB floor),
//!   STORE compressed/uncompressed mismatch & zero-compressed checks, `with_capacity <= 64 KiB`
//!   (never trusting forged headers), streaming actual-byte counter (`Read::take(cap + 1)`), and
//!   nested-archive auto-expansion refusal.

use std::collections::{HashMap, HashSet};
#[cfg(any(not(unix), test))]
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::CompressionMethod;

#[cfg(not(unix))]
use super::file_io::InternalPlace;
use super::file_io::{FileFailure, InternalGuard};
use super::policy::{AccessPurpose, is_sensitive_path};

pub const ARCHIVE_MAX_BYTES: u64 = 50 * 1024 * 1024;
pub const ARCHIVE_ENTRY_MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const ARCHIVE_MAX_ENTRIES: usize = 2048;
pub const ARCHIVE_MAX_RATIO: u64 = 200;
pub const ARCHIVE_RATIO_FLOOR: u64 = 64 * 1024;
pub const ARCHIVE_MAX_PATH_LENGTH: usize = 1024;
pub const ARCHIVE_MAX_DEPTH: usize = 32;
pub const ARCHIVE_ENTRY_TEXT_MAX_BYTES: u64 = 1024 * 1024;
const INITIAL_READ_CAPACITY_CAP: usize = 64 * 1024;

/// Failure returned by safe read-only archive inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveInspectError {
    /// Workspace or filesystem access error (missing, outside root, symlink, sensitive, internal).
    Access(FileFailure),
    /// Archive exceeds 50 MiB compressed limit.
    ArchiveTooLarge { limit_bytes: u64 },
    /// Archive is not a valid ZIP or has corrupt headers.
    CorruptArchive(String),
    /// Entry count exceeds 2,048.
    TooManyEntries { limit: usize },
    /// Zip-slip path traversal, absolute path, reserved name, control/bidi char, or depth breach.
    UnsafeEntryPath { path: String, reason: &'static str },
    /// Symlink or special Unix file mode inside archive.
    SymlinkOrSpecialEntry { path: String },
    /// Case-folded duplicate or file-vs-directory collision.
    PathCollision { path: String },
    /// Declared or actual decompressed size or compression ratio exceeds bomb guard.
    ZipBomb { reason: &'static str },
    /// Requested entry does not exist in the archive.
    EntryNotFound { path: String },
    /// Entry is a directory, not a readable file.
    EntryIsDirectory { path: String },
    /// Entry is encrypted and cannot be inspected read-only.
    EncryptedEntry { path: String },
    /// Nested archive auto-expansion is refused.
    NestedArchiveBlocked { path: String },
    /// Entry contains NUL bytes and cannot be previewed as UTF-8 text.
    BinaryEntry { path: String },
}

/// Safe metadata for one entry inside an inspected ZIP archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeArchiveEntryInfo {
    pub path: String,
    pub name: String,
    pub is_directory: bool,
    pub size_bytes: u64,
    pub compressed_bytes: u64,
    pub encrypted: bool,
    pub is_nested_archive: bool,
}

/// Safe read-only listing of a ZIP archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeArchiveListing {
    pub archive_bytes: u64,
    pub entry_count: usize,
    pub file_count: usize,
    pub total_uncompressed_bytes: u64,
    pub entries: Vec<SafeArchiveEntryInfo>,
}

/// Bounded read-only text preview of a single ZIP entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeArchiveTextPreview {
    pub path: String,
    pub text: String,
    pub truncated: bool,
}

fn is_git_metadata_segment(segment: &str) -> bool {
    segment.eq_ignore_ascii_case(".git")
}

fn is_nested_archive_name(normalized_path: &str) -> bool {
    let lower = normalized_path.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());
    let Some((_, ext)) = base.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext,
        "zip" | "jar" | "war" | "ear" | "tar" | "tgz" | "gz" | "bz2" | "xz" | "7z" | "rar" | "zst"
    )
}

fn has_forbidden_control_or_bidi(text: &str) -> bool {
    text.chars().any(|ch| {
        let cp = ch as u32;
        cp <= 0x1F
            || cp == 0x7F
            || (0x80..=0x9F).contains(&cp)
            || (0x202A..=0x202E).contains(&cp)
            || (0x2066..=0x2069).contains(&cp)
            || matches!(cp, 0x200E | 0x200F | 0x061C)
            || (0xE0000..=0xE007F).contains(&cp)
    })
}

/// Validates a single ZIP entry path against zip-slip traversal, absolute/Windows/stream paths,
/// reserved device names, control/bidi chars, and length/depth caps.
pub fn validate_archive_entry_path(raw: &str) -> Result<(String, bool), &'static str> {
    if raw.is_empty() {
        return Err("empty_entry_path");
    }
    if raw.len() > ARCHIVE_MAX_PATH_LENGTH {
        return Err("path_too_long");
    }
    if has_forbidden_control_or_bidi(raw) {
        return Err("unsafe_control_or_bidi_char");
    }
    if raw.contains('\\') {
        return Err("backslash_not_allowed");
    }
    if raw.starts_with('/') {
        return Err("absolute_path_not_allowed");
    }
    if raw.contains(':') {
        return Err("drive_or_stream_colon_not_allowed");
    }

    let is_dir = raw.ends_with('/');
    let trimmed = if is_dir {
        raw.trim_end_matches('/')
    } else {
        raw
    };
    if trimmed.is_empty() {
        return Err("empty_directory_path");
    }

    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.len() > ARCHIVE_MAX_DEPTH {
        return Err("depth_exceeded");
    }

    for seg in &segments {
        if seg.is_empty() {
            return Err("empty_path_segment");
        }
        if *seg == "."
            || *seg == ".."
            || (seg.chars().all(|c| c == '.' || c == ' ') && seg.contains(".."))
        {
            return Err("path_traversal");
        }
        if goat2_thread_store::is_windows_reserved_device_name(seg) {
            return Err("windows_reserved_device_name");
        }
    }

    Ok((segments.join("/"), is_dir))
}

/// Returns true if a ZIP entry's Unix mode encodes a symlink (`0o120000`) or special device/socket.
pub fn is_symlink_or_special_mode(unix_mode: Option<u32>) -> bool {
    let Some(mode) = unix_mode else {
        return false;
    };
    let file_type = mode & 0o170000;
    matches!(
        file_type,
        0o120000 | 0o010000 | 0o020000 | 0o060000 | 0o140000
    )
}

/// Returns true when `uncompressed` exceeds the compression-ratio bomb threshold.
pub fn is_ratio_bomb(compressed: u64, uncompressed: u64) -> bool {
    if uncompressed == 0 {
        return false;
    }
    if compressed == 0 {
        return true;
    }
    let ceiling = ARCHIVE_RATIO_FLOOR.max(compressed.saturating_mul(ARCHIVE_MAX_RATIO));
    uncompressed > ceiling
}

fn check_collisions(entries: &[(String, bool)]) -> Result<(), ArchiveInspectError> {
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut seen_dirs: HashSet<String> = HashSet::new();
    let mut seen_any: HashMap<String, bool> = HashMap::new();

    for (normalized, is_dir) in entries {
        let key = normalized.to_lowercase();
        if let Some(&prev_dir) = seen_any.get(&key) {
            if !(prev_dir && *is_dir) {
                return Err(ArchiveInspectError::PathCollision {
                    path: normalized.clone(),
                });
            }
        } else {
            seen_any.insert(key.clone(), *is_dir);
        }

        if *is_dir {
            seen_dirs.insert(key.clone());
        } else {
            seen_files.insert(key.clone());
        }

        let parts: Vec<&str> = key.split('/').collect();
        for depth in 1..parts.len() {
            let prefix = parts[..depth].join("/");
            if seen_files.contains(&prefix) {
                return Err(ArchiveInspectError::PathCollision {
                    path: normalized.clone(),
                });
            }
            seen_dirs.insert(prefix);
        }
        if !*is_dir && seen_dirs.contains(&key) {
            return Err(ArchiveInspectError::PathCollision {
                path: normalized.clone(),
            });
        }
    }
    Ok(())
}

/// Opens a workspace-confined archive file safely (mirroring `file_io::read_anchored`) and reads
/// a bounded snapshot of at most `ARCHIVE_MAX_BYTES` into memory (preventing TOCTOU growth).
fn read_bounded_workspace_archive_bytes(
    root: &Path,
    relative: &str,
    internal: Option<&Path>,
) -> Result<Vec<u8>, ArchiveInspectError> {
    let parts: Vec<&str> = relative.split('/').collect();
    if relative.is_empty()
        || Path::new(relative).is_absolute()
        || parts.iter().any(|p| {
            p.is_empty()
                || *p == "."
                || *p == ".."
                || is_git_metadata_segment(p)
                || (cfg!(windows) && goat2_thread_store::is_windows_reserved_device_name(p))
        })
        || (cfg!(windows) && relative.contains(['\\', ':']))
    {
        return Err(ArchiveInspectError::Access(
            FileFailure::WorkspacePathOutsideRoot,
        ));
    }

    if is_sensitive_path(root, AccessPurpose::WorkspaceConfined)
        || is_sensitive_path(&root.join(relative), AccessPurpose::WorkspaceConfined)
    {
        return Err(ArchiveInspectError::Access(
            FileFailure::WorkspacePathOutsideRoot,
        ));
    }

    let guard = InternalGuard::new(internal).map_err(ArchiveInspectError::Access)?;

    #[cfg(unix)]
    let file = {
        use super::anchored::{hold_root, identity_of, open_dir_at, open_file_at};
        let refuse = |e: std::io::Error| match e.raw_os_error() {
            Some(libc::ENOENT) => ArchiveInspectError::Access(FileFailure::DeletedOnDisk),
            Some(libc::EACCES | libc::EPERM) => {
                ArchiveInspectError::Access(FileFailure::PermissionDenied)
            }
            Some(libc::ELOOP | libc::ENOTDIR) => {
                ArchiveInspectError::Access(FileFailure::ResolvedPathOutsideRoot)
            }
            _ => ArchiveInspectError::Access(FileFailure::OperationFailed),
        };
        let (real_root, held) = hold_root(root).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ArchiveInspectError::Access(FileFailure::DeletedOnDisk),
            std::io::ErrorKind::PermissionDenied => {
                ArchiveInspectError::Access(FileFailure::PermissionDenied)
            }
            _ => ArchiveInspectError::Access(FileFailure::OperationFailed),
        })?;
        if is_sensitive_path(&real_root, AccessPurpose::WorkspaceConfined)
            || is_sensitive_path(&real_root.join(relative), AccessPurpose::WorkspaceConfined)
            || guard.is_blocked_resolved(&real_root)
        {
            return Err(ArchiveInspectError::Access(
                FileFailure::WorkspacePathOutsideRoot,
            ));
        }
        let avoid = guard.data_id();
        if avoid.is_some() && identity_of(&held).ok() == avoid {
            return Err(ArchiveInspectError::Access(
                FileFailure::WorkspacePathOutsideRoot,
            ));
        }
        let mut dir = held;
        for segment in &parts[..parts.len().saturating_sub(1)] {
            dir = open_dir_at(&dir, std::ffi::OsStr::new(segment)).map_err(refuse)?;
            if avoid.is_some() && identity_of(&dir).ok() == avoid {
                return Err(ArchiveInspectError::Access(
                    FileFailure::WorkspacePathOutsideRoot,
                ));
            }
        }
        let last = parts.last().copied().ok_or(ArchiveInspectError::Access(
            FileFailure::WorkspacePathOutsideRoot,
        ))?;
        open_file_at(&dir, std::ffi::OsStr::new(last)).map_err(refuse)?
    };

    #[cfg(not(unix))]
    let file = {
        let real_root = fs::canonicalize(root)
            .map_err(|_| ArchiveInspectError::Access(FileFailure::OperationFailed))?;
        if is_sensitive_path(&real_root, AccessPurpose::WorkspaceConfined)
            || guard.is_blocked_resolved(&real_root)
        {
            return Err(ArchiveInspectError::Access(
                FileFailure::WorkspacePathOutsideRoot,
            ));
        }
        let joined = real_root.join(Path::new(relative));
        let real = fs::canonicalize(&joined).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ArchiveInspectError::Access(FileFailure::DeletedOnDisk),
            std::io::ErrorKind::PermissionDenied => {
                ArchiveInspectError::Access(FileFailure::PermissionDenied)
            }
            _ => ArchiveInspectError::Access(FileFailure::OperationFailed),
        })?;
        if !real.starts_with(&real_root)
            || real
                .components()
                .any(|c| is_git_metadata_segment(&c.as_os_str().to_string_lossy()))
            || is_sensitive_path(&real, AccessPurpose::WorkspaceConfined)
        {
            return Err(ArchiveInspectError::Access(
                FileFailure::ResolvedPathOutsideRoot,
            ));
        }
        if guard.is_blocked_resolved(&real)
            || (matches!(
                guard.place_with_scope(&real_root, None),
                InternalPlace::Outside
            ) && !matches!(guard.place_with_scope(&real, None), InternalPlace::Outside))
        {
            return Err(ArchiveInspectError::Access(
                FileFailure::WorkspacePathOutsideRoot,
            ));
        }
        fs::File::open(&real)
            .map_err(|_| ArchiveInspectError::Access(FileFailure::OperationFailed))?
    };

    let meta = file
        .metadata()
        .map_err(|_| ArchiveInspectError::Access(FileFailure::OperationFailed))?;
    if !meta.is_file() {
        return Err(ArchiveInspectError::Access(FileFailure::PathNotFile));
    }
    if meta.len() > ARCHIVE_MAX_BYTES {
        return Err(ArchiveInspectError::ArchiveTooLarge {
            limit_bytes: ARCHIVE_MAX_BYTES,
        });
    }

    let initial_cap = usize::try_from(meta.len())
        .unwrap_or(INITIAL_READ_CAPACITY_CAP)
        .min(INITIAL_READ_CAPACITY_CAP);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(ARCHIVE_MAX_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| ArchiveInspectError::Access(FileFailure::OperationFailed))?;
    if bytes.len() as u64 > ARCHIVE_MAX_BYTES {
        return Err(ArchiveInspectError::ArchiveTooLarge {
            limit_bytes: ARCHIVE_MAX_BYTES,
        });
    }
    Ok(bytes)
}

/// Scans the ZIP central directory directly to reject Unix symlink/special mode bits
/// (`external_attributes >> 16`) even when `version_made_by` is spoofed as MS-DOS (`0`),
/// where `zip::ZipFile::unix_mode()` would otherwise synthesize a regular-file mode.
fn reject_raw_cd_symlink_or_special(bytes: &[u8]) -> Result<(), ArchiveInspectError> {
    if bytes.len() < 22 {
        return Ok(());
    }
    let min_eocd = bytes.len().saturating_sub(22 + 0xffff);
    let mut eocd_pos = None;
    let mut i = bytes.len() - 22;
    loop {
        if bytes.get(i..i + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            let comment_len = u16::from_le_bytes([bytes[i + 20], bytes[i + 21]]) as usize;
            if i + 22 + comment_len == bytes.len() {
                eocd_pos = Some(i);
                break;
            }
        }
        if i == min_eocd {
            break;
        }
        i -= 1;
    }
    let Some(eocd) = eocd_pos else {
        return Ok(());
    };
    let cd_size = u32::from_le_bytes([
        bytes[eocd + 12],
        bytes[eocd + 13],
        bytes[eocd + 14],
        bytes[eocd + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        bytes[eocd + 16],
        bytes[eocd + 17],
        bytes[eocd + 18],
        bytes[eocd + 19],
    ]) as usize;
    if cd_offset == 0xffff_ffff || cd_size == 0xffff_ffff {
        return Ok(());
    }
    let Some(cd_end) = cd_offset.checked_add(cd_size) else {
        return Ok(());
    };
    if cd_end > eocd {
        return Ok(());
    }
    let mut pos = cd_offset;
    let mut count = 0usize;
    while pos + 46 <= cd_end {
        if bytes.get(pos..pos + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            break;
        }
        count += 1;
        if count > ARCHIVE_MAX_ENTRIES {
            return Err(ArchiveInspectError::TooManyEntries {
                limit: ARCHIVE_MAX_ENTRIES,
            });
        }
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let ext_attrs = u32::from_le_bytes([
            bytes[pos + 38],
            bytes[pos + 39],
            bytes[pos + 40],
            bytes[pos + 41],
        ]);
        let name_end = pos + 46 + name_len;
        let next_pos = name_end + extra_len + comment_len;
        if next_pos > cd_end {
            break;
        }
        if is_symlink_or_special_mode(Some(ext_attrs >> 16)) {
            let path = String::from_utf8_lossy(&bytes[pos + 46..name_end]).into_owned();
            return Err(ArchiveInspectError::SymlinkOrSpecialEntry { path });
        }
        pos = next_pos;
    }
    Ok(())
}

/// Inspects a ZIP archive from raw bytes strictly read-only, enforcing all zip-slip and zip-bomb
/// invariants without decompressing entry payloads.
pub fn inspect_zip_bytes(bytes: &[u8]) -> Result<SafeArchiveListing, ArchiveInspectError> {
    let archive_bytes = bytes.len() as u64;
    if archive_bytes > ARCHIVE_MAX_BYTES {
        return Err(ArchiveInspectError::ArchiveTooLarge {
            limit_bytes: ARCHIVE_MAX_BYTES,
        });
    }
    reject_raw_cd_symlink_or_special(bytes)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| ArchiveInspectError::CorruptArchive(e.to_string()))?;
    if archive.len() > ARCHIVE_MAX_ENTRIES {
        return Err(ArchiveInspectError::TooManyEntries {
            limit: ARCHIVE_MAX_ENTRIES,
        });
    }

    let mut entries = Vec::with_capacity(archive.len());
    let mut collision_check = Vec::with_capacity(archive.len());
    let mut total_uncompressed: u64 = 0;
    let mut file_count = 0usize;

    for idx in 0..archive.len() {
        let entry = archive
            .by_index_raw(idx)
            .map_err(|e| ArchiveInspectError::CorruptArchive(e.to_string()))?;
        let raw_name = entry
            .name()
            .map_err(|e| ArchiveInspectError::CorruptArchive(e.to_string()))?
            .into_owned();
        if entry.is_symlink() || is_symlink_or_special_mode(entry.unix_mode()) {
            return Err(ArchiveInspectError::SymlinkOrSpecialEntry { path: raw_name });
        }
        let (normalized, is_dir_suffix) =
            validate_archive_entry_path(&raw_name).map_err(|reason| {
                ArchiveInspectError::UnsafeEntryPath {
                    path: raw_name.clone(),
                    reason,
                }
            })?;
        let is_directory = is_dir_suffix || entry.is_dir();
        let compressed_bytes = entry.compressed_size();
        let size_bytes = entry.size();
        let encrypted = entry.encrypted();

        if entry.compression() == CompressionMethod::Stored && compressed_bytes != size_bytes {
            return Err(ArchiveInspectError::CorruptArchive(
                "stored_entry_size_mismatch".to_owned(),
            ));
        }
        if !is_directory {
            if size_bytes > ARCHIVE_ENTRY_MAX_BYTES {
                return Err(ArchiveInspectError::ZipBomb {
                    reason: "entry_exceeds_max_uncompressed_bytes",
                });
            }
            if is_ratio_bomb(compressed_bytes, size_bytes) {
                return Err(ArchiveInspectError::ZipBomb {
                    reason: "entry_compression_ratio_exceeded",
                });
            }
            total_uncompressed = total_uncompressed.saturating_add(size_bytes);
            if total_uncompressed > ARCHIVE_MAX_BYTES {
                return Err(ArchiveInspectError::ZipBomb {
                    reason: "archive_total_uncompressed_exceeded",
                });
            }
            if is_ratio_bomb(archive_bytes.max(1), total_uncompressed) {
                return Err(ArchiveInspectError::ZipBomb {
                    reason: "archive_aggregate_ratio_exceeded",
                });
            }
            file_count += 1;
        }

        let name = normalized
            .rsplit('/')
            .next()
            .unwrap_or(normalized.as_str())
            .to_owned();
        let is_nested_archive = !is_directory && is_nested_archive_name(&normalized);
        collision_check.push((normalized.clone(), is_directory));
        entries.push(SafeArchiveEntryInfo {
            path: normalized,
            name,
            is_directory,
            size_bytes,
            compressed_bytes,
            encrypted,
            is_nested_archive,
        });
    }

    check_collisions(&collision_check)?;

    Ok(SafeArchiveListing {
        archive_bytes,
        entry_count: entries.len(),
        file_count,
        total_uncompressed_bytes: total_uncompressed,
        entries,
    })
}

/// Reads a single entry's bytes from `bytes` with live streaming byte-cap and ratio-bomb
/// enforcement (never trusting the central-directory header `uncompressed_size`).
pub fn read_zip_entry_bytes(
    bytes: &[u8],
    target_path: &str,
    max_bytes: u64,
) -> Result<(Vec<u8>, bool), ArchiveInspectError> {
    let listing = inspect_zip_bytes(bytes)?;
    let (normalized_target, is_dir_req) =
        validate_archive_entry_path(target_path).map_err(|reason| {
            ArchiveInspectError::UnsafeEntryPath {
                path: target_path.to_owned(),
                reason,
            }
        })?;
    if is_dir_req {
        return Err(ArchiveInspectError::EntryIsDirectory {
            path: normalized_target,
        });
    }
    let meta_idx = listing
        .entries
        .iter()
        .position(|e| e.path == normalized_target)
        .ok_or_else(|| ArchiveInspectError::EntryNotFound {
            path: normalized_target.clone(),
        })?;
    let meta = &listing.entries[meta_idx];
    if meta.is_directory {
        return Err(ArchiveInspectError::EntryIsDirectory {
            path: meta.path.clone(),
        });
    }
    if meta.encrypted {
        return Err(ArchiveInspectError::EncryptedEntry {
            path: meta.path.clone(),
        });
    }
    if meta.is_nested_archive {
        return Err(ArchiveInspectError::NestedArchiveBlocked {
            path: meta.path.clone(),
        });
    }

    let effective_cap = max_bytes.min(ARCHIVE_ENTRY_MAX_BYTES);
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| ArchiveInspectError::CorruptArchive(e.to_string()))?;
    let mut entry = archive
        .by_index(meta_idx)
        .map_err(|e| ArchiveInspectError::CorruptArchive(e.to_string()))?;

    // Stream in 16 KiB chunks with bounded initial allocation (never `with_capacity(entry.size())`),
    // checking actual decompressed bytes and ratio on every chunk to stop forged-header zip bombs.
    let mut out = Vec::with_capacity(INITIAL_READ_CAPACITY_CAP.min(effective_cap as usize));
    let mut chunk = [0u8; 16 * 1024];
    let mut actual_total: u64 = 0;
    let ratio_base = meta.compressed_bytes.max(1);
    let mut truncated = false;

    loop {
        let n = entry
            .read(&mut chunk)
            .map_err(|e| ArchiveInspectError::CorruptArchive(e.to_string()))?;
        if n == 0 {
            break;
        }
        actual_total = actual_total.saturating_add(n as u64);
        if actual_total > ARCHIVE_ENTRY_MAX_BYTES || is_ratio_bomb(ratio_base, actual_total) {
            return Err(ArchiveInspectError::ZipBomb {
                reason: "actual_stream_exceeds_bomb_limit",
            });
        }
        if actual_total > effective_cap {
            let remaining = (effective_cap as usize).saturating_sub(out.len());
            if remaining > 0 {
                out.extend_from_slice(&chunk[..remaining.min(n)]);
            }
            truncated = true;
            break;
        }
        out.extend_from_slice(&chunk[..n]);
    }

    Ok((out, truncated))
}

/// Reads a single ZIP entry as bounded UTF-8 text preview (refusing binary NUL-byte payloads).
pub fn read_zip_entry_text(
    bytes: &[u8],
    target_path: &str,
    max_bytes: u64,
) -> Result<SafeArchiveTextPreview, ArchiveInspectError> {
    let cap = max_bytes.min(ARCHIVE_ENTRY_TEXT_MAX_BYTES);
    let (raw, truncated) = read_zip_entry_bytes(bytes, target_path, cap)?;
    let probe_len = raw.len().min(8192);
    if raw[..probe_len].contains(&0) {
        return Err(ArchiveInspectError::BinaryEntry {
            path: target_path.to_owned(),
        });
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    Ok(SafeArchiveTextPreview {
        path: target_path.to_owned(),
        text,
        truncated,
    })
}

/// Inspects a workspace-confined ZIP archive file safely (read-only, zero disk extraction).
pub fn inspect_workspace_zip(
    root: &Path,
    relative: &str,
    internal: Option<&Path>,
) -> Result<SafeArchiveListing, ArchiveInspectError> {
    let bytes = read_bounded_workspace_archive_bytes(root, relative, internal)?;
    inspect_zip_bytes(&bytes)
}

/// Reads one entry from a workspace-confined ZIP archive safely as bounded UTF-8 text.
pub fn read_workspace_zip_entry_text(
    root: &Path,
    relative: &str,
    entry_path: &str,
    internal: Option<&Path>,
) -> Result<SafeArchiveTextPreview, ArchiveInspectError> {
    let bytes = read_bounded_workspace_archive_bytes(root, relative, internal)?;
    read_zip_entry_text(&bytes, entry_path, ARCHIVE_ENTRY_TEXT_MAX_BYTES)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn build_zip(entries: &[(&str, &[u8], Option<u32>, CompressionMethod)]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            for (name, data, mode, method) in entries {
                let mut opts = SimpleFileOptions::default().compression_method(*method);
                if let Some(m) = mode {
                    opts = opts.unix_permissions(*m);
                }
                writer.start_file(*name, opts).expect("start_file");
                writer.write_all(data).expect("write_all");
            }
            writer.finish().expect("finish");
        }
        buf.into_inner()
    }

    #[test]
    fn inspects_valid_zip_and_reads_entry_text_safely() {
        let raw = build_zip(&[
            (
                "docs/readme.md",
                b"# Hello\nSafe archive.\n",
                None,
                CompressionMethod::Deflated,
            ),
            (
                "src/nested.zip",
                b"PK\x05\x06",
                None,
                CompressionMethod::Stored,
            ),
            (
                "bin/data.bin",
                b"\x00\x01\x02\x03",
                None,
                CompressionMethod::Stored,
            ),
        ]);
        let listing = inspect_zip_bytes(&raw).expect("valid archive");
        assert_eq!(listing.file_count, 3);
        assert!(listing.entries[1].is_nested_archive);

        let preview = read_zip_entry_text(&raw, "docs/readme.md", 1024).expect("read text");
        assert_eq!(preview.text, "# Hello\nSafe archive.\n");
        assert!(!preview.truncated);

        // Nested archive expansion is refused.
        assert!(matches!(
            read_zip_entry_text(&raw, "src/nested.zip", 1024),
            Err(ArchiveInspectError::NestedArchiveBlocked { .. })
        ));
        // Binary NUL payload is refused for text preview.
        assert!(matches!(
            read_zip_entry_text(&raw, "bin/data.bin", 1024),
            Err(ArchiveInspectError::BinaryEntry { .. })
        ));
    }

    #[test]
    fn blocks_zip_slip_symlinks_reserved_names_bidi_and_collisions() {
        for evil in [
            "../etc/passwd",
            "a/../../etc/passwd",
            "/etc/passwd",
            "C:/Windows/System32/cmd.exe",
            "dir\\file.txt",
            "dir/CON.txt",
            "dir/file:stream.txt",
            "bad\u{202E}name.txt",
        ] {
            assert!(
                validate_archive_entry_path(evil).is_err(),
                "expected zip-slip path to be rejected: {evil}"
            );
        }

        // Symlink entry (created via ZipWriter::add_symlink) rejected.
        let mut sym_buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut sym_buf);
            writer
                .add_symlink("link.txt", "/etc/passwd", SimpleFileOptions::default())
                .expect("add_symlink");
            writer.finish().expect("finish");
        }
        let symlink_zip = sym_buf.into_inner();
        assert!(matches!(
            inspect_zip_bytes(&symlink_zip),
            Err(ArchiveInspectError::SymlinkOrSpecialEntry { .. })
        ));

        // Spoofed `version_made_by = 0` (MS-DOS) with Unix symlink bits in external_attributes >> 16.
        let mut spoofed_symlink_zip = symlink_zip.clone();
        if let Some(cd_pos) = spoofed_symlink_zip
            .windows(4)
            .position(|w| w == [0x50, 0x4b, 0x01, 0x02])
        {
            // Overwrite version_made_by upper byte (host OS) from Unix (3) to MS-DOS (0).
            spoofed_symlink_zip[cd_pos + 5] = 0;
        }
        assert!(matches!(
            inspect_zip_bytes(&spoofed_symlink_zip),
            Err(ArchiveInspectError::SymlinkOrSpecialEntry { .. })
        ));

        // Case-folded duplicate collision rejected.
        let collision_zip = build_zip(&[
            ("Notes.txt", b"one", None, CompressionMethod::Stored),
            ("notes.txt", b"two", None, CompressionMethod::Stored),
        ]);
        assert!(matches!(
            inspect_zip_bytes(&collision_zip),
            Err(ArchiveInspectError::PathCollision { .. })
        ));
    }

    #[test]
    fn blocks_zip_bomb_high_compression_ratio() {
        // 512 KiB of zeroes deflates to ~550 bytes -> ratio ~950x (> 200x above 64 KiB floor)!
        let zeros = vec![0u8; 512 * 1024];
        let bomb = build_zip(&[("bomb.txt", &zeros, None, CompressionMethod::Deflated)]);
        assert!(matches!(
            inspect_zip_bytes(&bomb),
            Err(ArchiveInspectError::ZipBomb { .. })
        ));
    }

    #[test]
    fn workspace_confined_inspection_blocks_git_and_traversal() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let zip_bytes = build_zip(&[("hello.txt", b"world", None, CompressionMethod::Stored)]);
        fs::write(tmp.path().join("bundle.zip"), &zip_bytes).expect("write zip");

        let ok = inspect_workspace_zip(tmp.path(), "bundle.zip", None).expect("inspect ok");
        assert_eq!(ok.file_count, 1);

        assert!(matches!(
            inspect_workspace_zip(tmp.path(), "../bundle.zip", None),
            Err(ArchiveInspectError::Access(
                FileFailure::WorkspacePathOutsideRoot
            ))
        ));
        assert!(matches!(
            inspect_workspace_zip(tmp.path(), ".git/bundle.zip", None),
            Err(ArchiveInspectError::Access(
                FileFailure::WorkspacePathOutsideRoot
            ))
        ));
    }
}
