//! Pure-Rust POSIX ustar / PAX / GNU / v7 TAR archive inspection for `outbound_upload_guard`.
//!
//! Security invariants:
//! - Validates 512-byte header checksums (unsigned and signed legacy), combines POSIX `ustar\0` +
//!   `00` `prefix` + `name` (without misreading GNU `ustar ` `atime`/`ctime`), handles PAX `x`/`g`
//!   and GNU `L`/`K` overrides with a 1 MiB metadata cap, fails closed on sparse/multi-volume/
//!   unknown typeflags and non-regular entries carrying payloads, checks both entry paths and link
//!   targets against path/extension denylists, scans all headers/metadata/alignment padding,
//!   inspects regular payloads recursively, consumes all consecutive zero EOF blocks, and routes
//!   any trailing bytes (including leading-NUL skipped offsets) to `inspect_payload_bytes`.

use std::path::Path;

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::{
    MAX_ARCHIVE_DEPTH, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_MEMBER_BYTES, archive_violation,
    inspect_payload_bytes, join_member,
};
use crate::outbound_upload_compressed::check_member_path_allowed;
use crate::outbound_upload_guard::{
    OutboundUploadFindingKind, OutboundUploadViolation, scan_bytes_in_scope,
};
use crate::outbound_upload_path::{
    detect_archive_goat_data_roots, is_sensitive_under_archive_roots, normalized_segments,
};

/// Maximum byte size allowed for TAR PAX (`x`/`g`) or GNU (`L`/`K`) metadata payloads (1 MiB).
const MAX_TAR_META_BYTES: u64 = 1024 * 1024;

fn is_all_zero(block: &[u8]) -> bool {
    block.iter().all(|&b| b == 0)
}

fn trim_nul(bytes: &[u8]) -> &[u8] {
    match bytes.iter().position(|&b| b == 0) {
        Some(pos) => &bytes[..pos],
        None => bytes,
    }
}

