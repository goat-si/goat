//! ZIP/APK archive inspection for `outbound_upload_guard`.
//!
//! Security invariants:
//! - Inspects every archive member with bounded decompression (entry-count, per-member, total,
//!   depth, and compression-ratio bomb guards).
//! - Fails closed on encrypted or unreadable/corrupt members so password-protected or malformed
//!   archives cannot hide secrets.
//! - Scans archive comments, per-member comments, prefix bytes, trailing bytes after EOCD, and
//!   unreferenced inter-entry / pre-CD / post-CD gaps with full text rules (while recognizing
//!   validated Android APK Signing Blocks v2/v3 and scanning them with high-confidence rules).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_binary::{
    detect_compiled_binary, has_zip_magic, read_u16, read_u32, read_u64,
};
use crate::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, OutboundUploadLocation,
    OutboundUploadViolation, is_sensitive_segments, normalized_segments, scan_bytes_in_scope,
};

/// Maximum nested archive depth (e.g. APK -> JAR -> nested ZIP). Deeper archives fail closed.
const MAX_ARCHIVE_DEPTH: usize = 3;
/// Maximum number of entries in a single ZIP archive before failing closed.
const MAX_ARCHIVE_ENTRIES: usize = 32_768;
/// Maximum decompressed size of a single archive member (128 MiB).
pub(crate) const MAX_ARCHIVE_MEMBER_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum total decompressed bytes across an archive and its nested members (512 MiB).
const MAX_ARCHIVE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum compression ratio allowed once a member exceeds `RATIO_GUARD_MIN_BYTES`.
const MAX_COMPRESSION_RATIO: u64 = 100;
/// Minimum decompressed member size before enforcing the compression-ratio bomb check (1 MiB).
const RATIO_GUARD_MIN_BYTES: u64 = 1024 * 1024;
/// Maximum pre-allocated buffer size when decompressing an archive member.
const INITIAL_MEMBER_CAP: usize = 64 * 1024;
/// EOCD search tail window (22-byte EOCD + 65535-byte max comment).
const EOCD_SEARCH_WINDOW: u64 = 65_557;
const APK_SIG_BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";

/// Checks whether `gap` ends with a valid Android APK Signing Block v2/v3 (`APK Sig Block 42`)
/// and returns the starting offset of the signing block within `gap` if valid.
fn find_apk_signing_block_start(gap: &[u8]) -> Option<usize> {
    if gap.len() < 32 || !gap.ends_with(APK_SIG_BLOCK_MAGIC) {
        return None;
    }
    let size_trailer = read_u64(gap, gap.len() - 24, true)?;
    let total_block_len = usize::try_from(size_trailer.checked_add(8)?).ok()?;
    if total_block_len < 32 || total_block_len > gap.len() {
        return None;
    }
    let block_start = gap.len() - total_block_len;
    let size_header = read_u64(gap, block_start, true)?;
    (size_header == size_trailer).then_some(block_start)
}

fn archive_violation(
    kind: OutboundUploadFindingKind,
    pattern: &'static str,
    member: Option<String>,
    detail: &str,
) -> OutboundUploadViolation {
    let where_str = match &member {
        Some(m) => format!(" in archive member `{m}`"),
        None => String::new(),
    };
    OutboundUploadViolation {
        code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
        kind,
        pattern: Some(pattern.to_owned()),
        location: member.map(|archive_member| {
            Box::new(OutboundUploadLocation {
                archive_member: Some(archive_member),
                byte_offset: None,
                line: None,
            })
        }),
        message: format!("Outbound upload blocked: {detail} (`{pattern}`){where_str}."),
    }
}

fn join_member(parent: Option<&str>, child: &str) -> String {
    match parent {
        Some(p) => format!("{p}!{child}"),
        None => child.to_owned(),
    }
}

