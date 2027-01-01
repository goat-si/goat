//! Structural PDF compressed image validators for `outbound_upload_pdf`.
//!
//! Security contract:
//! - Only structurally validated compressed `/Subtype /Image` payloads receive `HighConfidenceOnly`
//!   scanning (matching compiled binaries and APK Signing Blocks); raw and decoded image payloads
//!   still enforce PEM keys, Pen identity keys, live host secrets, JWTs, prefixed provider tokens,
//!   and offset-0 embedded container detection.
//! - JPEG `COM`/`APPn` segments (except structurally validated `APP2 ICC_PROFILE` profiles, whose
//!   text/description tags are still scanned with `AllText`), J2K `COM` markers, JP2 metadata
//!   boxes, and any non-whitespace trailing slack always undergo `AllText` / recursive inspection.
//! - Any malformed, truncated, dimension-mismatched, or unsupported image fails validation (`false`)
//!   so callers scan with `AllText` and fail closed.

use std::collections::HashMap;

use flate2::{Decompress, FlushDecompress, Status};
use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::MAX_ARCHIVE_TOTAL_BYTES;
use crate::outbound_upload_binary::{read_u16, read_u32};
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
use crate::outbound_upload_pdf_filters::{
    CcittParams, IMAGE_SCAN_CHUNK, IMAGE_SCAN_OVERLAP, ImageSpec, MAX_PDF_IMAGE_BYTES, PdfFilter,
    PredictorParams, apply_predictor, check_embedded_container_prefix, inspect_trailing_slack,
    is_pdf_ws_slice, pdf_violation, unfilter_png_row, unfilter_tiff_row,
};
use crate::outbound_upload_pdf_syntax::{
    Pv, resolve, resolve_bool, resolve_dict, resolve_int, resolve_name,
};

pub(crate) fn parse_ccitt_parms(
    objects: &HashMap<u64, Pv>,
    parms: Option<&HashMap<String, Pv>>,
    fallback_width: usize,
) -> CcittParams {
    let mut c = CcittParams {
        columns: fallback_width,
        ..CcittParams::default()
    };
    let Some(d) = parms else { return c };
    if let Some(v) = resolve_int(objects, d.get("K")) {
        c.k = i32::try_from(v).unwrap_or(1);
    }
    if let Some(v) = resolve_int(objects, d.get("Columns"))
        && let Ok(u) = usize::try_from(v)
    {
        c.columns = u;
    }
    if let Some(v) = resolve_int(objects, d.get("Rows"))
        && let Ok(u) = usize::try_from(v)
    {
        c.rows = u;
    }
    if let Some(b) = resolve_bool(objects, d.get("EndOfLine")) {
        c.end_of_line = b;
    }
    if let Some(b) = resolve_bool(objects, d.get("EncodedByteAlign")) {
        c.encoded_byte_align = b;
    }
    if let Some(b) = resolve_bool(objects, d.get("EndOfBlock")) {
        c.end_of_block = b;
    }
    if let Some(b) = resolve_bool(objects, d.get("BlackIs1")) {
        c.black_is_1 = b;
    }
    c
}

