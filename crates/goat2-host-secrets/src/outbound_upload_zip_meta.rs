//! ZIP container metadata inspection helpers (EOCD, ZIP64, Central Directory extra/slack,
//! and Android APK Signing Block v2/v3 structural validation) for `outbound_upload_archive`.

use std::io::{Read, Seek, SeekFrom};

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::{
    MAX_ARCHIVE_MEMBER_BYTES, archive_violation, inspect_payload_bytes, join_member, read_range,
};
use crate::outbound_upload_binary::{read_u16, read_u32, read_u64};
use crate::outbound_upload_guard::{
    OutboundUploadFindingKind, OutboundUploadViolation, scan_bytes_in_scope,
};

/// EOCD search tail window (22-byte EOCD + 65535-byte max comment).
const EOCD_SEARCH_WINDOW: u64 = 65_557;
const APK_SIG_BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";

/// Known Android APK Signing Block pair IDs (AOSP apksig specification).
fn is_known_apk_sig_pair_id(pair_id: u32) -> bool {
    matches!(
        pair_id,
        0x7109_871A // APK Signature Scheme v2
            | 0xF053_68C0 // APK Signature Scheme v3
            | 0x1B93_AD61 // APK Signature Scheme v3.1
            | 0x4272_6577 // Verity padding block (must be all zeros)
            | 0x504B_4453 // Dependency metadata
            | 0x6DFF_800D // Source stamp v1
            | 0x2B09_189E // Source stamp v2
            | 0x7177_7777 // Play Frost / metadata
    )
}

/// Checks whether `gap` ends with a structurally validated Android APK Signing Block v2/v3
/// (`APK Sig Block 42`, matching leading/trailing sizes, exact ID-value pair framing with known
/// AOSP pair IDs, and all-zero verity padding). Returns `(block_start, pair_value_ranges)` within
/// `gap` so callers can inspect every non-padding pair value for embedded compressed/archive
/// containers before applying `HighConfidenceOnly` scanning.
pub(crate) fn find_apk_signing_block(gap: &[u8]) -> Option<(usize, Vec<(usize, usize)>)> {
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
    if size_header != size_trailer {
        return None;
    }
    let pairs_start = block_start + 8;
    let pairs_end = gap.len() - 24;
    let mut cursor = pairs_start;
    let mut pair_count = 0usize;
    let mut value_ranges = Vec::new();
    while cursor < pairs_end {
        if cursor.checked_add(12)? > pairs_end {
            return None;
        }
        let pair_len = usize::try_from(read_u64(gap, cursor, true)?).ok()?;
        if pair_len < 4 {
            return None;
        }
        let pair_end = cursor.checked_add(8)?.checked_add(pair_len)?;
        if pair_end > pairs_end {
            return None;
        }
        let pair_id = read_u32(gap, cursor + 8, true)?;
        if !is_known_apk_sig_pair_id(pair_id) {
            return None;
        }
        let val_start = cursor + 12;
        if pair_id == 0x4272_6577 {
            if gap[val_start..pair_end].iter().any(|&b| b != 0) {
                return None;
            }
        } else if val_start < pair_end {
            value_ranges.push((val_start, pair_end));
        }
        cursor = pair_end;
        pair_count += 1;
    }
    (pair_count > 0 && cursor == pairs_end).then_some((block_start, value_ranges))
}

/// Returns `true` only when `post_cd` is an exact, fixed-size 76-byte ZIP64 EOCD Record
/// (`PK\x06\x06`, `size_of_record == 44`, no extensible data sector) immediately followed by a
/// 20-byte ZIP64 EOCD Locator (`PK\x06\x07`) whose relative offset points to `cd_end - archive_offset`.
pub(crate) fn is_valid_zip64_eocd_metadata(
    post_cd: &[u8],
    cd_end: u64,
    archive_offset: u64,
) -> bool {
    if post_cd.len() != 76 {
        return false;
    }
    if &post_cd[0..4] != b"PK\x06\x06" || &post_cd[56..60] != b"PK\x06\x07" {
        return false;
    }
    let Some(record_size) = read_u64(post_cd, 4, true) else {
        return false;
    };
    let Some(locator_rel_off) = read_u64(post_cd, 64, true) else {
        return false;
    };
    record_size == 44 && archive_offset.checked_add(locator_rel_off) == Some(cd_end)
}

