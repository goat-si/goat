//! ZIP/APK archive inspection and content-based payload routing for `outbound_upload_guard`.
//!
//! Security invariants:
//! - Detects ZIP archives both by offset-0 magic (`PK\x03\x04`/`PK\x05\x06`) and by EOCD tail
//!   signature (`PK\x05\x06`), so prepended-byte ZIPs and binary+ZIP polyglots cannot bypass
//!   decompression and member scanning. Files starting with ZIP magic that fail to parse fail
//!   closed (`corrupt_archive`).
//! - Inspects every member with bounded decompression (entry-count, per-member, total, depth, and
//!   compression-ratio bomb guards), fails closed on encrypted/unreadable/overlapping members and
//!   directory entries carrying payload bytes, verifies Stored sizes and Deflate CRC32, and scans
//!   any unconsumed Deflate trailing slack bytes with `AllText`.
//! - Scans member names, local/CD extra fields, CD slack space, archive/member comments, prefix
//!   bytes, trailing bytes after EOCD, and every inter-entry / pre-CD / post-CD gap with
//!   `AllText` (recognizing only structurally validated Android APK Signing Blocks v2/v3 with
//!   known pair IDs and exact 76-byte ZIP64 EOCD+Locator headers).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use flate2::Crc;
use flate2::bufread::DeflateDecoder;
use goat2_secret_redaction::SecretMatchScope;
use zip::CompressionMethod;

use crate::outbound_upload_binary::{detect_compiled_binary, has_zip_magic, read_u16};
use crate::outbound_upload_compressed::{
    detect_uninspectable_compressed_magic, inspect_embedded_compressed_containers,
    try_inspect_gzip, try_inspect_tar, unsupported_compressed_magic_violation,
};
use crate::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, OutboundUploadLocation,
    OutboundUploadViolation, scan_bytes_in_scope,
};
use crate::outbound_upload_path::{
    detect_archive_goat_data_roots, is_sensitive_segments, is_sensitive_under_archive_roots,
    is_uninspectable_compressed_segments, normalized_segments,
};
use crate::outbound_upload_pdf::try_inspect_pdf;
use crate::outbound_upload_zip_meta::{
    find_apk_signing_block, inspect_central_directory, is_valid_zip64_eocd_metadata,
    locate_eocd_and_cd, tail_has_eocd,
};

/// Maximum nested archive depth (e.g. TAR.GZ -> APK -> JAR -> nested ZIP). Deeper archives fail closed.
pub(crate) const MAX_ARCHIVE_DEPTH: usize = 5;
/// Maximum number of entries in a single archive before failing closed.
pub(crate) const MAX_ARCHIVE_ENTRIES: usize = 32_768;
/// Maximum decompressed size of a single archive member (128 MiB).
pub(crate) const MAX_ARCHIVE_MEMBER_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum total decompressed bytes across an archive and its nested members (512 MiB).
pub(crate) const MAX_ARCHIVE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum compression ratio allowed once a member exceeds `RATIO_GUARD_MIN_BYTES`.
pub(crate) const MAX_COMPRESSION_RATIO: u64 = 100;
/// Minimum decompressed member size before enforcing the compression-ratio bomb check (1 MiB).
pub(crate) const RATIO_GUARD_MIN_BYTES: u64 = 1024 * 1024;
/// Maximum pre-allocated buffer size when decompressing an archive member.
pub(crate) const INITIAL_MEMBER_CAP: usize = 64 * 1024;

pub(crate) fn archive_violation(
    kind: OutboundUploadFindingKind,
    pattern: &'static str,
    member: Option<String>,
    detail: &str,
) -> OutboundUploadViolation {
    let safe_member = member.map(|m| goat2_secret_redaction::redact_text(&m));
    let where_str = match &safe_member {
        Some(m) => format!(" in archive member `{m}`"),
        None => String::new(),
    };
    OutboundUploadViolation {
        code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
        kind,
        pattern: Some(pattern.to_owned()),
        location: safe_member.map(|archive_member| {
            Box::new(OutboundUploadLocation {
                archive_member: Some(archive_member),
                byte_offset: None,
                line: None,
            })
        }),
        message: format!("Outbound upload blocked: {detail} (`{pattern}`){where_str}."),
    }
}

pub(crate) fn join_member(parent: Option<&str>, child: &str) -> String {
    match parent {
        Some(p) => format!("{p}!{child}"),
        None => child.to_owned(),
    }
}