/// Attempts to inspect a ZIP archive from `reader`.
///
/// Returns:
/// - `Ok(true)` if `reader` parsed as a valid ZIP archive and passed all security checks.
/// - `Ok(false)` if `reader` is not a valid ZIP archive (caller should fall back to normal scanning).
/// - `Err(violation)` if a secret, sensitive member path, encrypted/unreadable member, or archive
///   bomb limit violation was detected.
pub(crate) fn try_inspect_zip<R: Read + Seek>(
    mut reader: R,
    total_len: u64,
    parent_archive: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    if reader.seek(SeekFrom::Start(0)).is_err() {
        return Ok(false);
    }
    let mut magic = [0u8; 4];
    if reader.read_exact(&mut magic).is_err() || !has_zip_magic(&magic) {
        return Ok(false);
    }
    if reader.seek(SeekFrom::Start(0)).is_err() {
        return Ok(false);
    }
    let Ok(mut archive) = zip::ZipArchive::new(reader) else {
        return Ok(false);
    };
    if depth >= MAX_ARCHIVE_DEPTH {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "archive_depth_exceeded",
            parent_archive.map(str::to_owned),
            "nested archive depth limit exceeded",
        ));
    }
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "archive_entry_limit_exceeded",
            parent_archive.map(str::to_owned),
            "archive entry count limit exceeded",
        ));
    }

    let comment = archive.comment().to_vec();
    if !comment.is_empty() {
        let label = join_member(parent_archive, "<archive-comment>");
        scan_bytes_in_scope(&comment, SecretMatchScope::AllText, Some(&label), 0, true)?;
    }

    let archive_offset = archive.offset();
    let mut entry_ranges: Vec<(u64, u64)> = Vec::with_capacity(archive.len());

    for idx in 0..archive.len() {
        let (member_name, member_comment, encrypted, is_dir, declared_size, compressed_size) = {
            let raw = archive.by_index_raw(idx).map_err(|_| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "unscannable_archive_member",
                    parent_archive.map(str::to_owned),
                    "archive member header could not be read safely",
                )
            })?;
            let raw_name = raw
                .name()
                .map_err(|_| {
                    archive_violation(
                        OutboundUploadFindingKind::SensitivePath,
                        "unscannable_archive_member",
                        parent_archive.map(str::to_owned),
                        "archive member name could not be decoded safely",
                    )
                })?
                .into_owned();
            let comment_bytes = raw.comment().as_bytes().to_vec();
            let start = raw.header_start();
            let data_start = raw.data_start().ok_or_else(|| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "unscannable_archive_member",
                    Some(join_member(parent_archive, &raw_name)),
                    "archive member data offset could not be determined safely",
                )
            })?;
            let end = data_start.saturating_add(raw.compressed_size());
            entry_ranges.push((start, end));
            (
                raw_name,
                comment_bytes,
                raw.encrypted(),
                raw.is_dir(),
                raw.size(),
                raw.compressed_size(),
            )
        };

        let member_label = join_member(parent_archive, &member_name);

        if !member_comment.is_empty() {
            let comment_label = format!("{member_label}#comment");
            scan_bytes_in_scope(
                &member_comment,
                SecretMatchScope::AllText,
                Some(&comment_label),
                0,
                true,
            )?;
        }

        let segments = normalized_segments(Path::new(&member_name));
        if is_sensitive_segments(&segments) {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "sensitive_path",
                Some(member_label),
                "archive member path matches a protected secret or credential file",
            ));
        }

        if encrypted {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "encrypted_archive_member",
                Some(member_label),
                "encrypted archive member cannot be scanned safely",
            ));
        }

        if is_dir && declared_size == 0 {
            continue;
        }

        if declared_size > MAX_ARCHIVE_MEMBER_BYTES
            || total_decompressed.saturating_add(declared_size) > MAX_ARCHIVE_TOTAL_BYTES
        {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_limit_exceeded",
                Some(member_label),
                "archive member exceeds safe decompression scan limit",
            ));
        }

        let mut entry = archive.by_index(idx).map_err(|_| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(member_label.clone()),
                "archive member could not be decompressed safely",
            )
        })?;

        let cap = INITIAL_MEMBER_CAP.min(declared_size as usize);
        let mut member_bytes = Vec::with_capacity(cap);
        let mut buf = [0u8; 16 * 1024];
        let mut actual_member_bytes = 0u64;
        let ratio_base = compressed_size.max(1);

        loop {
            let n = entry.read(&mut buf).map_err(|_| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "unscannable_archive_member",
                    Some(member_label.clone()),
                    "archive member failed decompression during security scan",
                )
            })?;
            if n == 0 {
                break;
            }
            actual_member_bytes = actual_member_bytes.saturating_add(n as u64);
            *total_decompressed = total_decompressed.saturating_add(n as u64);
            if actual_member_bytes > MAX_ARCHIVE_MEMBER_BYTES
                || *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES
                || (actual_member_bytes >= RATIO_GUARD_MIN_BYTES
                    && actual_member_bytes / ratio_base > MAX_COMPRESSION_RATIO)
            {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "archive_limit_exceeded",
                    Some(member_label),
                    "archive decompression exceeded safe scan budget",
                ));
            }
            member_bytes.extend_from_slice(&buf[..n]);
        }

        inspect_payload_bytes(
            &member_bytes,
            Some(&member_label),
            depth + 1,
            total_decompressed,
        )?;
    }

    let mut reader = archive.into_inner();
    if archive_offset > 0 {
        let prefix = read_range(&mut reader, 0, archive_offset, parent_archive)?;
        let label = join_member(parent_archive, "<archive-prefix>");
        scan_bytes_in_scope(&prefix, SecretMatchScope::AllText, Some(&label), 0, true)?;
    }

    if let Some((cd_offset, cd_end, eocd_pos, eocd_end)) =
        locate_eocd_and_cd(&mut reader, total_len)
    {
        if eocd_end < total_len {
            let trailing = read_range(&mut reader, eocd_end, total_len, parent_archive)?;
            let label = join_member(parent_archive, "<archive-trailing>");
            scan_bytes_in_scope(
                &trailing,
                SecretMatchScope::AllText,
                Some(&label),
                eocd_end,
                true,
            )?;
        }

        entry_ranges.sort_unstable_by_key(|&(start, _)| start);
        let mut cursor = archive_offset;
        for (start, end) in entry_ranges {
            if start > cursor && start <= cd_offset {
                let gap = read_range(&mut reader, cursor, start, parent_archive)?;
                let label = join_member(parent_archive, "<archive-gap>");
                scan_bytes_in_scope(&gap, SecretMatchScope::AllText, Some(&label), cursor, true)?;
            }
            cursor = cursor.max(end);
        }
        if cd_offset > cursor {
            let gap = read_range(&mut reader, cursor, cd_offset, parent_archive)?;
            let label = join_member(parent_archive, "<archive-gap>");
            if let Some(sig_start) = find_apk_signing_block_start(&gap) {
                if sig_start > 0 {
                    scan_bytes_in_scope(
                        &gap[..sig_start],
                        SecretMatchScope::AllText,
                        Some(&label),
                        cursor,
                        true,
                    )?;
                }
                let sig_label = join_member(parent_archive, "<apk-signing-block>");
                scan_bytes_in_scope(
                    &gap[sig_start..],
                    SecretMatchScope::HighConfidenceOnly,
                    Some(&sig_label),
                    cursor + sig_start as u64,
                    false,
                )?;
            } else {
                scan_bytes_in_scope(&gap, SecretMatchScope::AllText, Some(&label), cursor, true)?;
            }
        }
        if let Some(cd_end) = cd_end
            && eocd_pos > cd_end
        {
            let post_cd = read_range(&mut reader, cd_end, eocd_pos, parent_archive)?;
            let is_zip64_meta =
                post_cd.starts_with(b"PK\x06\x06") || post_cd.starts_with(b"PK\x06\x07");
            let scope = if is_zip64_meta {
                SecretMatchScope::HighConfidenceOnly
            } else {
                SecretMatchScope::AllText
            };
            let label = join_member(parent_archive, "<archive-gap>");
            scan_bytes_in_scope(&post_cd, scope, Some(&label), cd_end, !is_zip64_meta)?;
        }
    }

    Ok(true)
}

