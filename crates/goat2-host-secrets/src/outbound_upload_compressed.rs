//! Non-ZIP compressed stream and TAR archive inspection for `outbound_upload_guard`.
//!
//! Security invariants:
//! - Fail-closed refusal (`unsupported_compressed_archive`) on magic bytes for compressed formats
//!   that this crate does not decompress (bzip2, xz, zstd standard/skippable, 7z, lz4
//!   standard/legacy, rar, lzip) — regardless of filename or recursion depth.
//! - Strict RFC 1952 multi-member GZIP inspection using `flate2::bufread::DeflateDecoder`:
//!   validates every member's header (`CM == 8`, reserved flags `0`, optional `FHCRC`) and trailer
//!   (`CRC32`, `ISIZE`), scans `FEXTRA`/`FNAME`/`FCOMMENT` (`FNAME` also checked for sensitive paths
//!   and uninspectable extensions), accumulates ALL consecutive members into a single combined
//!   decompressed stream bounded by per-member/total/cumulative-ratio bomb caps, inspects the
//!   combined stream once via `inspect_payload_bytes`, and routes any non-gzip trailing bytes to
//!   `inspect_payload_bytes`.
//! - Strict pure-Rust POSIX ustar / PAX / GNU TAR inspection: validates 512-byte header checksums,
//!   combines POSIX `ustar\0` `prefix` + `name` (without misreading GNU `ustar ` `atime`/`ctime`),
//!   handles PAX `x`/`g` and GNU `L`/`K` overrides with a 1 MiB metadata cap, fails closed on
//!   sparse/multi-volume/unknown typeflags and non-regular entries carrying payloads, checks both
//!   entry paths and link targets against path/extension denylists, scans all headers/metadata/
//!   alignment padding, inspects regular payloads recursively, consumes all consecutive zero EOF
//!   blocks, and routes any trailing bytes (including leading-NUL skipped offsets) to
//!   `inspect_payload_bytes`.

use std::io::Read;
use std::path::Path;

use flate2::Crc;
use flate2::bufread::DeflateDecoder;
use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::{
    INITIAL_MEMBER_CAP, MAX_ARCHIVE_DEPTH, MAX_ARCHIVE_MEMBER_BYTES, MAX_ARCHIVE_TOTAL_BYTES,
    MAX_COMPRESSION_RATIO, RATIO_GUARD_MIN_BYTES, archive_violation, inspect_payload_bytes,
    join_member,
};
use crate::outbound_upload_guard::{
    OutboundUploadFindingKind, OutboundUploadViolation, scan_bytes_in_scope,
};
use crate::outbound_upload_path::{
    is_sensitive_segments, is_uninspectable_compressed_segments, normalized_segments,
};
pub(crate) use crate::outbound_upload_tar::{has_tar_header, try_inspect_tar};

/// Maximum concatenated RFC 1952 GZIP members allowed in a single stream.
const MAX_GZIP_MEMBERS: usize = 1024;

/// Detects magic bytes of compressed archive formats that cannot be safely inspected here.
/// Returns a short format label when matched.
pub(crate) fn detect_uninspectable_compressed_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 10
        && bytes.starts_with(b"BZh")
        && (b'1'..=b'9').contains(&bytes[3])
        && (&bytes[4..10] == b"\x31\x41\x59\x26\x53\x59"
            || &bytes[4..10] == b"\x17\x72\x45\x38\x50\x90")
    {
        return Some("bzip2");
    }
    if bytes.starts_with(b"\xFD7zXZ\x00") {
        return Some("xz");
    }
    if bytes.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
        || (bytes.len() >= 4
            && (0x50..=0x5F).contains(&bytes[0])
            && bytes[1..4] == [0x2A, 0x4D, 0x18])
    {
        return Some("zstd");
    }
    if bytes.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Some("7z");
    }
    if bytes.starts_with(&[0x04, 0x22, 0x4D, 0x18]) || bytes.starts_with(&[0x02, 0x21, 0x4C, 0x18])
    {
        return Some("lz4");
    }
    if bytes.starts_with(b"Rar!\x1A\x07") {
        return Some("rar");
    }
    if bytes.starts_with(b"LZIP\x01") {
        return Some("lzip");
    }
    None
}

pub(crate) fn unsupported_compressed_magic_violation(
    format: &'static str,
    parent_archive: Option<&str>,
) -> OutboundUploadViolation {
    archive_violation(
        OutboundUploadFindingKind::SensitivePath,
        "unsupported_compressed_archive",
        parent_archive.map(str::to_owned),
        &format!("uninspectable {format} compressed payload cannot be scanned safely"),
    )
}

pub(crate) fn has_gzip_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B
}