fn parse_tar_octal(field: &[u8]) -> Option<u64> {
    let trimmed = trim_nul(field);
    let mut start = 0usize;
    let mut end = trimmed.len();
    while start < end && trimmed[start] == b' ' {
        start += 1;
    }
    while end > start && trimmed[end - 1] == b' ' {
        end -= 1;
    }
    if start == end {
        return Some(0);
    }
    let mut val = 0u64;
    for &b in &trimmed[start..end] {
        if !(b'0'..=b'7').contains(&b) {
            return None;
        }
        val = val.checked_mul(8)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(val)
}

/// Parses a TAR size field supporting standard octal and GNU positive base-256 (`0x80`).
/// Returns `None` on malformed octal, overflow, or negative base-256 (`0xFF`).
fn parse_tar_size(field: &[u8]) -> Option<u64> {
    let first = *field.first()?;
    if (first & 0x80) != 0 {
        if first == 0xFF {
            // Negative base-256 size is invalid for file length.
            return None;
        }
        let mut val = u64::from(first & 0x7F);
        for &b in &field[1..] {
            if val > (u64::MAX >> 8) {
                return None;
            }
            val = (val << 8) | u64::from(b);
        }
        return Some(val);
    }
    parse_tar_octal(field)
}

fn verify_tar_header_checksum(block: &[u8]) -> bool {
    if block.len() < 512 || is_all_zero(block) {
        return false;
    }
    let Some(expected) = parse_tar_octal(&block[148..156]) else {
        return false;
    };
    let mut unsigned_sum: u64 = 0;
    let mut signed_sum: i64 = 0;
    for (idx, &b) in block[..512].iter().enumerate() {
        let effective = if (148..156).contains(&idx) { b' ' } else { b };
        unsigned_sum += u64::from(effective);
        signed_sum += i64::from(effective as i8);
    }
    expected == unsigned_sum || (signed_sum >= 0 && expected == signed_sum as u64)
}

/// Returns `true` when `block` (at least 512 bytes) is a valid POSIX ustar, GNU, or v7 TAR header.
pub(crate) fn has_tar_header(block: &[u8]) -> bool {
    if block.len() < 512 || !verify_tar_header_checksum(block) {
        return false;
    }
    let magic = &block[257..263];
    if magic == b"ustar\0" || magic == b"ustar " {
        return true;
    }
    // Legacy v7 TAR: checksum already verified (< 10^-12 collision on arbitrary data).
    // Require non-empty name free of ASCII control chars (< 0x20) and valid octal or base-256 size
    // (including negative 0xFF so malformed base-256 still enters TAR path and fails closed).
    let name = trim_nul(&block[0..100]);
    if name.is_empty() || name.iter().any(|&b| b < 0x20) {
        return false;
    }
    block[124] == 0xFF || parse_tar_size(&block[124..136]).is_some()
}

#[derive(Default, Clone)]
struct PaxOverrides {
    path: Option<String>,
    linkpath: Option<String>,
    size: Option<u64>,
}

fn parse_pax_records(
    payload: &[u8],
    target: &mut PaxOverrides,
    parent_archive: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    let mut pos = 0usize;
    while pos < payload.len() {
        let Some(sp_rel) = payload[pos..].iter().position(|&b| b == b' ') else {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "malformed TAR PAX extended header record",
            ));
        };
        let len_str = std::str::from_utf8(&payload[pos..pos + sp_rel]).map_err(|_| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "non-UTF8 TAR PAX record length",
            )
        })?;
        let rec_len: usize = len_str.parse().map_err(|_| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "invalid TAR PAX record length",
            )
        })?;
        if rec_len <= sp_rel + 2 || pos.checked_add(rec_len).is_none_or(|e| e > payload.len()) {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "truncated or out-of-bounds TAR PAX record",
            ));
        }
        let rec = &payload[pos + sp_rel + 1..pos + rec_len];
        if !rec.ends_with(b"\n") {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "TAR PAX record missing trailing newline",
            ));
        }
        let body = &rec[..rec.len() - 1];
        let Some(eq_pos) = body.iter().position(|&b| b == b'=') else {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "TAR PAX record missing `=` separator",
            ));
        };
        let key = &body[..eq_pos];
        let val = &body[eq_pos + 1..];
        if key.starts_with(b"GNU.sparse.") {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                parent_archive.map(str::to_owned),
                "GNU sparse TAR archive member cannot be scanned safely",
            ));
        }
        if key == b"path" {
            target.path = Some(String::from_utf8_lossy(trim_nul(val)).into_owned());
        } else if key == b"linkpath" {
            target.linkpath = Some(String::from_utf8_lossy(trim_nul(val)).into_owned());
        } else if key == b"size" {
            let size_str = std::str::from_utf8(val).map_err(|_| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "corrupt_archive",
                    parent_archive.map(str::to_owned),
                    "non-UTF8 TAR PAX size override",
                )
            })?;
            let parsed = size_str.parse::<u64>().map_err(|_| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "corrupt_archive",
                    parent_archive.map(str::to_owned),
                    "invalid or negative TAR PAX size override",
                )
            })?;
            target.size = Some(parsed);
        }
        pos += rec_len;
    }
    Ok(())
}