fn read_range<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    parent_archive: Option<&str>,
) -> Result<Vec<u8>, OutboundUploadViolation> {
    let len = end.saturating_sub(start);
    if len > MAX_ARCHIVE_MEMBER_BYTES {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "archive_limit_exceeded",
            parent_archive.map(str::to_owned),
            "unreferenced archive region exceeds safe scan limit",
        ));
    }
    reader.seek(SeekFrom::Start(start)).map_err(|_| {
        archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "unscannable_archive_member",
            parent_archive.map(str::to_owned),
            "archive region could not be read safely",
        )
    })?;
    let mut buf = vec![0u8; len as usize];
    reader.read_exact(&mut buf).map_err(|_| {
        archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "unscannable_archive_member",
            parent_archive.map(str::to_owned),
            "archive region could not be read safely",
        )
    })?;
    Ok(buf)
}

/// Locates the ZIP End of Central Directory record and returns
/// `(cd_offset, optional_cd_end, eocd_pos, eocd_end)`.
fn locate_eocd_and_cd<R: Read + Seek>(
    reader: &mut R,
    total_len: u64,
) -> Option<(u64, Option<u64>, u64, u64)> {
    if total_len < 22 {
        return None;
    }
    let search_start = total_len.saturating_sub(EOCD_SEARCH_WINDOW);
    let search_len = (total_len - search_start) as usize;
    reader.seek(SeekFrom::Start(search_start)).ok()?;
    let mut tail = vec![0u8; search_len];
    reader.read_exact(&mut tail).ok()?;

    let mut pos = tail.len().checked_sub(22)?;
    loop {
        if &tail[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = read_u16(&tail, pos + 20, true)? as u64;
            let eocd_pos = search_start + pos as u64;
            let eocd_end = eocd_pos.checked_add(22)?.checked_add(comment_len)?;
            if eocd_end <= total_len {
                let cd_size_raw = read_u32(&tail, pos + 12, true)?;
                let cd_off_raw = read_u32(&tail, pos + 16, true)?;
                let (cd_offset, cd_end) = if cd_off_raw == u32::MAX || cd_size_raw == u32::MAX {
                    (eocd_pos, None)
                } else {
                    let off = u64::from(cd_off_raw);
                    let end = off.checked_add(u64::from(cd_size_raw));
                    (off, end)
                };
                return Some((cd_offset, cd_end, eocd_pos, eocd_end));
            }
        }
        if pos == 0 {
            break;
        }
        pos -= 1;
    }
    None
}

/// Content-driven recursive inspection entry point for an in-memory payload (either a top-level
/// upload buffer or a decompressed archive member).
pub(crate) fn inspect_payload_bytes(
    bytes: &[u8],
    archive_member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<(), OutboundUploadViolation> {
    if bytes.is_empty() {
        return Ok(());
    }
    if has_zip_magic(bytes)
        && try_inspect_zip(
            std::io::Cursor::new(bytes),
            bytes.len() as u64,
            archive_member,
            depth,
            total_decompressed,
        )?
    {
        return Ok(());
    }
    if let Some(span) = detect_compiled_binary(bytes) {
        scan_bytes_in_scope(
            &bytes[..span.parsed_end],
            SecretMatchScope::HighConfidenceOnly,
            archive_member,
            0,
            false,
        )?;
        if span.parsed_end < bytes.len() {
            scan_bytes_in_scope(
                &bytes[span.parsed_end..],
                SecretMatchScope::AllText,
                archive_member,
                span.parsed_end as u64,
                true,
            )?;
        }
        return Ok(());
    }
    scan_bytes_in_scope(bytes, SecretMatchScope::AllText, archive_member, 0, true)
}
