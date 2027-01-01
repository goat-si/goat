//! Structural PDF inspection for `outbound_upload_guard`.
//!
//! Security contract:
//! - Full `AllText` scanning covers all non-stream PDF bytes (headers, comments, dictionaries,
//!   `/Info`, `/Annots`, `/URI`, `/A`, `/JS`, xref, trailers, gaps, incremental revisions), all
//!   decoded PDF literal/hex/UTF-16 strings (including inside `/ObjStm`), all decompressed
//!   non-image streams, and text extracted from `Tj`/`TJ`/`'`/`"` operators (with kerning-split
//!   reconstruction and per-font `/ToUnicode` `beginbfchar`/`beginbfrange` CMap decoding).
//! - Both linear scanning and XRef table / `/Type /XRef` stream object offsets are traversed so
//!   xref-vs-linear parser differentials cannot hide compressed streams.
//! - Leading bytes before `%PDF-`, trailing bytes after the last `%%EOF`, non-whitespace stream
//!   slack bytes, and decompressed `/Type /EmbeddedFile` payloads are recursively passed to
//!   `inspect_payload_bytes` under shared recursion (`MAX_ARCHIVE_DEPTH`) and decompression
//!   (`MAX_ARCHIVE_TOTAL_BYTES`) budgets; `/Filespec` filenames are checked via
//!   `check_outbound_upload_filename`.
//! - Reduced-scope `HighConfidenceOnly` scanning is restricted strictly to structurally validated
//!   compressed `/Subtype /Image` payloads (`FlateDecode`, `DCTDecode`, `JPXDecode`,
//!   `CCITTFaxDecode`, `RunLengthDecode`, `LZWDecode`), still enforcing PEM keys, Pen identity
//!   keys, live host secrets, JWTs, prefixed provider tokens, and offset-0 container detection.
//!   OCR of rasterized pixels and custom fonts lacking `/ToUnicode` maps are out of scope.
//! - Encrypted PDFs (`/Encrypt`, `/Crypt`), unterminated/corrupt streams, unsupported filters,
//!   and any object/stream/nesting/work/decompression limit overruns fail closed.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::{
    MAX_ARCHIVE_DEPTH, MAX_ARCHIVE_MEMBER_BYTES, MAX_ARCHIVE_TOTAL_BYTES, inspect_payload_bytes,
    join_member,
};
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
use crate::outbound_upload_pdf_ccitt::inspect_validated_ccitt_image;
use crate::outbound_upload_pdf_filters::{
    DecodeErr, MAX_PDF_STREAM_BYTES, PdfFilter, apply_predictor, decode_ascii_hex, decode_ascii85,
    decode_lzw, decode_run_length, inflate_zlib_bounded, inspect_trailing_slack,
    parse_predictor_parms, pdf_violation, resolve_decode_parms, resolve_filters,
};
use crate::outbound_upload_pdf_image::{
    inspect_validated_decoded_pixel_image, inspect_validated_flate_image,
    inspect_validated_jpeg_image, inspect_validated_jpx_image, parse_ccitt_parms,
    resolve_image_spec,
};
use crate::outbound_upload_pdf_syntax::{
    Lexer, MAX_PDF_OBJECTS, MAX_PDF_STREAMS, PdfBudget, Pv, Tok, collect_classic_xref_offsets,
    collect_xref_stream_offsets, find_endstream_for_indirect_length, find_pdf_header_offset,
    find_subslice, is_ws, next_top_level_obj_header, parse_obj_header_at, parse_value, resolve_int,
    resolve_name, rfind_subslice, scan_pdf_value_strings,
};
use crate::outbound_upload_pdf_text::{
    ToUnicodeMap, build_font_cmap_index, parse_tounicode_cmap, scan_content_stream_text,
};