/// Scans an opaque signing-block pair value at every offset for embedded compressed/archive
/// containers (uninspectable high-entropy magic, valid RFC 1952 GZIP, valid ZIP, or valid TAR)
/// so a short non-format prefix inside a known-ID APK Signing Block pair cannot hide compressed
/// secrets behind `HighConfidenceOnly` scanning.
pub(crate) fn inspect_embedded_compressed_containers(
    bytes: &[u8],
    parent_archive: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<(), OutboundUploadViolation> {
    if bytes.is_empty() {
        return Ok(());
    }
    // Offset 0: full strict check (including corrupt gzip/zip fail-closed).
    if let Some(format) = detect_uninspectable_compressed_magic(bytes) {
        return Err(unsupported_compressed_magic_violation(
            format,
            parent_archive,
        ));
    }
    if crate::outbound_upload_archive::try_inspect_zip(
        std::io::Cursor::new(bytes),
        bytes.len() as u64,
        parent_archive,
        depth,
        total_decompressed,
    )? {
        return Ok(());
    }
    if try_inspect_gzip(bytes, parent_archive, depth, total_decompressed)? {
        return Ok(());
    }
    if try_inspect_tar(bytes, parent_archive, depth, total_decompressed)? {
        return Ok(());
    }

    // Non-zero offsets inside opaque binary pair values: check for embedded high-entropy
    // uninspectable magic, valid GZIP streams (verified by CRC32+ISIZE), valid ZIPs, or
    // checksum-verified TAR headers. Random signature bytes that collide on short prefixes
    // without valid container framing are ignored to avoid false positives on real APKs.
    let mut i = 1usize;
    while i < bytes.len() {
        let slice = &bytes[i..];
        if let Some(format) = detect_uninspectable_compressed_magic(slice) {
            // For 4-byte zstd/lz4 magics at non-zero offsets inside binary signatures, verify a
            // minimal plausible frame header byte so random signature noise does not collide.
            let plausible = match format {
                "zstd" => slice.len() >= 5 && (slice[0] != 0x28 || (slice[4] & 0x08) == 0),
                "lz4" => slice.len() >= 7 && (slice[0] != 0x04 || (slice[4] & 0xC0) == 0x40),
                _ => true,
            };
            if plausible {
                return Err(unsupported_compressed_magic_violation(
                    format,
                    parent_archive,
                ));
            }
        }
        if slice.len() >= 18
            && slice[0] == 0x1F
            && slice[1] == 0x8B
            && slice[2] == 8
            && (slice[3] & 0xE0) == 0
        {
            match try_inspect_gzip(slice, parent_archive, depth, total_decompressed) {
                Ok(true) => {}
                Ok(false) => {}
                // Ignore corrupt_archive at non-zero offsets (random 3-byte collision in X.509
                // bytes), but propagate real secret/bomb/depth/unsupported findings.
                Err(v) if v.pattern.as_deref() == Some("corrupt_archive") => {}
                Err(v) => return Err(v),
            }
        } else if slice.len() >= 22
            && (slice.starts_with(b"PK\x03\x04") || slice.starts_with(b"PK\x05\x06"))
        {
            match crate::outbound_upload_archive::try_inspect_zip(
                std::io::Cursor::new(slice),
                slice.len() as u64,
                parent_archive,
                depth,
                total_decompressed,
            ) {
                Ok(_) => {}
                Err(v) if v.pattern.as_deref() == Some("corrupt_archive") => {}
                Err(v) => return Err(v),
            }
        } else if slice.len() >= 512 && has_tar_header(&slice[..512]) {
            match try_inspect_tar(slice, parent_archive, depth, total_decompressed) {
                Ok(_) => {}
                Err(v) if v.pattern.as_deref() == Some("corrupt_archive") => {}
                Err(v) => return Err(v),
            }
        }
        i += 1;
    }
    Ok(())
}

pub(crate) fn check_member_path_allowed(
    raw_path: &str,
    member_label: &str,
    detail: &str,
) -> Result<(), OutboundUploadViolation> {
    let segments = normalized_segments(Path::new(raw_path));
    if is_sensitive_segments(&segments) {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "sensitive_path",
            Some(member_label.to_owned()),
            detail,
        ));
    }
    if is_uninspectable_compressed_segments(&segments) {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "unsupported_compressed_archive",
            Some(member_label.to_owned()),
            "archive member carries an uninspectable compressed archive extension",
        ));
    }
    Ok(())
}

