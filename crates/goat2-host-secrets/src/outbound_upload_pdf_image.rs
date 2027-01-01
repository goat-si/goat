//! Structural PDF compressed image validators for `outbound_upload_pdf`.
//!
//! Security contract:
//! - Only structurally validated compressed `/Subtype /Image` payloads whose codec bitstream is
//!   genuinely decoded (`FlateDecode`, `DCTDecode` via `zune-jpeg`, `CCITTFaxDecode`,
//!   `RunLengthDecode`, `LZWDecode`) receive `HighConfidenceOnly` scanning; raw and decoded pixel
//!   payloads still enforce PEM keys, Pen identity keys, live host secrets, JWTs, prefixed
//!   provider tokens, and offset-0 embedded container detection.
//! - JPEG `COM`/`APPn` segments (except structurally validated `APP2 ICC_PROFILE` profiles, whose
//!   text/description tags are still scanned with `AllText`), reserved/unknown markers, and any
//!   non-whitespace trailing slack after `EOI` always undergo `AllText` / recursive inspection.
//! - Any malformed, truncated, dimension-mismatched, or un-decoded image fails validation (`false`)
//!   so callers scan with `AllText` and fail closed.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use flate2::{Decompress, FlushDecompress, Status};
use goat2_secret_redaction::SecretMatchScope;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::outbound_upload_archive::MAX_ARCHIVE_TOTAL_BYTES;
use crate::outbound_upload_binary::{read_u16, read_u32};
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
use crate::outbound_upload_pdf_ccitt::inspect_validated_ccitt_image;
use crate::outbound_upload_pdf_filters::{
    CcittParams, DecodeErr, IMAGE_SCAN_CHUNK, IMAGE_SCAN_OVERLAP, ImageSpec, MAX_PDF_IMAGE_BYTES,
    MAX_PDF_STREAM_BYTES, PdfFilter, PredictorParams, apply_predictor,
    check_embedded_container_prefix, decode_lzw, decode_non_image_stream, decode_run_length,
    inflate_zlib_bounded, inspect_trailing_slack, parse_predictor_parms, pdf_violation,
    resolve_decode_parms, unfilter_png_row, unfilter_tiff_row,
};
use crate::outbound_upload_pdf_syntax::{ObjId, PdfBudget, Pv, resolve_strict};

pub(crate) fn parse_ccitt_parms(
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    parms: Option<&HashMap<String, Pv>>,
    fallback_width: usize,
) -> Option<CcittParams> {
    let mut c = CcittParams {
        columns: fallback_width,
        ..CcittParams::default()
    };
    let Some(d) = parms else {
        return Some(c);
    };
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("K")).ok()? {
        let Pv::Int(n) = v else { return None };
        c.k = i32::try_from(*n).ok()?;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("Columns")).ok()? {
        let Pv::Int(n) = v else { return None };
        c.columns = usize::try_from(*n).ok()?;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("Rows")).ok()? {
        let Pv::Int(n) = v else { return None };
        c.rows = usize::try_from(*n).ok()?;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("EndOfLine")).ok()? {
        let Pv::Bool(b) = v else { return None };
        c.end_of_line = *b;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("EncodedByteAlign")).ok()? {
        let Pv::Bool(b) = v else { return None };
        c.encoded_byte_align = *b;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("EndOfBlock")).ok()? {
        let Pv::Bool(b) = v else { return None };
        c.end_of_block = *b;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("BlackIs1")).ok()? {
        let Pv::Bool(b) = v else { return None };
        c.black_is_1 = *b;
    }
    Some(c)
}