/// Quick check used by `check_outbound_upload_file` to route on-disk PDFs through structural
/// inspection, matching `check_outbound_upload_bytes` for all files up to `MAX_ARCHIVE_MEMBER_BYTES`.
pub(crate) fn has_pdf_file_magic<R: Read + Seek>(
    head: &[u8],
    reader: &mut R,
    file_len: u64,
) -> bool {
    let Some(off) = find_pdf_header_offset(head) else {
        return false;
    };
    if off == 0 || file_len <= MAX_ARCHIVE_MEMBER_BYTES {
        return true;
    }
    let tail_len = file_len.min(64 * 1024) as usize;
    let start = file_len.saturating_sub(tail_len as u64);
    if reader.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut tail = vec![0u8; tail_len];
    if reader.read_exact(&mut tail).is_err() {
        return false;
    }
    rfind_subslice(&tail, b"%%EOF").is_some()
}

struct PdfStreamRec {
    obj_num: u64,
    dict: HashMap<String, Pv>,
    raw_start: usize,
    raw_end: usize,
    endstream_end: usize,
}

fn decode_non_image_stream(
    raw: &[u8],
    filters: &[PdfFilter],
    objects: &HashMap<u64, Pv>,
    dict: &HashMap<String, Pv>,
    member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<Vec<u8>, OutboundUploadViolation> {
    let mut data = raw.to_vec();
    for (stage_idx, &filter) in filters.iter().enumerate() {
        let parms = parse_predictor_parms(objects, resolve_decode_parms(objects, dict, stage_idx));
        let decoded = match filter {
            PdfFilter::Crypt => {
                return Err(pdf_violation(
                    "encrypted_pdf",
                    member,
                    "encrypted PDF stream cannot be scanned safely",
                ));
            }
            PdfFilter::FlateDecode => {
                inflate_zlib_bounded(&data, MAX_PDF_STREAM_BYTES, true, total_decompressed)
            }
            PdfFilter::AsciiHexDecode => {
                decode_ascii_hex(&data, MAX_PDF_STREAM_BYTES, total_decompressed)
            }
            PdfFilter::Ascii85Decode => {
                decode_ascii85(&data, MAX_PDF_STREAM_BYTES, total_decompressed)
            }
            PdfFilter::RunLengthDecode => {
                decode_run_length(&data, MAX_PDF_STREAM_BYTES, true, total_decompressed)
            }
            PdfFilter::LzwDecode => decode_lzw(
                &data,
                parms.early_change,
                MAX_PDF_STREAM_BYTES,
                true,
                total_decompressed,
            ),
            PdfFilter::DctDecode
            | PdfFilter::JpxDecode
            | PdfFilter::CcittFaxDecode
            | PdfFilter::Unsupported => {
                scan_bytes_in_scope(&data, SecretMatchScope::AllText, member, 0, true)?;
                return Err(pdf_violation(
                    "unscannable_pdf_stream",
                    member,
                    "unsupported PDF stream filter cannot be scanned safely",
                ));
            }
        };
        let (stage_out, slack) = match decoded {
            Ok((out, slack)) => (out, slack.to_vec()),
            Err(DecodeErr::LimitExceeded) => {
                return Err(pdf_violation(
                    "pdf_limit_exceeded",
                    member,
                    "PDF stream decompression exceeded safe scan budget",
                ));
            }
            Err(DecodeErr::Corrupt(partial)) => {
                if !partial.is_empty() {
                    scan_bytes_in_scope(&partial, SecretMatchScope::AllText, member, 0, true)?;
                }
                scan_bytes_in_scope(&data, SecretMatchScope::AllText, member, 0, true)?;
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    member,
                    "corrupt PDF compressed stream cannot be scanned safely",
                ));
            }
        };
        inspect_trailing_slack(&slack, member, depth, total_decompressed)?;
        data = if matches!(filter, PdfFilter::FlateDecode | PdfFilter::LzwDecode)
            && parms.predictor > 1
        {
            match apply_predictor(&stage_out, parms) {
                Some(unfiltered) => unfiltered,
                None => {
                    scan_bytes_in_scope(&stage_out, SecretMatchScope::AllText, member, 0, true)?;
                    return Err(pdf_violation(
                        "corrupt_pdf_stream",
                        member,
                        "invalid PDF stream predictor parameters",
                    ));
                }
            }
        } else {
            stage_out
        };
    }
    Ok(data)
}