/// Inspects an RFC 1952 GZIP stream (including concatenated multi-member streams).
///
/// Returns `Ok(false)` when `bytes` does not start with GZIP magic (`0x1F, 0x8B`).
/// Fails closed on corrupt/truncated headers, bad CRC32/ISIZE, depth/member/size/ratio caps,
/// or secrets in header metadata, combined decompressed stream, or trailing bytes.
pub(crate) fn try_inspect_gzip(
    bytes: &[u8],
    parent_archive: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    if !has_gzip_magic(bytes) {
        return Ok(false);
    }
    if depth >= MAX_ARCHIVE_DEPTH {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "archive_depth_exceeded",
            parent_archive.map(str::to_owned),
            "nested archive depth limit exceeded",
        ));
    }

    let mut combined = Vec::with_capacity(INITIAL_MEMBER_CAP.min(bytes.len().saturating_mul(2)));
    let mut cursor = 0usize;
    let mut member_idx = 0usize;
    let mut valid_members = 0usize;
    let mut cumulative_in = 0u64;
    let mut cumulative_out = 0u64;
    let mut corrupt_after_valid: Option<OutboundUploadViolation> = None;

    while cursor < bytes.len() && has_gzip_magic(&bytes[cursor..]) {
        member_idx += 1;
        if member_idx > MAX_GZIP_MEMBERS {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_entry_limit_exceeded",
                parent_archive.map(str::to_owned),
                "gzip member count limit exceeded",
            ));
        }
        let member_start = cursor;
        let corrupt = |detail: &str| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                detail,
            )
        };
        macro_rules! fail_corrupt {
            ($detail:expr) => {{
                let err = corrupt($detail);
                if valid_members > 0 {
                    corrupt_after_valid = Some(err);
                    break;
                }
                return Err(err);
            }};
        }
        if bytes.len() - member_start < 18 {
            fail_corrupt!("truncated gzip stream cannot be scanned safely");
        }
        let cm = bytes[member_start + 2];
        let flg = bytes[member_start + 3];
        if cm != 8 || (flg & 0xE0) != 0 {
            fail_corrupt!("unsupported or malformed gzip header");
        }
        let mut pos = member_start + 10;

        // FEXTRA (bit 2)
        if (flg & 0x04) != 0 {
            if pos + 2 > bytes.len() {
                fail_corrupt!("truncated gzip FEXTRA length");
            }
            let xlen = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            if pos.checked_add(xlen).is_none_or(|end| end > bytes.len()) {
                fail_corrupt!("truncated gzip FEXTRA field");
            }
            let extra = &bytes[pos..pos + xlen];
            if !extra.is_empty() {
                let label = join_member(parent_archive, &format!("<gzip #{member_idx}-extra>"));
                scan_bytes_in_scope(extra, SecretMatchScope::AllText, Some(&label), 0, true)?;
            }
            pos += xlen;
        }

        // FNAME (bit 3): zero-terminated original filename
        if (flg & 0x08) != 0 {
            let Some(nul_rel) = bytes[pos..].iter().position(|&b| b == 0) else {
                fail_corrupt!("unterminated gzip FNAME header");
            };
            let fname_bytes = &bytes[pos..pos + nul_rel];
            if !fname_bytes.is_empty() {
                let label = join_member(parent_archive, &format!("<gzip #{member_idx}-fname>"));
                scan_bytes_in_scope(
                    fname_bytes,
                    SecretMatchScope::AllText,
                    Some(&label),
                    0,
                    true,
                )?;
                let fname = String::from_utf8_lossy(fname_bytes);
                check_member_path_allowed(
                    &fname,
                    &label,
                    "gzip FNAME header matches a protected secret or credential path",
                )?;
            }
            pos += nul_rel + 1;
        }

        // FCOMMENT (bit 4): zero-terminated comment
        if (flg & 0x10) != 0 {
            let Some(nul_rel) = bytes[pos..].iter().position(|&b| b == 0) else {
                fail_corrupt!("unterminated gzip FCOMMENT header");
            };
            let comment_bytes = &bytes[pos..pos + nul_rel];
            if !comment_bytes.is_empty() {
                let label = join_member(parent_archive, &format!("<gzip #{member_idx}-comment>"));
                scan_bytes_in_scope(
                    comment_bytes,
                    SecretMatchScope::AllText,
                    Some(&label),
                    0,
                    true,
                )?;
            }
            pos += nul_rel + 1;
        }

        // FHCRC (bit 1): lower 16 bits of CRC32 of header bytes before FHCRC
        if (flg & 0x02) != 0 {
            if pos + 2 > bytes.len() {
                fail_corrupt!("truncated gzip FHCRC field");
            }
            let expected_hcrc = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
            let mut hcrc = Crc::new();
            hcrc.update(&bytes[member_start..pos]);
            if (hcrc.sum() as u16) != expected_hcrc {
                fail_corrupt!("gzip header CRC16 mismatch");
            }
            pos += 2;
        }

        if pos + 8 > bytes.len() {
            fail_corrupt!("truncated gzip deflate payload");
        }

        let deflate_input = &bytes[pos..];
        let mut decoder = DeflateDecoder::new(deflate_input);
        let mut crc = Crc::new();
        let mut buf = [0u8; 16 * 1024];
        let mut member_out = 0u64;
        let mut member_buf = Vec::new();
        let mut deflate_failed = false;

        loop {
            let n = match decoder.read(&mut buf) {
                Ok(n) => n,
                Err(_) => {
                    deflate_failed = true;
                    break;
                }
            };
            if n == 0 {
                break;
            }
            member_out = member_out.saturating_add(n as u64);
            cumulative_out = cumulative_out.saturating_add(n as u64);
            *total_decompressed = total_decompressed.saturating_add(n as u64);
            let consumed_so_far = cumulative_in.saturating_add(decoder.total_in()).max(1);
            if cumulative_out > MAX_ARCHIVE_MEMBER_BYTES
                || *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES
                || (cumulative_out >= RATIO_GUARD_MIN_BYTES
                    && cumulative_out / consumed_so_far > MAX_COMPRESSION_RATIO)
            {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "archive_limit_exceeded",
                    parent_archive.map(str::to_owned),
                    "gzip decompression exceeded safe scan budget",
                ));
            }
            crc.update(&buf[..n]);
            member_buf.extend_from_slice(&buf[..n]);
        }
        if deflate_failed {
            if !member_buf.is_empty() {
                combined.extend_from_slice(&member_buf);
                let gzip_label = join_member(parent_archive, "<gzip>");
                inspect_payload_bytes(&combined, Some(&gzip_label), depth + 1, total_decompressed)?;
            }
            fail_corrupt!("gzip stream failed deflate decompression during security scan");
        }

        let consumed_deflate = decoder.total_in() as usize;
        let remaining = decoder.into_inner();
        let trailer_start = pos
            .checked_add(consumed_deflate)
            .filter(|&t| bytes.len().saturating_sub(t) == remaining.len())
            .unwrap_or_else(|| bytes.len().saturating_sub(remaining.len()));

        if remaining.len() < 8 {
            if !member_buf.is_empty() {
                combined.extend_from_slice(&member_buf);
                let gzip_label = join_member(parent_archive, "<gzip>");
                inspect_payload_bytes(&combined, Some(&gzip_label), depth + 1, total_decompressed)?;
            }
            fail_corrupt!("truncated gzip trailer");
        }
        let expected_crc =
            u32::from_le_bytes([remaining[0], remaining[1], remaining[2], remaining[3]]);
        let expected_isize =
            u32::from_le_bytes([remaining[4], remaining[5], remaining[6], remaining[7]]);
        if crc.sum() != expected_crc || (member_out as u32) != expected_isize {
            // Even when a member's trailer CRC32/ISIZE is intentionally corrupted, streaming
            // decoders emit plaintext before checking the trailer; always inspect decompressed
            // output before failing with `corrupt_archive`.
            if !member_buf.is_empty() {
                combined.extend_from_slice(&member_buf);
                let gzip_label = join_member(parent_archive, "<gzip>");
                inspect_payload_bytes(&combined, Some(&gzip_label), depth + 1, total_decompressed)?;
            }
            fail_corrupt!("gzip CRC32 or ISIZE trailer mismatch");
        }

        combined.extend_from_slice(&member_buf);
        valid_members += 1;
        let member_end = trailer_start + 8;
        cumulative_in = cumulative_in.saturating_add((member_end - member_start) as u64);
        if cumulative_out >= RATIO_GUARD_MIN_BYTES
            && cumulative_out / cumulative_in.max(1) > MAX_COMPRESSION_RATIO
        {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_limit_exceeded",
                parent_archive.map(str::to_owned),
                "gzip cumulative compression ratio exceeded safe scan budget",
            ));
        }
        cursor = member_end;
    }

    // Always inspect all validated decompressed member bytes BEFORE reporting a trailing corrupt
    // member, so `valid_gzip(secret) + truncated_gzip_magic` never hides a secret behind
    // `corrupt_archive`.
    let gzip_label = join_member(parent_archive, "<gzip>");
    inspect_payload_bytes(&combined, Some(&gzip_label), depth + 1, total_decompressed)?;

    if let Some(err) = corrupt_after_valid {
        return Err(err);
    }

    if cursor < bytes.len() {
        let trailing_label = join_member(parent_archive, "<gzip-trailing>");
        inspect_payload_bytes(
            &bytes[cursor..],
            Some(&trailing_label),
            depth + 1,
            total_decompressed,
        )?;
    }

    Ok(true)
}

#[cfg(test)]
#[path = "outbound_upload_compressed_tests.rs"]
mod tests;