fn resolve_colorspace_components(objects: &HashMap<u64, Pv>, v: Option<&Pv>) -> Option<usize> {
    match resolve(objects, v)? {
        Pv::Name(n) => match n.as_str() {
            "DeviceGray" | "G" | "CalGray" => Some(1),
            "DeviceRGB" | "RGB" | "CalRGB" | "Lab" => Some(3),
            "DeviceCMYK" | "CMYK" => Some(4),
            _ => None,
        },
        Pv::Arr(items) => {
            let tag = resolve_name(objects, items.first())?;
            match tag {
                "DeviceGray" | "G" | "CalGray" | "Indexed" | "I" | "Separation" => Some(1),
                "DeviceRGB" | "RGB" | "CalRGB" | "Lab" => Some(3),
                "DeviceCMYK" | "CMYK" => Some(4),
                "DeviceN" => match resolve(objects, items.get(1)) {
                    Some(Pv::Arr(names)) if (1..=16).contains(&names.len()) => Some(names.len()),
                    _ => None,
                },
                "ICCBased" => {
                    let icc = resolve_dict(objects, items.get(1))?;
                    let n = usize::try_from(resolve_int(objects, icc.get("N"))?).ok()?;
                    matches!(n, 1 | 3 | 4).then_some(n)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn resolve_image_spec(
    objects: &HashMap<u64, Pv>,
    dict: &HashMap<String, Pv>,
    final_filter: PdfFilter,
) -> Option<ImageSpec> {
    let w = usize::try_from(resolve_int(objects, dict.get("Width"))?).ok()?;
    let h = usize::try_from(resolve_int(objects, dict.get("Height"))?).ok()?;
    if w == 0 || h == 0 || w > 65_535 || h > 65_535 {
        return None;
    }
    let is_mask = resolve_bool(objects, dict.get("ImageMask")).unwrap_or(false);
    let (components, bpc) = if is_mask {
        let bpc = resolve_int(objects, dict.get("BitsPerComponent")).unwrap_or(1);
        if bpc != 1 {
            return None;
        }
        (1, 1)
    } else if final_filter == PdfFilter::JpxDecode {
        let bpc = resolve_int(objects, dict.get("BitsPerComponent"))
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(8);
        let components =
            resolve_colorspace_components(objects, dict.get("ColorSpace")).unwrap_or(3);
        (components, bpc)
    } else {
        let bpc = usize::try_from(resolve_int(objects, dict.get("BitsPerComponent"))?).ok()?;
        if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
            return None;
        }
        let components = resolve_colorspace_components(objects, dict.get("ColorSpace"))?;
        (components, bpc)
    };
    Some(ImageSpec {
        width: w,
        height: h,
        components,
        bpc,
    })
}

/// Validates and scans a `/Subtype /Image` `/Filter /FlateDecode` stream in bounded O(1) memory.
#[allow(clippy::too_many_arguments)] // reason: stream validator needs image geometry, predictor, and shared budgets
pub(crate) fn inspect_validated_flate_image(
    raw: &[u8],
    spec: ImageSpec,
    parms: PredictorParams,
    member: Option<&str>,
    raw_base_offset: u64,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    let Some(row_bytes) = spec.row_bytes() else {
        return Ok(false);
    };
    let Some(expected_pixels) = spec.expected_raster_bytes() else {
        return Ok(false);
    };
    let is_png_pred = (10..=15).contains(&parms.predictor);
    let is_tiff_pred = parms.predictor == 2;
    if parms.predictor > 1 && !is_png_pred && !is_tiff_pred {
        return Ok(false);
    }
    if (is_png_pred || is_tiff_pred)
        && (parms.columns != spec.width || parms.colors != spec.components || parms.bpc != spec.bpc)
    {
        return Ok(false);
    }
    let encoded_row_bytes = if is_png_pred {
        let Some(v) = row_bytes.checked_add(1) else {
            return Ok(false);
        };
        v
    } else {
        row_bytes
    };
    let Some(expected_encoded) = u64::try_from(encoded_row_bytes)
        .ok()
        .and_then(|r| r.checked_mul(spec.height as u64))
    else {
        return Ok(false);
    };
    if expected_encoded == 0
        || expected_encoded > MAX_PDF_IMAGE_BYTES
        || expected_pixels > MAX_PDF_IMAGE_BYTES
        || row_bytes > IMAGE_SCAN_CHUNK
    {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF image raster dimensions exceed safe scan budget",
        ));
    }
    if total_decompressed.saturating_add(expected_encoded) > MAX_ARCHIVE_TOTAL_BYTES {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF decompression exceeded safe scan budget",
        ));
    }

    scan_bytes_in_scope(
        raw,
        SecretMatchScope::HighConfidenceOnly,
        member,
        raw_base_offset,
        false,
    )?;

    let mut dec = Decompress::new(true);
    let mut chunk = [0u8; 32 * 1024];
    let mut actual_encoded = 0u64;
    let mut row_buf = Vec::with_capacity(encoded_row_bytes);
    let mut prev_row = vec![0u8; row_bytes];
    let mut cur_row = vec![0u8; row_bytes];
    let bpp = spec.components.saturating_mul(spec.bpc).div_ceil(8).max(1);
    let mut scan_buf = Vec::with_capacity(IMAGE_SCAN_CHUNK + IMAGE_SCAN_OVERLAP);
    let mut prefix_buf = Vec::with_capacity(512);
    let mut scanned_offset = 0u64;

    let flush_scan = |scan_buf: &mut Vec<u8>,
                      scanned_offset: &mut u64,
                      final_flush: bool|
     -> Result<(), OutboundUploadViolation> {
        if scan_buf.is_empty() || (!final_flush && scan_buf.len() < IMAGE_SCAN_CHUNK) {
            return Ok(());
        }
        scan_bytes_in_scope(
            scan_buf,
            SecretMatchScope::HighConfidenceOnly,
            member,
            *scanned_offset,
            false,
        )?;
        if final_flush {
            scan_buf.clear();
        } else {
            let keep = scan_buf.len().min(IMAGE_SCAN_OVERLAP);
            let drop = scan_buf.len() - keep;
            *scanned_offset = scanned_offset.saturating_add(drop as u64);
            scan_buf.drain(..drop);
        }
        Ok(())
    };

    loop {
        let in_before = dec.total_in();
        let out_before = dec.total_out();
        let consumed = usize::try_from(in_before)
            .unwrap_or(raw.len())
            .min(raw.len());
        let status = match dec.decompress(&raw[consumed..], &mut chunk, FlushDecompress::Sync) {
            Ok(s) => s,
            Err(_) => return Ok(false),
        };
        let produced = usize::try_from(dec.total_out().saturating_sub(out_before))
            .unwrap_or(usize::MAX)
            .min(chunk.len());
        actual_encoded = actual_encoded.saturating_add(produced as u64);
        *total_decompressed = total_decompressed.saturating_add(produced as u64);
        if *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF decompression exceeded safe scan budget",
            ));
        }
        if actual_encoded > expected_encoded {
            return Ok(false);
        }
        let mut slice = &chunk[..produced];
        while !slice.is_empty() {
            let need = encoded_row_bytes - row_buf.len();
            let take = need.min(slice.len());
            row_buf.extend_from_slice(&slice[..take]);
            slice = &slice[take..];
            if row_buf.len() == encoded_row_bytes {
                let decoded_row: &[u8] = if is_png_pred {
                    if !unfilter_png_row(row_buf[0], &row_buf[1..], &prev_row, &mut cur_row, bpp) {
                        return Ok(false);
                    }
                    prev_row.copy_from_slice(&cur_row);
                    &cur_row
                } else if is_tiff_pred {
                    if !unfilter_tiff_row(&row_buf, &mut cur_row, spec.components, spec.bpc) {
                        return Ok(false);
                    }
                    &cur_row
                } else {
                    &row_buf
                };
                if prefix_buf.len() < 512 {
                    let take_p = (512 - prefix_buf.len()).min(decoded_row.len());
                    prefix_buf.extend_from_slice(&decoded_row[..take_p]);
                }
                scan_buf.extend_from_slice(decoded_row);
                flush_scan(&mut scan_buf, &mut scanned_offset, false)?;
                row_buf.clear();
            }
        }
        if status == Status::StreamEnd {
            break;
        }
        if dec.total_in() == in_before && dec.total_out() == out_before {
            return Ok(false);
        }
    }

    if actual_encoded != expected_encoded || !row_buf.is_empty() {
        return Ok(false);
    }
    check_embedded_container_prefix(&prefix_buf, member, depth, total_decompressed)?;
    flush_scan(&mut scan_buf, &mut scanned_offset, true)?;

    let end_in = usize::try_from(dec.total_in())
        .unwrap_or(raw.len())
        .min(raw.len());
    inspect_trailing_slack(&raw[end_in..], member, depth, total_decompressed)?;
    Ok(true)
}