#[allow(clippy::too_many_arguments)] // reason: image stream inspector needs object table, raw offsets, and shared budgets
fn inspect_image_stream(
    raw: &[u8],
    raw_start: usize,
    filters: &[PdfFilter],
    objects: &HashMap<u64, Pv>,
    dict: &HashMap<String, Pv>,
    member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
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
    let Some(spec) = resolve_image_spec(objects, dict, final_filter) else {
        let decoded = decode_non_image_stream(
            raw,
            filters,
            objects,
            dict,
            member,
            depth,
            total_decompressed,
        )?;
        return scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, member, 0, true);
    };

    let (codec_input_owned, codec_base): (Option<Vec<u8>>, u64) = if last_idx > 0 {
        let outer = decode_non_image_stream(
            raw,
            &filters[..last_idx],
            objects,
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
    let final_parms_dict = resolve_decode_parms(objects, dict, last_idx);

    let validated = match final_filter {
        PdfFilter::FlateDecode => {
            let parms = parse_predictor_parms(objects, final_parms_dict);
            inspect_validated_flate_image(
                codec_bytes,
                spec,
                parms,
                member,
                codec_base,
                depth,
                total_decompressed,
            )?
        }
        PdfFilter::DctDecode => inspect_validated_jpeg_image(
            codec_bytes,
            spec,
            member,
            codec_base,
            depth,
            total_decompressed,
        )?,
        PdfFilter::JpxDecode => inspect_validated_jpx_image(
            codec_bytes,
            spec,
            member,
            codec_base,
            depth,
            total_decompressed,
        )?,
        PdfFilter::CcittFaxDecode => {
            let ccitt = parse_ccitt_parms(objects, final_parms_dict, spec.width);
            inspect_validated_ccitt_image(
                codec_bytes,
                spec,
                ccitt,
                member,
                codec_base,
                depth,
                total_decompressed,
            )?
        }
        PdfFilter::RunLengthDecode | PdfFilter::LzwDecode => {
            let parms = parse_predictor_parms(objects, final_parms_dict);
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
                dict,
                member,
                depth,
                total_decompressed,
            )?;
            scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, member, 0, true)?;
            return Ok(());
        }
        PdfFilter::Crypt | PdfFilter::Unsupported => false,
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

#[allow(clippy::too_many_arguments)] // reason: object parser updates shared PDF collections and budgets
fn parse_object_at(
    body: &[u8],
    obj_num: u64,
    hdr_end: usize,
    archive_member: Option<&str>,
    budget: &mut PdfBudget,
    objects: &mut HashMap<u64, Pv>,
    all_values: &mut Vec<Pv>,
    streams: &mut Vec<PdfStreamRec>,
) -> Result<usize, OutboundUploadViolation> {
    budget.objects += 1;
    if budget.objects > MAX_PDF_OBJECTS {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            archive_member,
            "PDF object count limit exceeded",
        ));
    }
    let mut lx = Lexer::new(body, hdr_end);
    let parsed = parse_value(&mut lx, 0, None, budget, archive_member)?;
    let after_val = lx.pos;
    let Some(val) = parsed else {
        return Ok(hdr_end);
    };
    let next_tok = lx.next();
    let is_stream = matches!(next_tok, Tok::Kw(ref k) if k == "stream");
    let is_endobj = matches!(next_tok, Tok::Kw(ref k) if k == "endobj");
    if is_stream && let Pv::Dict(ref dict) = val {
        budget.streams += 1;
        if budget.streams > MAX_PDF_STREAMS {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                archive_member,
                "PDF stream count limit exceeded",
            ));
        }
        let mut raw_start = lx.pos;
        if body.get(raw_start) == Some(&b'\r') {
            raw_start += 1;
            if body.get(raw_start) == Some(&b'\n') {
                raw_start += 1;
            }
        } else if body.get(raw_start) == Some(&b'\n') {
            raw_start += 1;
        }
        let direct_end = if let Some(Pv::Int(len)) = dict.get("Length")
            && *len >= 0
            && let Ok(len_u) = usize::try_from(*len)
            && let Some(stop) = raw_start.checked_add(len_u)
            && stop <= body.len()
        {
            let tail = &body[stop..body.len().min(stop + 32)];
            let ws_n = tail.iter().take_while(|&&c| is_ws(c)).count();
            if tail[ws_n..].starts_with(b"endstream") {
                Some((stop, stop + ws_n + 9))
            } else {
                None
            }
        } else {
            None
        };
        let Some((raw_end, endstream_end)) =
            direct_end.or_else(|| find_endstream_for_indirect_length(body, raw_start))
        else {
            scan_bytes_in_scope(
                &body[raw_start..],
                SecretMatchScope::AllText,
                archive_member,
                raw_start as u64,
                true,
            )?;
            return Err(pdf_violation(
                "corrupt_pdf",
                archive_member,
                "unterminated PDF stream cannot be scanned safely",
            ));
        };
        streams.push(PdfStreamRec {
            obj_num,
            dict: dict.clone(),
            raw_start,
            raw_end,
            endstream_end,
        });
        objects.insert(obj_num, val.clone());
        all_values.push(val);
        return Ok(endstream_end.max(after_val));
    }
    if is_endobj {
        objects.insert(obj_num, val.clone());
        all_values.push(val);
        return Ok(lx.pos.max(after_val));
    }
    // Not followed by `stream` or `endobj`: likely a false header inside comment/text; only
    // advance past `obj` so the real next object cannot be skipped.
    Ok(hdr_end)
}