/// Quick check whether the tail of `reader` contains a ZIP EOCD signature (`PK\x05\x06`).
pub(crate) fn tail_has_eocd<R: Read + Seek>(reader: &mut R, total_len: u64) -> bool {
    if total_len < 22 {
        return false;
    }
    let search_start = total_len.saturating_sub(EOCD_SEARCH_WINDOW);
    let search_len = (total_len - search_start) as usize;
    if reader.seek(SeekFrom::Start(search_start)).is_err() {
        return false;
    }
    let mut tail = vec![0u8; search_len];
    if reader.read_exact(&mut tail).is_err() {
        return false;
    }
    tail.windows(4).any(|w| w == b"PK\x05\x06")
}

/// Inspects every Central Directory header's extra field and any trailing CD slack bytes.
pub(crate) fn inspect_central_directory<R: Read + Seek>(
    reader: &mut R,
    cd_offset: u64,
    cd_end: u64,
    expected_entries: usize,
    parent_archive: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<(), OutboundUploadViolation> {
    if cd_end < cd_offset {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "unscannable_archive_member",
            parent_archive.map(str::to_owned),
            "archive Central Directory bounds are invalid",
        ));
    }
    if cd_end == cd_offset {
        return Ok(());
    }
    if cd_end.saturating_sub(cd_offset) > MAX_ARCHIVE_MEMBER_BYTES {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "archive_limit_exceeded",
            parent_archive.map(str::to_owned),
            "archive Central Directory exceeds safe scan limit",
        ));
    }
    let cd = read_range(reader, cd_offset, cd_end, parent_archive)?;
    let mut cursor = 0usize;
    let mut parsed = 0usize;
    while cursor + 46 <= cd.len() && &cd[cursor..cursor + 4] == b"PK\x01\x02" {
        let name_len = read_u16(&cd, cursor + 28, true).unwrap_or(0) as usize;
        let extra_len = read_u16(&cd, cursor + 30, true).unwrap_or(0) as usize;
        let comment_len = read_u16(&cd, cursor + 32, true).unwrap_or(0) as usize;
        let entry_end = cursor
            .saturating_add(46)
            .saturating_add(name_len)
            .saturating_add(extra_len)
            .saturating_add(comment_len);
        if entry_end > cd.len() {
            return Err(archive_violation(
                OutboundUploadFindingKind::SensitivePath,
                "unscannable_archive_member",
                parent_archive.map(str::to_owned),
                "archive Central Directory entry is truncated",
            ));
        }
        if extra_len > 0 {
            let extra_start = cursor + 46 + name_len;
            let member_name = String::from_utf8_lossy(&cd[cursor + 46..extra_start]);
            let label = format!("{}#cd-extra", join_member(parent_archive, &member_name));
            scan_bytes_in_scope(
                &cd[extra_start..extra_start + extra_len],
                SecretMatchScope::AllText,
                Some(&label),
                cd_offset + extra_start as u64,
                true,
            )?;
        }
        cursor = entry_end;
        parsed += 1;
    }
    if parsed != expected_entries {
        return Err(archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "unscannable_archive_member",
            parent_archive.map(str::to_owned),
            "archive Central Directory entry count disagrees with parsed archive",
        ));
    }
    if cursor < cd.len() {
        let label = join_member(parent_archive, "<cd-slack>");
        inspect_payload_bytes(&cd[cursor..], Some(&label), depth + 1, total_decompressed)?;
    }
    Ok(())
}