/// Validates and scans an already-decoded raw raster image (from RunLengthDecode or LZWDecode).
pub(crate) fn inspect_validated_decoded_pixel_image(
    decoded: &[u8],
    spec: ImageSpec,
    parms: PredictorParams,
    member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    let Some(expected_pixels) = spec.expected_raster_bytes() else {
        return Ok(false);
    };
    let unfiltered = if parms.predictor > 1 {
        if parms.columns != spec.width || parms.colors != spec.components || parms.bpc != spec.bpc {
            return Ok(false);
        }
        match apply_predictor(decoded, parms) {
            Some(v) => v,
            None => return Ok(false),
        }
    } else {
        decoded.to_vec()
    };
    if unfiltered.len() as u64 != expected_pixels {
        return Ok(false);
    }
    check_embedded_container_prefix(
        &unfiltered[..unfiltered.len().min(512)],
        member,
        depth,
        total_decompressed,
    )?;
    scan_bytes_in_scope(
        &unfiltered,
        SecretMatchScope::HighConfidenceOnly,
        member,
        0,
        false,
    )?;
    Ok(true)
}

/// Validates an ICC profile reassembled from JPEG `APP2 ICC_PROFILE` chunks and scans its
/// text/description tags with `AllText`. Returns `Ok(true)` if structurally valid ICC.
fn validate_and_scan_icc_profile(
    chunks: &[(u8, u8, &[u8])],
    member: Option<&str>,
) -> Result<bool, OutboundUploadViolation> {
    if chunks.is_empty() {
        return Ok(true);
    }
    let total = chunks[0].1;
    if total == 0 || usize::from(total) != chunks.len() {
        return Ok(false);
    }
    let mut ordered: Vec<&[u8]> = vec![&[]; usize::from(total)];
    let mut seen = vec![false; usize::from(total)];
    for &(seq, cnt, data) in chunks {
        if cnt != total || seq == 0 || seq > total || seen[usize::from(seq - 1)] {
            return Ok(false);
        }
        seen[usize::from(seq - 1)] = true;
        ordered[usize::from(seq - 1)] = data;
    }
    let total_len: usize = ordered.iter().map(|s| s.len()).sum();
    if !(132..=16 * 1024 * 1024).contains(&total_len) {
        return Ok(false);
    }
    let mut profile = Vec::with_capacity(total_len);
    for part in ordered {
        profile.extend_from_slice(part);
    }
    let declared_size = read_u32(&profile, 0, false).unwrap_or(0) as usize;
    if declared_size != profile.len() || &profile[36..40] != b"acsp" {
        return Ok(false);
    }
    let tag_count = read_u32(&profile, 128, false).unwrap_or(0) as usize;
    let table_end = 132usize.saturating_add(tag_count.saturating_mul(12));
    if tag_count == 0 || tag_count > 1024 || table_end > profile.len() {
        return Ok(false);
    }
    for i in 0..tag_count {
        let entry = 132 + i * 12;
        let tag_sig = &profile[entry..entry + 4];
        let off = read_u32(&profile, entry + 4, false).unwrap_or(0) as usize;
        let size = read_u32(&profile, entry + 8, false).unwrap_or(0) as usize;
        let Some(end) = off.checked_add(size) else {
            return Ok(false);
        };
        if off < table_end || end > profile.len() {
            return Ok(false);
        }
        let type_sig = profile.get(off..off + 4).unwrap_or(&[]);
        if matches!(tag_sig, b"desc" | b"cprt" | b"dmnd" | b"dmdd" | b"vued")
            || matches!(type_sig, b"text" | b"desc" | b"mluc")
        {
            scan_bytes_in_scope(
                &profile[off..end],
                SecretMatchScope::AllText,
                member,
                0,
                true,
            )?;
        }
    }
    Ok(true)
}