fn resolve_colorspace_components(
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    v: Option<&Pv>,
) -> Option<usize> {
    match resolve_strict(objects, ambiguous, v).ok()?? {
        Pv::Name(n) => match n.as_str() {
            "DeviceGray" | "G" | "CalGray" => Some(1),
            "DeviceRGB" | "RGB" | "CalRGB" | "Lab" => Some(3),
            "DeviceCMYK" | "CMYK" => Some(4),
            _ => None,
        },
        Pv::Arr(items) => {
            let Some(Pv::Name(tag)) = resolve_strict(objects, ambiguous, items.first()).ok()?
            else {
                return None;
            };
            match tag.as_str() {
                "DeviceGray" | "G" | "CalGray" | "Indexed" | "I" | "Separation" => Some(1),
                "DeviceRGB" | "RGB" | "CalRGB" | "Lab" => Some(3),
                "DeviceCMYK" | "CMYK" => Some(4),
                "DeviceN" => match resolve_strict(objects, ambiguous, items.get(1)).ok()? {
                    Some(Pv::Arr(names)) if (1..=16).contains(&names.len()) => Some(names.len()),
                    _ => None,
                },
                "ICCBased" => {
                    let Some(Pv::Dict(icc)) =
                        resolve_strict(objects, ambiguous, items.get(1)).ok()?
                    else {
                        return None;
                    };
                    let Some(Pv::Int(n)) = resolve_strict(objects, ambiguous, icc.get("N")).ok()?
                    else {
                        return None;
                    };
                    let n = usize::try_from(*n).ok()?;
                    matches!(n, 1 | 3 | 4).then_some(n)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn resolve_image_spec(
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    dict: &HashMap<String, Pv>,
) -> Option<ImageSpec> {
    let Some(Pv::Int(w_i)) = resolve_strict(objects, ambiguous, dict.get("Width")).ok()? else {
        return None;
    };
    let Some(Pv::Int(h_i)) = resolve_strict(objects, ambiguous, dict.get("Height")).ok()? else {
        return None;
    };
    let w = usize::try_from(*w_i).ok()?;
    let h = usize::try_from(*h_i).ok()?;
    if w == 0 || h == 0 || w > 65_535 || h > 65_535 {
        return None;
    }
    let is_mask = match resolve_strict(objects, ambiguous, dict.get("ImageMask")).ok()? {
        None => false,
        Some(Pv::Bool(b)) => *b,
        _ => return None,
    };
    let (components, bpc) = if is_mask {
        let bpc = match resolve_strict(objects, ambiguous, dict.get("BitsPerComponent")).ok()? {
            None => 1,
            Some(Pv::Int(v)) => *v,
            _ => return None,
        };
        if bpc != 1 {
            return None;
        }
        (1, 1)
    } else {
        let Some(Pv::Int(bpc_i)) =
            resolve_strict(objects, ambiguous, dict.get("BitsPerComponent")).ok()?
        else {
            return None;
        };
        let bpc = usize::try_from(*bpc_i).ok()?;
        if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
            return None;
        }
        let components = resolve_colorspace_components(objects, ambiguous, dict.get("ColorSpace"))?;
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

/// Structurally validates and genuinely decodes a JPEG (`/DCTDecode`) stream using `zune-jpeg`
/// in strict bounded mode against PDF `/Width` and `/Height`.
/// Scans the entire `[0..end]` payload and decoded pixels with `HighConfidenceOnly`, all
/// `COM`/`APPn`/reserved segments with `AllText` (except validated `APP2 ICC_PROFILE` whose text
/// tags are still scanned with `AllText`), and trailing bytes after `EOI` recursively.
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

    // Genuinely decode the JPEG bitstream in strict bounded mode so synthetic/header-only or
    // missing-DQT/DHT/corrupted entropy payloads can never qualify for reduced-scope scanning.
    let opts = DecoderOptions::new_safe()
        .set_max_width(spec.width)
        .set_max_height(spec.height)
        .set_strict_mode(true)
        .jpeg_set_max_scans(64);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(&bytes[..end]), opts);
    if decoder.decode_headers().is_err() {
        return Ok(false);
    }
    let Some(info) = decoder.info() else {
        return Ok(false);
    };
    if usize::from(info.width) != spec.width || usize::from(info.height) != spec.height {
        return Ok(false);
    }
    let Some(out_len) = decoder.output_buffer_size() else {
        return Ok(false);
    };
    let out_len_u64 = out_len as u64;
    if out_len_u64 == 0 || out_len_u64 > MAX_PDF_IMAGE_BYTES {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF JPEG image dimensions exceed safe scan budget",
        ));
    }
    let next_total = total_decompressed.saturating_add(out_len_u64);
    if next_total > MAX_ARCHIVE_TOTAL_BYTES {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF decompression exceeded safe scan budget",
        ));
    }
    let Ok(pixels) = decoder.decode() else {
        return Ok(false);
    };
    *total_decompressed = next_total;

    scan_bytes_in_scope(
        &bytes[..end],
        SecretMatchScope::HighConfidenceOnly,
        member,
        base_offset,
        false,
    )?;
    check_embedded_container_prefix(
        &pixels[..pixels.len().min(512)],
        member,
        depth,
        total_decompressed,
    )?;
    scan_bytes_in_scope(
        &pixels,
        SecretMatchScope::HighConfidenceOnly,
        member,
        0,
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

#[allow(clippy::too_many_arguments)] // reason: image stream inspector needs object table, ambiguity set, offsets, and budgets
pub(crate) fn inspect_image_stream(
    raw: &[u8],
    raw_start: usize,
    filters: &[PdfFilter],
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    dict: &HashMap<String, Pv>,
    member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    if filters.is_empty() {
        return scan_bytes_in_scope(
            raw,
            SecretMatchScope::AllText,
            member,
            raw_start as u64,
            true,
        );
    }
    if filters.contains(&PdfFilter::Crypt) {
        return Err(pdf_violation(
            "encrypted_pdf",
            member,
            "encrypted PDF image stream cannot be scanned safely",
        ));
    }
    if filters.contains(&PdfFilter::Unsupported) {
        scan_bytes_in_scope(
            raw,
            SecretMatchScope::AllText,
            member,
            raw_start as u64,
            true,
        )?;
        return Err(pdf_violation(
            "unscannable_pdf_stream",
            member,
            "unsupported PDF image filter cannot be scanned safely",
        ));
    }
    let last_idx = filters.len() - 1;
    let final_filter = filters[last_idx];

    let (codec_input_owned, codec_base): (Option<Vec<u8>>, u64) = if last_idx > 0 {
        let outer = decode_non_image_stream(
            raw,
            &filters[..last_idx],
            objects,
            ambiguous,
            dict,
            member,
            depth,
            total_decompressed,
        )?;
        (Some(outer), 0)
    } else {
        (None, raw_start as u64)
    };
    let codec_bytes: &[u8] = codec_input_owned.as_deref().unwrap_or(raw);

    if final_filter == PdfFilter::JpxDecode {
        return scan_bytes_in_scope(
            codec_bytes,
            SecretMatchScope::AllText,
            member,
            codec_base,
            true,
        );
    }

    let Some(spec) = resolve_image_spec(objects, ambiguous, dict) else {
        let decoded = decode_non_image_stream(
            raw,
            filters,
            objects,
            ambiguous,
            dict,
            member,
            depth,
            total_decompressed,
        )?;
        return scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, member, 0, true);
    };
    let Ok(final_parms_dict) = resolve_decode_parms(objects, ambiguous, dict, last_idx) else {
        scan_bytes_in_scope(
            codec_bytes,
            SecretMatchScope::AllText,
            member,
            codec_base,
            true,
        )?;
        return Err(pdf_violation(
            "corrupt_pdf_stream",
            member,
            "unresolved or ambiguous PDF image DecodeParms",
        ));
    };

    let validated = match final_filter {
        PdfFilter::FlateDecode => {
            if let Ok(parms) = parse_predictor_parms(objects, ambiguous, final_parms_dict) {
                inspect_validated_flate_image(
                    codec_bytes,
                    spec,
                    parms,
                    member,
                    codec_base,
                    depth,
                    total_decompressed,
                )?
            } else {
                false
            }
        }
        PdfFilter::DctDecode => inspect_validated_jpeg_image(
            codec_bytes,
            spec,
            member,
            codec_base,
            depth,
            total_decompressed,
        )?,
        PdfFilter::CcittFaxDecode => {
            if let Some(ccitt) = parse_ccitt_parms(objects, ambiguous, final_parms_dict, spec.width)
            {
                inspect_validated_ccitt_image(
                    codec_bytes,
                    spec,
                    ccitt,
                    member,
                    codec_base,
                    depth,
                    total_decompressed,
                    budget,
                )?
            } else {
                false
            }
        }
        PdfFilter::RunLengthDecode | PdfFilter::LzwDecode => {
            let Ok(parms) = parse_predictor_parms(objects, ambiguous, final_parms_dict) else {
                scan_bytes_in_scope(
                    codec_bytes,
                    SecretMatchScope::AllText,
                    member,
                    codec_base,
                    true,
                )?;
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    member,
                    "unresolved or ambiguous PDF image predictor parameters",
                ));
            };
            let max_out = spec
                .expected_raster_bytes()
                .map_or(MAX_PDF_STREAM_BYTES, |b| {
                    usize::try_from(b.saturating_add(spec.height as u64))
                        .unwrap_or(MAX_PDF_STREAM_BYTES)
                        .min(MAX_PDF_STREAM_BYTES)
                });
            let res = if final_filter == PdfFilter::RunLengthDecode {
                decode_run_length(codec_bytes, max_out, false, total_decompressed)
            } else {
                decode_lzw(
                    codec_bytes,
                    parms.early_change,
                    max_out,
                    false,
                    total_decompressed,
                )
            };
            match res {
                Ok((decoded, slack)) => {
                    scan_bytes_in_scope(
                        codec_bytes,
                        SecretMatchScope::HighConfidenceOnly,
                        member,
                        codec_base,
                        false,
                    )?;
                    let ok = inspect_validated_decoded_pixel_image(
                        &decoded,
                        spec,
                        parms,
                        member,
                        depth,
                        total_decompressed,
                    )?;
                    if ok {
                        inspect_trailing_slack(slack, member, depth, total_decompressed)?;
                        true
                    } else {
                        scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, member, 0, true)?;
                        false
                    }
                }
                Err(DecodeErr::LimitExceeded) => {
                    return Err(pdf_violation(
                        "pdf_limit_exceeded",
                        member,
                        "PDF image stream decompression exceeded safe scan budget",
                    ));
                }
                Err(DecodeErr::Corrupt(partial)) => {
                    if !partial.is_empty() {
                        scan_bytes_in_scope(&partial, SecretMatchScope::AllText, member, 0, true)?;
                    }
                    false
                }
            }
        }
        PdfFilter::AsciiHexDecode | PdfFilter::Ascii85Decode => {
            let decoded = decode_non_image_stream(
                codec_bytes,
                &[final_filter],
                objects,
                ambiguous,
                dict,
                member,
                depth,
                total_decompressed,
            )?;
            scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, member, 0, true)?;
            return Ok(());
        }
        PdfFilter::JpxDecode | PdfFilter::Crypt | PdfFilter::Unsupported => false,
    };

    if validated {
        return Ok(());
    }

    if final_filter == PdfFilter::FlateDecode
        && let Ok((decoded, _)) =
            inflate_zlib_bounded(codec_bytes, MAX_PDF_STREAM_BYTES, true, total_decompressed)
    {
        scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, member, 0, true)?;
    }
    scan_bytes_in_scope(
        codec_bytes,
        SecretMatchScope::AllText,
        member,
        codec_base,
        true,
    )?;
    Err(pdf_violation(
        "corrupt_pdf_stream",
        member,
        "PDF image stream failed structural validation and cannot be scanned safely",
    ))
}

#[cfg(test)]
#[path = "outbound_upload_pdf_image_tests.rs"]
mod tests;