pub(crate) fn read_range<R: Read + Seek>(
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

struct EntryMeta {
    header_start: u64,
    data_start: u64,
    compressed_size: u64,
    member_label: String,
}

/// Attempts to inspect a ZIP archive from `reader`.
///
/// Returns:
/// - `Ok(true)` if `reader` parsed as a valid ZIP archive and passed all security checks.
/// - `Ok(false)` if `reader` is not a ZIP archive (no ZIP magic and no valid EOCD).
/// - `Err(violation)` if a secret, sensitive member path, corrupt/encrypted/unreadable archive,
///   or archive bomb limit violation was detected.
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
    let starts_with_zip = reader.read_exact(&mut magic).is_ok() && has_zip_magic(&magic);
    if !starts_with_zip && !tail_has_eocd(&mut reader, total_len) {
        return Ok(false);
    }
    if reader.seek(SeekFrom::Start(0)).is_err() {
        return Ok(false);
    }
    let mut archive = match zip::ZipArchive::new(reader) {
        Ok(archive) => archive,
        Err(_) if starts_with_zip => {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "corrupt or truncated ZIP archive cannot be scanned safely",
            ));
        }
        Err(_) => return Ok(false),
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
    let entry_count = archive.len();
    let mut entry_metas: Vec<EntryMeta> = Vec::with_capacity(entry_count);
    let mut member_segments_all: Vec<(String, Vec<String>)> = Vec::with_capacity(entry_count);

    for idx in 0..entry_count {
        let (
            member_name,
            member_comment,
            encrypted,
            is_dir,
            declared_size,
            compressed_size,
            compression,
            expected_crc,
            header_start,
            data_start,
            raw_compressed,
        ) = {
            let mut raw = archive.by_index_raw(idx).map_err(|_| {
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
            let compressed_size = raw.compressed_size();
            let compression = raw.compression();
            let encrypted = raw.encrypted();
            let is_dir = raw.is_dir();
            let declared_size = raw.size();
            let crc = raw.crc32();

            let raw_compressed =
                if !encrypted && !is_dir && compression == CompressionMethod::Deflated {
                    if compressed_size > MAX_ARCHIVE_MEMBER_BYTES {
                        return Err(archive_violation(
                            OutboundUploadFindingKind::SensitivePath,
                            "archive_limit_exceeded",
                            Some(join_member(parent_archive, &raw_name)),
                            "compressed archive member exceeds safe scan limit",
                        ));
                    }
                    let mut buf =
                        Vec::with_capacity(INITIAL_MEMBER_CAP.min(compressed_size as usize));
                    let mut chunk = [0u8; 16 * 1024];
                    loop {
                        let n = raw.read(&mut chunk).map_err(|_| {
                            archive_violation(
                                OutboundUploadFindingKind::SensitivePath,
                                "unscannable_archive_member",
                                Some(join_member(parent_archive, &raw_name)),
                                "compressed archive member could not be read safely",
                            )
                        })?;
                        if n == 0 {
                            break;
                        }
                        if buf.len().saturating_add(n) as u64 > MAX_ARCHIVE_MEMBER_BYTES {
                            return Err(archive_violation(
                                OutboundUploadFindingKind::SensitivePath,
                                "archive_limit_exceeded",
                                Some(join_member(parent_archive, &raw_name)),
                                "compressed archive member exceeded safe scan limit",
                            ));
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    if buf.len() as u64 != compressed_size {
                        return Err(archive_violation(
                            OutboundUploadFindingKind::SensitivePath,
                            "unscannable_archive_member",
                            Some(join_member(parent_archive, &raw_name)),
                            "compressed archive member size mismatch",
                        ));
                    }
                    Some(buf)
                } else {
                    None
                };
            (
                raw_name,
                comment_bytes,
                encrypted,
                is_dir,
                declared_size,
                compressed_size,
                compression,
                crc,
                start,
                data_start,
                raw_compressed,
            )
        };

        let member_label = join_member(parent_archive, &member_name);
        entry_metas.push(EntryMeta {
            header_start,
            data_start,
            compressed_size,
            member_label: member_label.clone(),
        });

        let name_label = join_member(parent_archive, &format!("<member #{idx}-name>"));
        scan_bytes_in_scope(
            member_name.as_bytes(),
            SecretMatchScope::AllText,
            Some(&name_label),
            0,
            true,
        )?;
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
        if is_uninspectable_compressed_segments(&segments) {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unsupported_compressed_archive",
                Some(member_label),
                "archive member carries an uninspectable compressed archive extension",
            ));
        }
        member_segments_all.push((member_label.clone(), segments));

        if encrypted {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "encrypted_archive_member",
                Some(member_label),
                "encrypted archive member cannot be scanned safely",
            ));
        }

        if is_dir {
            if declared_size == 0 && compressed_size == 0 {
                continue;
            }
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(member_label),
                "directory archive member carries unexpected payload bytes",
            ));
        }

        if compression == CompressionMethod::Stored && compressed_size != declared_size {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(member_label),
                "stored archive member compressed/uncompressed sizes disagree",
            ));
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

        let member_bytes = if let Some(compressed_buf) = raw_compressed {
            decompress_deflate_strict(
                &compressed_buf,
                declared_size,
                compressed_size,
                expected_crc,
                &member_label,
                depth,
                total_decompressed,
            )?
        } else {
            let mut entry = archive.by_index(idx).map_err(|_| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "unscannable_archive_member",
                    Some(member_label.clone()),
                    "archive member could not be decompressed safely",
                )
            })?;
            read_member_bounded(
                &mut entry,
                declared_size,
                compressed_size,
                &member_label,
                total_decompressed,
            )?
        };

        inspect_payload_bytes(
            &member_bytes,
            Some(&member_label),
            depth + 1,
            total_decompressed,
        )?;
    }

    // If the archive as a whole contains a GOAT data-folder root (e.g. `custom-data/store.lock` +
    // `custom-data/generation`, or `host.json` + `pen/`), fail closed on ANY sensitive immediate
    // child under that root (including unlisted filenames inside `pen/` or `mesh/`).
    let seg_only: Vec<Vec<String>> = member_segments_all.iter().map(|(_, s)| s.clone()).collect();
    let archive_roots = detect_archive_goat_data_roots(&seg_only);
    if !archive_roots.is_empty() {
        for (label, segs) in &member_segments_all {
            if is_sensitive_under_archive_roots(segs, &archive_roots) {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "sensitive_path",
                    Some(label.clone()),
                    "archive member lies inside a protected GOAT data-folder store",
                ));
            }
        }
    }

    let mut reader = archive.into_inner();

    if archive_offset > 0 {
        let prefix = read_range(&mut reader, 0, archive_offset, parent_archive)?;
        let label = join_member(parent_archive, "<archive-prefix>");
        inspect_payload_bytes(&prefix, Some(&label), depth + 1, total_decompressed)?;
    }

    let (cd_offset, cd_end, eocd_pos, eocd_end) = locate_eocd_and_cd(
        &mut reader,
        total_len,
        archive_offset,
        &comment,
        entry_count,
        parent_archive,
    )?;

    entry_metas.sort_unstable_by_key(|m| m.header_start);
    let mut cursor = archive_offset;
    for meta in &entry_metas {
        if meta.header_start < cursor || meta.data_start < meta.header_start + 30 {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(meta.member_label.clone()),
                "archive local headers overlap or are malformed",
            ));
        }
        if meta.header_start > cursor {
            if meta.header_start > cd_offset {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "unscannable_archive_member",
                    Some(meta.member_label.clone()),
                    "archive local header lies past Central Directory",
                ));
            }
            let gap = read_range(&mut reader, cursor, meta.header_start, parent_archive)?;
            let label = join_member(parent_archive, "<archive-gap>");
            inspect_payload_bytes(&gap, Some(&label), depth + 1, total_decompressed)?;
        }

        let lfh = read_range(
            &mut reader,
            meta.header_start,
            meta.data_start,
            parent_archive,
        )?;
        if lfh.len() < 30 || &lfh[0..4] != b"PK\x03\x04" {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(meta.member_label.clone()),
                "archive local header signature is invalid",
            ));
        }
        let local_name_len = read_u16(&lfh, 26, true).unwrap_or(0) as usize;
        let local_extra_len = read_u16(&lfh, 28, true).unwrap_or(0) as usize;
        if 30usize
            .saturating_add(local_name_len)
            .saturating_add(local_extra_len)
            != lfh.len()
        {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(meta.member_label.clone()),
                "archive local header variable-field lengths disagree with data offset",
            ));
        }
        if local_name_len > 0 {
            let local_name_bytes = &lfh[30..30 + local_name_len];
            let label = format!("{}#local-name", meta.member_label);
            scan_bytes_in_scope(
                local_name_bytes,
                SecretMatchScope::AllText,
                Some(&label),
                meta.header_start + 30,
                true,
            )?;
            let local_name_str = String::from_utf8_lossy(local_name_bytes);
            let local_segs = normalized_segments(Path::new(local_name_str.as_ref()));
            if is_sensitive_segments(&local_segs) {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "sensitive_path",
                    Some(label),
                    "archive local header name matches a protected secret or credential file",
                ));
            }
            if is_uninspectable_compressed_segments(&local_segs) {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "unsupported_compressed_archive",
                    Some(label),
                    "archive local header name carries an uninspectable compressed archive extension",
                ));
            }
        }
        if local_extra_len > 0 {
            let extra_start = 30 + local_name_len;
            let label = format!("{}#local-extra", meta.member_label);
            scan_bytes_in_scope(
                &lfh[extra_start..],
                SecretMatchScope::AllText,
                Some(&label),
                meta.header_start + extra_start as u64,
                true,
            )?;
        }

        let end = meta.data_start.saturating_add(meta.compressed_size);
        if end > cd_offset {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(meta.member_label.clone()),
                "archive member data extends into or past Central Directory",
            ));
        }
        cursor = end;
    }

    if cd_offset > cursor {
        let gap = read_range(&mut reader, cursor, cd_offset, parent_archive)?;
        let label = join_member(parent_archive, "<archive-gap>");
        if let Some((sig_start, pair_value_ranges)) = find_apk_signing_block(&gap) {
            if sig_start > 0 {
                inspect_payload_bytes(
                    &gap[..sig_start],
                    Some(&label),
                    depth + 1,
                    total_decompressed,
                )?;
            }
            let sig_label = join_member(parent_archive, "<apk-signing-block>");
            // Never allow compressed/archive containers to smuggle secrets inside a spoofed
            // known-ID APK Signing Block pair value (at offset 0 or after an arbitrary prefix)
            // before applying HighConfidenceOnly scanning.
            for (val_start, val_end) in pair_value_ranges {
                let val = &gap[val_start..val_end];
                inspect_embedded_compressed_containers(
                    val,
                    Some(&sig_label),
                    depth + 1,
                    total_decompressed,
                )?;
            }
            scan_bytes_in_scope(
                &gap[sig_start..],
                SecretMatchScope::HighConfidenceOnly,
                Some(&sig_label),
                cursor + sig_start as u64,
                false,
            )?;
        } else {
            inspect_payload_bytes(&gap, Some(&label), depth + 1, total_decompressed)?;
        }
    }

    inspect_central_directory(
        &mut reader,
        cd_offset,
        cd_end,
        entry_count,
        parent_archive,
        depth,
        total_decompressed,
    )?;

    if eocd_pos > cd_end {
        let post_cd = read_range(&mut reader, cd_end, eocd_pos, parent_archive)?;
        if !is_valid_zip64_eocd_metadata(&post_cd, cd_end, archive_offset) {
            let label = join_member(parent_archive, "<archive-gap>");
            inspect_payload_bytes(&post_cd, Some(&label), depth + 1, total_decompressed)?;
        }
    }

    if eocd_end < total_len {
        let trailing = read_range(&mut reader, eocd_end, total_len, parent_archive)?;
        let label = join_member(parent_archive, "<archive-trailing>");
        inspect_payload_bytes(&trailing, Some(&label), depth + 1, total_decompressed)?;
    }

    Ok(true)
}