/// Structurally validates a JPEG (`/DCTDecode`) stream against PDF `/Width` and `/Height`.
/// Scans the entire `[0..end]` payload with `HighConfidenceOnly`, all `COM`/`APPn` and unknown
/// segments with `AllText` (except validated `APP2 ICC_PROFILE` whose text tags are still
/// scanned with `AllText`), and trailing bytes after `EOI` via `inspect_trailing_slack`.
pub(crate) fn inspect_validated_jpeg_image(
    bytes: &[u8],
    spec: ImageSpec,
    member: Option<&str>,
    base_offset: u64,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Ok(false);
    }
    let mut pos = 2usize;
    let mut saw_matching_sof = false;
    let mut saw_sos = false;
    let mut eoi_end: Option<usize> = None;
    let mut text_segments: Vec<(usize, usize)> = Vec::new();
    let mut icc_chunks: Vec<(u8, u8, &[u8])> = Vec::new();
    let mut icc_raw_segments: Vec<(usize, usize)> = Vec::new();

    while pos + 1 < bytes.len() {
        if bytes[pos] != 0xFF {
            return Ok(false);
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Ok(false);
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 {
            eoi_end = Some(pos);
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        let Some(seg_len) = read_u16(bytes, pos, false).map(usize::from) else {
            return Ok(false);
        };
        if seg_len < 2 || pos.checked_add(seg_len).is_none_or(|e| e > bytes.len()) {
            return Ok(false);
        }
        let seg_start = pos + 2;
        let seg_end = pos + seg_len;
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) {
            if seg_len < 7 {
                return Ok(false);
            }
            let h = usize::from(read_u16(bytes, seg_start + 1, false).unwrap_or(0));
            let w = usize::from(read_u16(bytes, seg_start + 3, false).unwrap_or(0));
            if w != spec.width || h != spec.height {
                return Ok(false);
            }
            saw_matching_sof = true;
        } else if marker == 0xFE || (0xE0..=0xEF).contains(&marker) {
            let is_icc = marker == 0xE2
                && seg_end - seg_start >= 14
                && bytes[seg_start..].starts_with(b"ICC_PROFILE\0")
                && bytes[seg_start + 12] >= 1
                && bytes[seg_start + 13] >= bytes[seg_start + 12];
            if is_icc {
                icc_chunks.push((
                    bytes[seg_start + 12],
                    bytes[seg_start + 13],
                    &bytes[seg_start + 14..seg_end],
                ));
                icc_raw_segments.push((seg_start, seg_end));
            } else {
                text_segments.push((seg_start, seg_end));
            }
        } else if !matches!(
            marker,
            0xC4 | 0xCC | 0xDA | 0xDB | 0xDC | 0xDD | 0xDE | 0xDF
        ) {
            // Reserved or unknown JPEG marker: never exempt from AllText.
            text_segments.push((seg_start, seg_end));
        }
        pos = seg_end;
        if marker == 0xDA {
            saw_sos = true;
            while pos < bytes.len() {
                if bytes[pos] == 0xFF {
                    if pos + 1 >= bytes.len() {
                        return Ok(false);
                    }
                    let next = bytes[pos + 1];
                    if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                        pos += 2;
                        continue;
                    }
                    if next == 0xFF {
                        pos += 1;
                        continue;
                    }
                    break;
                }
                pos += 1;
            }
        }
    }

    let Some(end) = eoi_end else {
        return Ok(false);
    };
    if !saw_matching_sof || !saw_sos {
        return Ok(false);
    }

    // Scan the entire JPEG payload with HighConfidenceOnly so zero bytes in DQT/DHT/SOF/entropy
    // can bypass PEM, Pen identity, live secret, or prefixed provider-token detection.
    scan_bytes_in_scope(
        &bytes[..end],
        SecretMatchScope::HighConfidenceOnly,
        member,
        base_offset,
        false,
    )?;

    if !validate_and_scan_icc_profile(&icc_chunks, member)? {
        for (s, e) in icc_raw_segments {
            text_segments.push((s, e));
        }
    }
    for (s, e) in text_segments {
        scan_bytes_in_scope(
            &bytes[s..e],
            SecretMatchScope::AllText,
            member,
            base_offset + s as u64,
            true,
        )?;
    }
    inspect_trailing_slack(&bytes[end..], member, depth, total_decompressed)?;
    Ok(true)
}