/// Inspects a POSIX ustar / PAX / GNU / v7 TAR archive in memory.
pub(crate) fn try_inspect_tar(
    bytes: &[u8],
    parent_archive: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    if bytes.len() < 512 || !has_tar_header(&bytes[..512]) {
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

    let mut cursor = 0usize;
    let mut entry_count = 0usize;
    let mut member_segments_all: Vec<(String, Vec<String>)> = Vec::new();
    let mut global_pax = PaxOverrides::default();
    let mut next_pax: Option<PaxOverrides> = None;
    let mut next_gnu_longname: Option<String> = None;
    let mut next_gnu_longlink: Option<String> = None;

    while cursor < bytes.len() {
        if bytes.len() - cursor < 512 {
            // Unaligned trailing bytes after a valid TAR stream.
            break;
        }
        let header = &bytes[cursor..cursor + 512];
        if is_all_zero(header) {
            // Consume ALL consecutive all-zero 512-byte EOF padding blocks (standard tar pads to 10 KiB).
            while cursor + 512 <= bytes.len() && is_all_zero(&bytes[cursor..cursor + 512]) {
                cursor += 512;
            }
            break;
        }
        if !verify_tar_header_checksum(header) {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "corrupt TAR entry header checksum",
            ));
        }

        entry_count += 1;
        if entry_count > MAX_ARCHIVE_ENTRIES {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_entry_limit_exceeded",
                parent_archive.map(str::to_owned),
                "TAR archive entry count limit exceeded",
            ));
        }

        let hdr_label = join_member(parent_archive, &format!("<tar #{entry_count}-header>"));
        scan_bytes_in_scope(
            header,
            SecretMatchScope::AllText,
            Some(&hdr_label),
            cursor as u64,
            true,
        )?;

        let header_size = parse_tar_size(&header[124..136]).ok_or_else(|| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                parent_archive.map(str::to_owned),
                "malformed TAR entry size field",
            )
        })?;
        let typeflag = header[156];
        let data_start = cursor + 512;

        // Metadata entries (`x`, `g`, `L`, `K`) do not consume pending entry overrides.
        if matches!(typeflag, b'x' | b'g' | b'L' | b'K') {
            if header_size > MAX_TAR_META_BYTES {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "archive_limit_exceeded",
                    parent_archive.map(str::to_owned),
                    "TAR extended metadata entry exceeds safe scan limit",
                ));
            }
            let size_usize = usize::try_from(header_size).map_err(|_| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "archive_limit_exceeded",
                    parent_archive.map(str::to_owned),
                    "TAR extended metadata size overflow",
                )
            })?;
            let data_end = data_start.checked_add(size_usize).ok_or_else(|| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "corrupt_archive",
                    parent_archive.map(str::to_owned),
                    "TAR extended metadata bounds overflow",
                )
            })?;
            let padded_len = (size_usize + 511) & !511;
            let next_pos = data_start.checked_add(padded_len).ok_or_else(|| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "corrupt_archive",
                    parent_archive.map(str::to_owned),
                    "TAR extended metadata padding overflow",
                )
            })?;
            if next_pos > bytes.len() {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "corrupt_archive",
                    parent_archive.map(str::to_owned),
                    "truncated TAR extended metadata entry",
                ));
            }
            let meta_payload = &bytes[data_start..data_end];
            let meta_label = join_member(parent_archive, &format!("<tar #{entry_count}-meta>"));
            scan_bytes_in_scope(
                meta_payload,
                SecretMatchScope::AllText,
                Some(&meta_label),
                data_start as u64,
                true,
            )?;
            if data_end < next_pos {
                let pad_label = join_member(parent_archive, &format!("<tar #{entry_count}-pad>"));
                scan_bytes_in_scope(
                    &bytes[data_end..next_pos],
                    SecretMatchScope::AllText,
                    Some(&pad_label),
                    data_end as u64,
                    true,
                )?;
            }
            match typeflag {
                b'x' => {
                    let mut overrides = next_pax.take().unwrap_or_default();
                    parse_pax_records(meta_payload, &mut overrides, parent_archive)?;
                    next_pax = Some(overrides);
                }
                b'g' => {
                    parse_pax_records(meta_payload, &mut global_pax, parent_archive)?;
                }
                b'L' => {
                    next_gnu_longname =
                        Some(String::from_utf8_lossy(trim_nul(meta_payload)).into_owned());
                }
                b'K' => {
                    next_gnu_longlink =
                        Some(String::from_utf8_lossy(trim_nul(meta_payload)).into_owned());
                }
                _ => {}
            }
            cursor = next_pos;
            continue;
        }

        // Only allow standard regular/contiguous/link/dir/special typeflags; fail closed on sparse,
        // multi-volume, Solaris, or unknown vendor typeflags.
        let is_regular = matches!(typeflag, 0 | b'0' | b'7');
        let is_non_regular_known = matches!(typeflag, b'1'..=b'6');
        if !is_regular && !is_non_regular_known {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                parent_archive.map(str::to_owned),
                "unsupported TAR entry typeflag cannot be scanned safely",
            ));
        }

        let pax_local = next_pax.take();
        let gnu_name = next_gnu_longname.take();
        let gnu_link = next_gnu_longlink.take();

        let base_name = String::from_utf8_lossy(trim_nul(&header[0..100])).into_owned();
        // Only POSIX `ustar\0` + `00` uses bytes `345..500` as path prefix; GNU old-format
        // `ustar ` stores atime/ctime in `345..369`.
        let is_posix_ustar = &header[257..263] == b"ustar\0" && &header[263..265] == b"00";
        let header_path = if is_posix_ustar {
            let prefix = String::from_utf8_lossy(trim_nul(&header[345..500]));
            if prefix.is_empty() {
                base_name
            } else {
                format!("{prefix}/{base_name}")
            }
        } else {
            base_name
        };
        let header_link = String::from_utf8_lossy(trim_nul(&header[157..257])).into_owned();

        let resolved_path = pax_local
            .as_ref()
            .and_then(|p| p.path.clone())
            .or(gnu_name)
            .or_else(|| global_pax.path.clone())
            .unwrap_or(header_path);
        let resolved_link = pax_local
            .as_ref()
            .and_then(|p| p.linkpath.clone())
            .or(gnu_link)
            .or_else(|| global_pax.linkpath.clone())
            .unwrap_or(header_link);
        let effective_size = pax_local
            .as_ref()
            .and_then(|p| p.size)
            .or(global_pax.size)
            .unwrap_or(header_size);

        let member_label = join_member(parent_archive, &resolved_path);
        check_member_path_allowed(
            &resolved_path,
            &member_label,
            "TAR archive member path matches a protected secret or credential file",
        )?;
        member_segments_all.push((
            member_label.clone(),
            normalized_segments(Path::new(&resolved_path)),
        ));
        if !resolved_link.is_empty() {
            check_member_path_allowed(
                &resolved_link,
                &member_label,
                "TAR archive link target matches a protected secret or credential file",
            )?;
        }

        if is_non_regular_known && effective_size > 0 {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                Some(member_label),
                "non-regular TAR entry carries unexpected payload bytes",
            ));
        }
        if effective_size > MAX_ARCHIVE_MEMBER_BYTES {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_limit_exceeded",
                Some(member_label),
                "TAR archive member exceeds safe scan limit",
            ));
        }

        let size_usize = usize::try_from(effective_size).map_err(|_| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "archive_limit_exceeded",
                Some(member_label.clone()),
                "TAR archive member size overflow",
            )
        })?;
        let data_end = data_start.checked_add(size_usize).ok_or_else(|| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                Some(member_label.clone()),
                "TAR archive member bounds overflow",
            )
        })?;
        let padded_len = size_usize
            .checked_add(511)
            .map(|v| v & !511)
            .ok_or_else(|| {
                archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "corrupt_archive",
                    Some(member_label.clone()),
                    "TAR archive member padding overflow",
                )
            })?;
        let next_pos = data_start.checked_add(padded_len).ok_or_else(|| {
            archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                Some(member_label.clone()),
                "TAR archive member next offset overflow",
            )
        })?;
        if next_pos > bytes.len() {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "corrupt_archive",
                Some(member_label),
                "truncated TAR archive member payload",
            ));
        }

        if is_regular && size_usize > 0 {
            inspect_payload_bytes(
                &bytes[data_start..data_end],
                Some(&member_label),
                depth + 1,
                total_decompressed,
            )?;
        }
        if data_end < next_pos {
            let pad_label = format!("{member_label}#tar-pad");
            scan_bytes_in_scope(
                &bytes[data_end..next_pos],
                SecretMatchScope::AllText,
                Some(&pad_label),
                data_end as u64,
                true,
            )?;
        }

        cursor = next_pos;
    }

    // Archive-level GOAT data-root detection (catches unlisted files inside `custom-data/pen/*`
    // or `custom-data/mesh/*` when a custom GOAT data folder is archived into a TAR).
    let seg_only: Vec<Vec<String>> = member_segments_all.iter().map(|(_, s)| s.clone()).collect();
    let archive_roots = detect_archive_goat_data_roots(&seg_only);
    if !archive_roots.is_empty() {
        for (label, segs) in &member_segments_all {
            if is_sensitive_under_archive_roots(segs, &archive_roots) {
                return Err(archive_violation(
                    OutboundUploadFindingKind::SensitivePath,
                    "sensitive_path",
                    Some(label.clone()),
                    "TAR archive member lies inside a protected GOAT data-folder store",
                ));
            }
        }
    }

    if cursor < bytes.len() {
        let trailing = &bytes[cursor..];
        let trailing_label = join_member(parent_archive, "<tar-trailing>");
        inspect_payload_bytes(
            trailing,
            Some(&trailing_label),
            depth + 1,
            total_decompressed,
        )?;
        // If non-zero trailing bytes start with leading NUL padding (not Wasm `\0asm`), also
        // inspect from the first non-zero byte so NUL-prefixed polyglots cannot evade magic checks.
        if trailing.starts_with(&[0])
            && !trailing.starts_with(b"\0asm")
            && let Some(first_nz) = trailing.iter().position(|&b| b != 0)
        {
            inspect_payload_bytes(
                &trailing[first_nz..],
                Some(&trailing_label),
                depth + 1,
                total_decompressed,
            )?;
        }
    }

    Ok(true)
}