fn decompress_deflate_strict(
    compressed: &[u8],
    declared_size: u64,
    compressed_size: u64,
    expected_crc: u32,
    member_label: &str,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<Vec<u8>, OutboundUploadViolation> {
    let mut decoder = DeflateDecoder::new(compressed);
    let mut crc = Crc::new();
    let cap = INITIAL_MEMBER_CAP.min(declared_size as usize);
    let mut out = Vec::with_capacity(cap);
    let mut buf = [0u8; 16 * 1024];
    let mut actual_bytes = 0u64;
    let ratio_base = compressed_size.max(1);

    loop {
        let n = decoder.read(&mut buf).map_err(|_| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(member_label.to_owned()),
                "archive member failed deflate decompression during security scan",
            )
        })?;
        if n == 0 {
            break;
        }
        actual_bytes = actual_bytes.saturating_add(n as u64);
        *total_decompressed = total_decompressed.saturating_add(n as u64);
        if actual_bytes > MAX_ARCHIVE_MEMBER_BYTES
            || *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES
            || (actual_bytes >= RATIO_GUARD_MIN_BYTES
                && actual_bytes / ratio_base > MAX_COMPRESSION_RATIO)
        {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_limit_exceeded",
                Some(member_label.to_owned()),
                "archive decompression exceeded safe scan budget",
            ));
        }
        crc.update(&buf[..n]);
        out.extend_from_slice(&buf[..n]);
    }

    if actual_bytes != declared_size || crc.sum() != expected_crc {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "unscannable_archive_member",
            Some(member_label.to_owned()),
            "archive member size or CRC32 mismatch",
        ));
    }

    let trailing_slack = decoder.into_inner();
    if !trailing_slack.is_empty() {
        let slack_label = format!("{member_label}#deflate-slack");
        inspect_payload_bytes(
            trailing_slack,
            Some(&slack_label),
            depth + 1,
            total_decompressed,
        )?;
    }

    Ok(out)
}