/// Walks a JPEG 2000 codestream (ISO/IEC 15444-1): verifies `SOC`, `SIZ` dimensions, valid
/// main-header markers, at least one `SOT`+`SOD` tile-part, and `EOC`, while collecting every
/// `COM (FF 64)` segment for `AllText` scanning.
fn validate_and_scan_j2k_codestream(
    bytes: &[u8],
    spec: ImageSpec,
    member: Option<&str>,
    base_offset: u64,
) -> Result<Option<usize>, OutboundUploadViolation> {
    if bytes.len() < 44 || !bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
        return Ok(None);
    }
    let mut pos = 2usize;
    let mut saw_siz = false;
    let mut saw_tile = false;
    let mut com_ranges: Vec<(usize, usize)> = Vec::new();
    let mut eoc_end: Option<usize> = None;

    while pos + 2 <= bytes.len() {
        if bytes[pos] != 0xFF {
            return Ok(None);
        }
        let marker = bytes[pos + 1];
        if marker == 0xD9 {
            eoc_end = Some(pos + 2);
            break;
        }
        if marker == 0x90 {
            // SOT (Start of tile-part): 10-byte payload (Lsot=10, Isot, Psot, TPsot, TNsot)
            let sot_start = pos;
            let Some(lsot) = read_u16(bytes, pos + 2, false).map(usize::from) else {
                return Ok(None);
            };
            if lsot < 10 || pos.checked_add(2 + lsot).is_none_or(|e| e > bytes.len()) {
                return Ok(None);
            }
            let psot = read_u32(bytes, pos + 6, false).unwrap_or(0) as usize;
            pos += 2 + lsot;
            // Optional tile-part header markers before SOD (FF 93)
            let mut saw_sod = false;
            while pos + 2 <= bytes.len() {
                if bytes[pos] != 0xFF {
                    return Ok(None);
                }
                let tm = bytes[pos + 1];
                if tm == 0x93 {
                    pos += 2;
                    saw_sod = true;
                    break;
                }
                let Some(len) = read_u16(bytes, pos + 2, false).map(usize::from) else {
                    return Ok(None);
                };
                if len < 2 || pos.checked_add(2 + len).is_none_or(|e| e > bytes.len()) {
                    return Ok(None);
                }
                if tm == 0x64 {
                    com_ranges.push((pos + 4, pos + 2 + len));
                }
                pos += 2 + len;
            }
            if !saw_sod {
                return Ok(None);
            }
            saw_tile = true;
            if psot == 0 {
                // Tile-part extends to EOC at the end of the codestream.
                let trimmed = bytes
                    .iter()
                    .rposition(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0C))
                    .map_or(0, |i| i + 1);
                if trimmed < pos + 2 || bytes[trimmed - 2..trimmed] != [0xFF, 0xD9] {
                    return Ok(None);
                }
                eoc_end = Some(trimmed);
                break;
            }
            let Some(tile_end) = sot_start.checked_add(psot) else {
                return Ok(None);
            };
            if tile_end < pos || tile_end > bytes.len() {
                return Ok(None);
            }
            pos = tile_end;
            continue;
        }
        // Standard marker segment with 2-byte length
        let Some(seg_len) = read_u16(bytes, pos + 2, false).map(usize::from) else {
            return Ok(None);
        };
        if seg_len < 2 || pos.checked_add(2 + seg_len).is_none_or(|e| e > bytes.len()) {
            return Ok(None);
        }
        if marker == 0x51 {
            if seg_len < 41 {
                return Ok(None);
            }
            let (Some(xsiz), Some(ysiz), Some(xosiz), Some(yosiz)) = (
                read_u32(bytes, pos + 6, false),
                read_u32(bytes, pos + 10, false),
                read_u32(bytes, pos + 14, false),
                read_u32(bytes, pos + 18, false),
            ) else {
                return Ok(None);
            };
            let (Some(w), Some(h)) = (xsiz.checked_sub(xosiz), ysiz.checked_sub(yosiz)) else {
                return Ok(None);
            };
            if usize::try_from(w).ok() != Some(spec.width)
                || usize::try_from(h).ok() != Some(spec.height)
            {
                return Ok(None);
            }
            saw_siz = true;
        } else if marker == 0x64 {
            com_ranges.push((pos + 4, pos + 2 + seg_len));
        } else if !matches!(
            marker,
            0x52 | 0x53 | 0x55 | 0x57 | 0x58 | 0x5C | 0x5D | 0x5E | 0x5F | 0x60 | 0x61 | 0x63
        ) {
            return Ok(None);
        }
        pos += 2 + seg_len;
    }

    let Some(end) = eoc_end else {
        return Ok(None);
    };
    if !saw_siz || !saw_tile {
        return Ok(None);
    }
    scan_bytes_in_scope(
        &bytes[..end],
        SecretMatchScope::HighConfidenceOnly,
        member,
        base_offset,
        false,
    )?;
    for (s, e) in com_ranges {
        scan_bytes_in_scope(
            &bytes[s..e],
            SecretMatchScope::AllText,
            member,
            base_offset + s as u64,
            true,
        )?;
    }
    Ok(Some(end))
}