/// Locates and validates the ZIP End of Central Directory (and ZIP64 EOCD record when sentinel
/// values are present), returning `(cd_offset, cd_end, eocd_pos, eocd_end)`. Fails closed on
/// missing or inconsistent EOCD metadata so no trailing/gap checks can be silently skipped.
pub(crate) fn locate_eocd_and_cd<R: Read + Seek>(
    reader: &mut R,
    total_len: u64,
    archive_offset: u64,
    expected_comment: &[u8],
    expected_entries: usize,
    parent_archive: Option<&str>,
) -> Result<(u64, u64, u64, u64), OutboundUploadViolation> {
    let fail = || {
        archive_violation(
            OutboundUploadFindingKind::SensitivePath,
            "unscannable_archive_member",
            parent_archive.map(str::to_owned),
            "archive End of Central Directory could not be validated safely",
        )
    };
    if total_len < 22 {
        return Err(fail());
    }
    let search_start = total_len.saturating_sub(EOCD_SEARCH_WINDOW);
    let search_len = (total_len - search_start) as usize;
    reader
        .seek(SeekFrom::Start(search_start))
        .map_err(|_| fail())?;
    let mut tail = vec![0u8; search_len];
    reader.read_exact(&mut tail).map_err(|_| fail())?;

    let mut pos = tail.len().checked_sub(22).ok_or_else(fail)?;
    loop {
        if &tail[pos..pos + 4] == b"PK\x05\x06"
            && let Some(comment_len) = read_u16(&tail, pos + 20, true).map(u64::from)
        {
            let eocd_pos = search_start + pos as u64;
            let comment_end = pos + 22 + comment_len as usize;
            if comment_end <= tail.len()
                && &tail[pos + 22..comment_end] == expected_comment
                && let (Some(total_entries_raw), Some(cd_size_raw), Some(cd_off_raw)) = (
                    read_u16(&tail, pos + 10, true),
                    read_u32(&tail, pos + 12, true),
                    read_u32(&tail, pos + 16, true),
                )
            {
                let eocd_end = eocd_pos + 22 + comment_len;
                let needs_zip64 = cd_off_raw == u32::MAX
                    || cd_size_raw == u32::MAX
                    || total_entries_raw == u16::MAX;
                let resolved = if needs_zip64 {
                    resolve_zip64_cd(reader, eocd_pos, archive_offset, expected_entries)
                } else if usize::from(total_entries_raw) == expected_entries {
                    archive_offset
                        .checked_add(u64::from(cd_off_raw))
                        .and_then(|off| {
                            off.checked_add(u64::from(cd_size_raw))
                                .map(|end| (off, end))
                        })
                } else {
                    None
                };
                if let Some((cd_offset, cd_end)) = resolved
                    && cd_end <= eocd_pos
                {
                    return Ok((cd_offset, cd_end, eocd_pos, eocd_end));
                }
            }
        }
        if pos == 0 {
            break;
        }
        pos -= 1;
    }
    Err(fail())
}

fn resolve_zip64_cd<R: Read + Seek>(
    reader: &mut R,
    eocd_pos: u64,
    archive_offset: u64,
    expected_entries: usize,
) -> Option<(u64, u64)> {
    let locator_pos = eocd_pos.checked_sub(20)?;
    reader.seek(SeekFrom::Start(locator_pos)).ok()?;
    let mut locator = [0u8; 20];
    reader.read_exact(&mut locator).ok()?;
    if &locator[0..4] != b"PK\x06\x07" {
        return None;
    }
    let rel_z64_eocd = read_u64(&locator, 8, true)?;
    let z64_eocd_pos = archive_offset.checked_add(rel_z64_eocd)?;
    if z64_eocd_pos.checked_add(56)? > locator_pos {
        return None;
    }
    reader.seek(SeekFrom::Start(z64_eocd_pos)).ok()?;
    let mut z64 = [0u8; 56];
    reader.read_exact(&mut z64).ok()?;
    if &z64[0..4] != b"PK\x06\x06" {
        return None;
    }
    let total_entries = read_u64(&z64, 32, true)?;
    if usize::try_from(total_entries).ok()? != expected_entries {
        return None;
    }
    let cd_size = read_u64(&z64, 40, true)?;
    let cd_rel_off = read_u64(&z64, 48, true)?;
    let cd_offset = archive_offset.checked_add(cd_rel_off)?;
    let cd_end = cd_offset.checked_add(cd_size)?;
    (cd_end <= z64_eocd_pos).then_some((cd_offset, cd_end))
}