fn read_member_bounded<R: Read>(
    entry: &mut R,
    declared_size: u64,
    compressed_size: u64,
    member_label: &str,
    total_decompressed: &mut u64,
) -> Result<Vec<u8>, OutboundUploadViolation> {
    let cap = INITIAL_MEMBER_CAP.min(declared_size as usize);
    let mut out = Vec::with_capacity(cap);
    let mut buf = [0u8; 16 * 1024];
    let mut actual_bytes = 0u64;
    let ratio_base = compressed_size.max(1);
    loop {
        let n = entry.read(&mut buf).map_err(|_| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(member_label.to_owned()),
                "archive member failed decompression during security scan",
            )
        })?;
        if n == 0 {
            break;
        }
        actual_bytes = actual_bytes.saturating_add(n as u64);
        *total_decompressed = total_decompressed.saturating_add(n as u64);
        if actual_bytes > MAX_ARCHIVE_MEMBER_BYTES
            || *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES
            || (actual_bytes >= RATIO_GUARD_MIN_BYTES
                && actual_bytes / ratio_base > MAX_COMPRESSION_RATIO)
        {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_limit_exceeded",
                Some(member_label.to_owned()),
                "archive decompression exceeded safe scan budget",
            ));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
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
    if let Some(format) = detect_uninspectable_compressed_magic(bytes) {
        return Err(unsupported_compressed_magic_violation(
            format,
            archive_member,
        ));
    }
    if try_inspect_zip(
        std::io::Cursor::new(bytes),
        bytes.len() as u64,
        archive_member,
        depth,
        total_decompressed,
    )? {
        return Ok(());
    }
    if try_inspect_gzip(bytes, archive_member, depth, total_decompressed)? {
        return Ok(());
    }
    if try_inspect_tar(bytes, archive_member, depth, total_decompressed)? {
        return Ok(());
    }
    if try_inspect_pdf(bytes, archive_member, depth, total_decompressed)? {
        return Ok(());
    }
    if let Some(layout) = detect_compiled_binary(bytes) {
        if depth >= MAX_ARCHIVE_DEPTH {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_depth_exceeded",
                archive_member.map(str::to_owned),
                "nested binary/archive depth limit exceeded",
            ));
        }
        let mut cursor = 0usize;
        for (start, end) in layout.binary_ranges {
            if start > cursor {
                inspect_payload_bytes(
                    &bytes[cursor..start],
                    archive_member,
                    depth + 1,
                    total_decompressed,
                )?;
            }
            scan_bytes_in_scope(
                &bytes[start..end],
                SecretMatchScope::HighConfidenceOnly,
                archive_member,
                start as u64,
                false,
            )?;
            cursor = end;
        }
        if cursor < bytes.len() {
            inspect_payload_bytes(
                &bytes[cursor..],
                archive_member,
                depth + 1,
                total_decompressed,
            )?;
        }
        return Ok(());
    }
    scan_bytes_in_scope(bytes, SecretMatchScope::AllText, archive_member, 0, true)
}