/// Structurally validates a JPEG 2000 (`/JPXDecode`) stream (JP2 box container or raw J2K).
pub(crate) fn inspect_validated_jpx_image(
    bytes: &[u8],
    spec: ImageSpec,
    member: Option<&str>,
    base_offset: u64,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    const JP2_SIG: &[u8] = b"\x00\x00\x00\x0CjP  \r\n\x87\n";
    if bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
        let Some(end) = validate_and_scan_j2k_codestream(bytes, spec, member, base_offset)? else {
            return Ok(false);
        };
        inspect_trailing_slack(&bytes[end..], member, depth, total_decompressed)?;
        return Ok(true);
    }
    if !bytes.starts_with(JP2_SIG) {
        return Ok(false);
    }
    let mut pos = 0usize;
    let mut saw_ihdr = false;
    let mut saw_jp2c = false;
    let mut text_ranges: Vec<(usize, usize)> = Vec::new();
    let mut binary_ranges: Vec<(usize, usize)> = Vec::new();
    let mut jp2c_ranges: Vec<(usize, usize)> = Vec::new();

    while pos < bytes.len() {
        if is_pdf_ws_slice(&bytes[pos..]) {
            break;
        }
        if pos + 8 > bytes.len() {
            return Ok(false);
        }
        let lbox = read_u32(bytes, pos, false).unwrap_or(0);
        let tbox: [u8; 4] = bytes[pos + 4..pos + 8].try_into().unwrap_or([0; 4]);
        let (hdr, box_end) = if lbox == 0 {
            (8usize, bytes.len())
        } else if lbox == 1 {
            if pos + 16 > bytes.len() {
                return Ok(false);
            }
            let xl = u64::from_be_bytes(bytes[pos + 8..pos + 16].try_into().unwrap_or([0; 8]));
            let Ok(xl_usize) = usize::try_from(xl) else {
                return Ok(false);
            };
            let Some(end) = pos.checked_add(xl_usize) else {
                return Ok(false);
            };
            if xl_usize < 16 || end > bytes.len() {
                return Ok(false);
            }
            (16usize, end)
        } else {
            let lbox_u = lbox as usize;
            let Some(end) = pos.checked_add(lbox_u) else {
                return Ok(false);
            };
            if lbox_u < 8 || end > bytes.len() {
                return Ok(false);
            }
            (8usize, end)
        };
        let payload_start = pos + hdr;
        if &tbox == b"jp2h" {
            let mut sub = payload_start;
            while sub + 8 <= box_end {
                let sl = read_u32(bytes, sub, false).unwrap_or(0) as usize;
                let st: [u8; 4] = bytes[sub + 4..sub + 8].try_into().unwrap_or([0; 4]);
                if sl < 8 || sub.checked_add(sl).is_none_or(|e| e > box_end) {
                    return Ok(false);
                }
                if &st == b"ihdr" && sl >= 22 {
                    let h = read_u32(bytes, sub + 8, false).unwrap_or(0) as usize;
                    let w = read_u32(bytes, sub + 12, false).unwrap_or(0) as usize;
                    if w != spec.width || h != spec.height {
                        return Ok(false);
                    }
                    saw_ihdr = true;
                }
                if matches!(
                    &st,
                    b"ihdr"
                        | b"bpcc"
                        | b"colr"
                        | b"pclr"
                        | b"cmap"
                        | b"cdef"
                        | b"res "
                        | b"resc"
                        | b"resd"
                ) {
                    binary_ranges.push((sub + 8, sub + sl));
                } else {
                    text_ranges.push((sub + 8, sub + sl));
                }
                sub += sl;
            }
            if sub != box_end {
                return Ok(false);
            }
        } else if &tbox == b"jp2c" {
            jp2c_ranges.push((payload_start, box_end));
            saw_jp2c = true;
        } else if matches!(&tbox, b"jP  " | b"ftyp") {
            binary_ranges.push((payload_start, box_end));
        } else {
            text_ranges.push((payload_start, box_end));
        }
        pos = box_end;
    }
    if !saw_ihdr || !saw_jp2c {
        return Ok(false);
    }
    for (s, e) in jp2c_ranges {
        let Some(end) =
            validate_and_scan_j2k_codestream(&bytes[s..e], spec, member, base_offset + s as u64)?
        else {
            return Ok(false);
        };
        inspect_trailing_slack(&bytes[s + end..e], member, depth, total_decompressed)?;
    }
    for (s, e) in binary_ranges {
        scan_bytes_in_scope(
            &bytes[s..e],
            SecretMatchScope::HighConfidenceOnly,
            member,
            base_offset + s as u64,
            false,
        )?;
    }
    for (s, e) in text_ranges {
        scan_bytes_in_scope(
            &bytes[s..e],
            SecretMatchScope::AllText,
            member,
            base_offset + s as u64,
            true,
        )?;
    }
    inspect_trailing_slack(&bytes[pos..], member, depth, total_decompressed)?;
    Ok(true)
}