/// Structurally inspects a PDF payload for outbound secret exfiltration.
///
/// Returns `Ok(false)` when `bytes` is not a PDF document. Once activated, any finding or
/// structural/budget failure propagates as `Err(violation)` and never falls through.
pub(crate) fn try_inspect_pdf(
    bytes: &[u8],
    archive_member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<bool, OutboundUploadViolation> {
    let Some(pdf_offset) = find_pdf_header_offset(bytes) else {
        return Ok(false);
    };
    let last_eof = rfind_subslice(&bytes[pdf_offset..], b"%%EOF").map(|rel| pdf_offset + rel + 5);
    if pdf_offset > 0
        && (last_eof.is_none() || next_top_level_obj_header(bytes, pdf_offset).is_none())
    {
        return Ok(false);
    }
    if depth >= MAX_ARCHIVE_DEPTH {
        return Err(pdf_violation(
            "archive_depth_exceeded",
            archive_member,
            "nested PDF/archive depth limit exceeded",
        ));
    }

    if pdf_offset > 0 {
        let label = join_member(archive_member, "<pdf-prefix>");
        inspect_payload_bytes(
            &bytes[..pdf_offset],
            Some(&label),
            depth + 1,
            total_decompressed,
        )?;
    }

    let pdf_end = last_eof.unwrap_or(bytes.len());
    let body = &bytes[..pdf_end];
    let mut budget = PdfBudget::new();
    let mut objects: HashMap<u64, Pv> = HashMap::new();
    let mut all_values: Vec<Pv> = Vec::new();
    let mut streams: Vec<PdfStreamRec> = Vec::new();
    let mut trailers: Vec<HashMap<String, Pv>> = Vec::new();
    let mut parsed_obj_offsets: HashSet<usize> = HashSet::new();

    // Linear pass over all top-level indirect objects and streams (every incremental revision).
    let mut cursor = pdf_offset;
    while let Some((obj_num, hdr_start, hdr_end)) = next_top_level_obj_header(body, cursor) {
        parsed_obj_offsets.insert(hdr_start);
        cursor = parse_object_at(
            body,
            obj_num,
            hdr_end,
            archive_member,
            &mut budget,
            &mut objects,
            &mut all_values,
            &mut streams,
        )?;
    }

    // XRef supplement pass: ensure every classic xref offset was visited even if wrapped inside
    // another object's literal string or comment.
    let mut xref_offsets: HashSet<usize> = HashSet::new();
    let initial_ranges: Vec<(usize, usize)> =
        streams.iter().map(|s| (s.raw_start, s.raw_end)).collect();
    collect_classic_xref_offsets(
        body,
        pdf_offset,
        &initial_ranges,
        &mut xref_offsets,
        &mut budget,
        archive_member,
    )?;
    for off in xref_offsets {
        if parsed_obj_offsets.contains(&off) {
            continue;
        }
        if let Some((obj_num, hdr_end)) = parse_obj_header_at(body, off) {
            parsed_obj_offsets.insert(off);
            let _ = parse_object_at(
                body,
                obj_num,
                hdr_end,
                archive_member,
                &mut budget,
                &mut objects,
                &mut all_values,
                &mut streams,
            )?;
        }
    }

    // Parse all trailer dictionaries outside stream ranges.
    let mut t_at = pdf_offset;
    while let Some(pos) = find_subslice(body, b"trailer", t_at) {
        t_at = pos + 7;
        if streams
            .iter()
            .any(|s| pos >= s.raw_start && pos < s.raw_end)
        {
            continue;
        }
        let mut lx = Lexer::new(body, t_at);
        lx.skip_ws();
        if !body[lx.pos.min(body.len())..].starts_with(b"<<") {
            continue;
        }
        if let Some(Pv::Dict(d)) = parse_value(&mut lx, 0, None, &mut budget, archive_member)? {
            trailers.push(d);
        }
    }

    // Fail closed immediately on PDF encryption (/Encrypt in any trailer or XRef stream).
    let has_encrypt = trailers
        .iter()
        .any(|t| matches!(t.get("Encrypt"), Some(v) if !matches!(v, Pv::Null)))
        || streams.iter().any(|s| {
            matches!(s.dict.get("Type"), Some(Pv::Name(t)) if t == "XRef")
                && matches!(s.dict.get("Encrypt"), Some(v) if !matches!(v, Pv::Null))
        });
    if has_encrypt {
        return Err(pdf_violation(
            "encrypted_pdf",
            archive_member,
            "encrypted PDF document cannot be scanned safely",
        ));
    }

    // Sort and deduplicate streams by raw_start before computing non-stream byte ranges.
    streams.sort_unstable_by_key(|s| (s.raw_start, s.raw_end));
    streams.dedup_by_key(|s| s.raw_start);

    // Scan every non-stream byte range in [pdf_offset, pdf_end) with AllText.
    let mut non_stream_cursor = pdf_offset;
    for s in &streams {
        if s.raw_start > non_stream_cursor {
            scan_bytes_in_scope(
                &body[non_stream_cursor..s.raw_start],
                SecretMatchScope::AllText,
                archive_member,
                non_stream_cursor as u64,
                true,
            )?;
        }
        non_stream_cursor = non_stream_cursor.max(s.raw_end);
    }
    if non_stream_cursor < pdf_end {
        scan_bytes_in_scope(
            &body[non_stream_cursor..pdf_end],
            SecretMatchScope::AllText,
            archive_member,
            non_stream_cursor as u64,
            true,
        )?;
    }

    // Scan decoded literal/hex/UTF-16 strings and /Filespec filenames in all objects and trailers.
    for val in &all_values {
        scan_pdf_value_strings(val, archive_member, 0, &mut budget)?;
    }
    for trailer in &trailers {
        scan_pdf_value_strings(&Pv::Dict(trailer.clone()), archive_member, 0, &mut budget)?;
    }

    // Pass 1: decompress /Type /XRef streams (collecting any extra object offsets) and /Type /ObjStm
    // so compressed indirect objects are scanned and available for stream resolution.
    let mut extra_xref_offsets: HashSet<usize> = HashSet::new();
    let mut handled_pass1: HashSet<usize> = HashSet::new();
    for s in &streams {
        let obj_type = resolve_name(&objects, s.dict.get("Type"));
        if !matches!(obj_type, Some("ObjStm" | "XRef")) {
            continue;
        }
        handled_pass1.insert(s.raw_start);
        let label = join_member(
            archive_member,
            &format!("<pdf-{}-{}>", obj_type.unwrap_or("stm"), s.obj_num),
        );
        let filters = resolve_filters(&objects, &s.dict, Some(&label))?;
        let decoded = decode_non_image_stream(
            &body[s.raw_start..s.raw_end],
            &filters,
            &objects,
            &s.dict,
            Some(&label),
            depth,
            total_decompressed,
        )?;
        scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, Some(&label), 0, true)?;
        if obj_type == Some("XRef") {
            collect_xref_stream_offsets(
                &decoded,
                &s.dict,
                &objects,
                (pdf_offset, body.len()),
                &mut extra_xref_offsets,
                &mut budget,
                Some(&label),
            )?;
            continue;
        }
        let count = resolve_int(&objects, s.dict.get("N"))
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        let first = resolve_int(&objects, s.dict.get("First"))
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        if first <= decoded.len() {
            let mut lx = Lexer::new(&decoded[..first], 0);
            let mut pairs = Vec::new();
            for _ in 0..count {
                budget.objects += 1;
                if budget.objects > MAX_PDF_OBJECTS {
                    return Err(pdf_violation(
                        "pdf_limit_exceeded",
                        Some(&label),
                        "PDF object count limit exceeded inside object stream",
                    ));
                }
                match (lx.next(), lx.next()) {
                    (Tok::Int(num), Tok::Int(off)) if num >= 0 && off >= 0 => {
                        pairs.push((num as u64, off as usize));
                    }
                    _ => break,
                }
            }
            for (num, off) in pairs {
                let Some(at) = first.checked_add(off) else {
                    continue;
                };
                if at >= decoded.len() {
                    continue;
                }
                let mut obj_lx = Lexer::new(&decoded, at);
                if let Some(v) = parse_value(&mut obj_lx, 0, None, &mut budget, Some(&label))? {
                    scan_pdf_value_strings(&v, Some(&label), 0, &mut budget)?;
                    all_values.push(v.clone());
                    objects.entry(num).or_insert(v);
                }
            }
        }
    }

    // Visit any object offsets discovered only via `/Type /XRef` streams.
    for off in extra_xref_offsets {
        if parsed_obj_offsets.contains(&off) {
            continue;
        }
        if let Some((obj_num, hdr_end)) = parse_obj_header_at(body, off) {
            parsed_obj_offsets.insert(off);
            let before = all_values.len();
            let _ = parse_object_at(
                body,
                obj_num,
                hdr_end,
                archive_member,
                &mut budget,
                &mut objects,
                &mut all_values,
                &mut streams,
            )?;
            for v in &all_values[before..] {
                scan_pdf_value_strings(v, archive_member, 0, &mut budget)?;
            }
        }
    }
    streams.sort_unstable_by_key(|s| (s.raw_start, s.raw_end));
    streams.dedup_by_key(|s| s.raw_start);

    // Pass 2: inspect all remaining streams (validating images, decoding non-image streams,
    // recursively inspecting /EmbeddedFile payloads, and collecting per-stream ToUnicode CMaps).
    let mut cmaps: HashMap<u64, ToUnicodeMap> = HashMap::new();
    let mut decoded_content_streams: Vec<(u64, String, Vec<u8>)> = Vec::new();

    for s in &streams {
        if handled_pass1.contains(&s.raw_start) {
            continue;
        }
        let mut effective_end = s.raw_end;
        if let Some(len) = resolve_int(&objects, s.dict.get("Length"))
            && len >= 0
            && let Ok(len_u) = usize::try_from(len)
            && let Some(declared_end) = s.raw_start.checked_add(len_u)
            && declared_end < s.raw_end
        {
            let slack_label = join_member(
                archive_member,
                &format!("<pdf-obj-{}-length-slack>", s.obj_num),
            );
            inspect_trailing_slack(
                &body[declared_end..s.raw_end],
                Some(&slack_label),
                depth,
                total_decompressed,
            )?;
            effective_end = declared_end;
        }
        if s.endstream_end > s.raw_end + 9 {
            let gap_end = s.endstream_end - 9;
            if gap_end > s.raw_end {
                let slack_label = join_member(
                    archive_member,
                    &format!("<pdf-obj-{}-endstream-slack>", s.obj_num),
                );
                inspect_trailing_slack(
                    &body[s.raw_end..gap_end],
                    Some(&slack_label),
                    depth,
                    total_decompressed,
                )?;
            }
        }

        let raw = &body[s.raw_start..effective_end];
        let stream_label = join_member(archive_member, &format!("<pdf-stream-{}>", s.obj_num));
        let filters = resolve_filters(&objects, &s.dict, Some(&stream_label))?;
        let subtype = resolve_name(&objects, s.dict.get("Subtype"));
        let obj_type = resolve_name(&objects, s.dict.get("Type"));

        if subtype == Some("Image") {
            inspect_image_stream(
                raw,
                s.raw_start,
                &filters,
                &objects,
                &s.dict,
                Some(&stream_label),
                depth,
                total_decompressed,
            )?;
            continue;
        }

        let decoded = decode_non_image_stream(
            raw,
            &filters,
            &objects,
            &s.dict,
            Some(&stream_label),
            depth,
            total_decompressed,
        )?;

        if obj_type == Some("EmbeddedFile") {
            if depth >= MAX_ARCHIVE_DEPTH {
                return Err(pdf_violation(
                    "archive_depth_exceeded",
                    Some(&stream_label),
                    "nested PDF embedded file depth limit exceeded",
                ));
            }
            inspect_payload_bytes(&decoded, Some(&stream_label), depth + 1, total_decompressed)?;
            continue;
        }

        scan_bytes_in_scope(
            &decoded,
            SecretMatchScope::AllText,
            Some(&stream_label),
            0,
            true,
        )?;
        if let Some(map) = parse_tounicode_cmap(&decoded, &mut budget, Some(&stream_label))? {
            cmaps.insert(s.obj_num, map);
        } else if obj_type != Some("Metadata") {
            decoded_content_streams.push((s.obj_num, stream_label, decoded));
        }
    }

    let (stream_fonts, fallback_fonts) = build_font_cmap_index(
        &objects,
        &all_values,
        streams.iter().map(|s| (s.obj_num, &s.dict)),
    );
    for (obj_num, label, data) in &decoded_content_streams {
        scan_content_stream_text(
            data,
            stream_fonts.get(obj_num),
            &fallback_fonts,
            &cmaps,
            Some(label),
            &mut budget,
        )?;
    }

    if pdf_end < bytes.len() {
        let trailing_label = join_member(archive_member, "<pdf-trailing>");
        inspect_trailing_slack(
            &bytes[pdf_end..],
            Some(&trailing_label),
            depth,
            total_decompressed,
        )?;
    }

    if *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            archive_member,
            "PDF decompression exceeded safe scan budget",
        ));
    }

    Ok(true)
}

#[cfg(test)]
#[path = "outbound_upload_pdf_tests.rs"]
mod tests;
