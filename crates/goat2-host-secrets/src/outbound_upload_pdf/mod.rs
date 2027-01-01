//! Structural PDF inspection for `outbound_upload_guard`.
//!
//! Security contract:
//! - Whole-file `HighConfidenceOnly` scanning runs over all raw PDF bytes plus every intermediate
//!   filter stage so no byte anywhere in the file can bypass PEM keys, Pen identity keys, live
//!   host secrets, JWTs, or prefixed provider tokens.
//! - Full `AllText` scanning covers all non-stream PDF bytes (headers, comments, dictionaries,
//!   `/Info`, `/Annots`, `/URI`, `/A`, `/JS`, xref, trailers, gaps, incremental revisions), all
//!   decoded PDF literal/hex/UTF-16 strings (including inside `/ObjStm`), all decompressed
//!   non-image streams, `/ActualText` marked-content properties, and ordered Page `/Contents`
//!   text (`Tj`/`TJ`/`'`/`"` with preserved font state and per-font `/ToUnicode` CMaps).
//! - Both linear scanning and XRef table / `/Type /XRef` stream object offsets are traversed to
//!   fixpoint closure with generation-aware `(obj_num, gen)` keys; ambiguous or unresolved
//!   metadata references never weaken scanning.
//! - Attachment (`/EF`, `/EmbeddedFile`) and document/content (`/Contents`, `/Metadata`,
//!   `/ToUnicode`, `/JS`, `/Form`, `/ObjStm`, `/XRef`) roles are resolved before image exemption;
//!   conflicting roles fail closed. Both direct and indirect `/Filespec` filenames are checked.
//! - Reduced-scope `HighConfidenceOnly` scanning is restricted strictly to structurally decoded
//!   compressed `/Subtype /Image` payloads (`FlateDecode`, `DCTDecode` via `zune-jpeg`,
//!   `CCITTFaxDecode`, `RunLengthDecode`, `LZWDecode`). `/JPXDecode` keeps full `AllText` scope.
//! - Encrypted PDFs (`/Encrypt`, `/Crypt`), unterminated/corrupt streams, unsupported filters,
//!   and any object/stream/nesting/work/decompression/retained-memory overruns fail closed.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::{
    MAX_ARCHIVE_DEPTH, MAX_ARCHIVE_MEMBER_BYTES, MAX_ARCHIVE_TOTAL_BYTES, inspect_payload_bytes,
    join_member,
};
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
mod ccitt;
mod filters;
mod image;
mod plan;
mod syntax;
mod text;

use self::filters::{
    decode_non_image_stream, inspect_trailing_slack, pdf_violation, resolve_filters,
};
use self::image::inspect_image_stream;
use self::plan::build_roles_and_content_plan;
use self::syntax::{
    Lexer, MAX_PDF_OBJECTS, MAX_PDF_STREAMS, ObjId, PdfBudget, Pv, Tok, check_filespec_filenames,
    collect_classic_xref_offsets, collect_xref_stream_offsets, find_endstream_for_indirect_length,
    find_pdf_header_offset, for_each_match_outside_ranges, is_ws, next_top_level_obj_header,
    non_stream_spans, parse_obj_header_at, parse_value, resolve_int, resolve_name, resolve_strict,
    rfind_subslice, scan_pdf_value_strings,
};
use self::text::{ToUnicodeMap, parse_tounicode_cmap, scan_content_stream_sequence};

const MAX_CLOSURE_ROUNDS: usize = 16;
const MAX_PDF_REVISIONS: usize = 64;
const MAX_OBJ_REVISIONS: usize = 16;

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
    obj_id: ObjId,
    dict: HashMap<String, Pv>,
    raw_start: usize,
    raw_end: usize,
    endstream_end: usize,
}

fn insert_object(
    objects: &mut HashMap<ObjId, Pv>,
    all_revs: &mut HashMap<ObjId, Vec<Pv>>,
    ambiguous: &mut HashSet<ObjId>,
    id: ObjId,
    val: Pv,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    let revs = all_revs.entry(id).or_default();
    if !revs.contains(&val) {
        if revs.len() >= MAX_OBJ_REVISIONS {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF per-object revision limit exceeded",
            ));
        }
        revs.push(val.clone());
    }
    if let Some(prev) = objects.insert(id, val.clone())
        && prev != val
    {
        ambiguous.insert(id);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)] // reason: object parser updates shared PDF collections and budgets
fn parse_object_at(
    body: &[u8],
    obj_id: ObjId,
    hdr_end: usize,
    archive_member: Option<&str>,
    no_endstream_endobj_from: &mut usize,
    budget: &mut PdfBudget,
    objects: &mut HashMap<ObjId, Pv>,
    all_revs: &mut HashMap<ObjId, Vec<Pv>>,
    ambiguous: &mut HashSet<ObjId>,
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
    lx.skip_ws();
    let resume_after_ws = lx.pos;
    let parsed = parse_value(&mut lx, 0, None, budget, archive_member)?;
    let after_val = lx.pos;
    let Some(val) = parsed else {
        budget.charge_scan_bytes(lx.pos.saturating_sub(hdr_end), archive_member)?;
        return Ok(resume_after_ws.max(hdr_end));
    };
    let next_tok = lx.next();
    budget.charge_scan_bytes(lx.pos.saturating_sub(hdr_end), archive_member)?;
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
        let end_opt = match direct_end {
            Some(found) => Some(found),
            None => find_endstream_for_indirect_length(
                body,
                raw_start,
                no_endstream_endobj_from,
                budget,
                archive_member,
            )?,
        };
        let Some((raw_end, endstream_end)) = end_opt else {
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
            obj_id,
            dict: dict.clone(),
            raw_start,
            raw_end,
            endstream_end,
        });
        insert_object(
            objects,
            all_revs,
            ambiguous,
            obj_id,
            val.clone(),
            archive_member,
        )?;
        all_values.push(val);
        return Ok(endstream_end.max(after_val));
    }
    if is_endobj {
        insert_object(
            objects,
            all_revs,
            ambiguous,
            obj_id,
            val.clone(),
            archive_member,
        )?;
        all_values.push(val);
        return Ok(lx.pos.max(after_val));
    }
    Ok(resume_after_ws.max(hdr_end))
}

fn has_encrypt_key(
    dict: &HashMap<String, Pv>,
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
) -> bool {
    match dict.get("Encrypt") {
        None => false,
        Some(v) => !matches!(
            resolve_strict(objects, ambiguous, Some(v)),
            Ok(Some(Pv::Null))
        ),
    }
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
    let mut budget = PdfBudget::new();
    let last_eof = rfind_subslice(&bytes[pdf_offset..], b"%%EOF").map(|rel| pdf_offset + rel + 5);
    if pdf_offset > 0
        && (last_eof.is_none()
            || next_top_level_obj_header(bytes, pdf_offset, &mut budget, archive_member)?.is_none())
    {
        return Ok(false);
    }
    if bytes.len() as u64 > MAX_ARCHIVE_MEMBER_BYTES {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            archive_member,
            "PDF document exceeds safe scan limit",
        ));
    }
    if depth >= MAX_ARCHIVE_DEPTH {
        return Err(pdf_violation(
            "archive_depth_exceeded",
            archive_member,
            "nested PDF/archive depth limit exceeded",
        ));
    }

    // Whole-file HighConfidenceOnly pass: guarantees zero raw bytes anywhere in the PDF can ever
    // bypass PEM keys, Pen identity keys, registered live host secrets, JWTs, or provider tokens.
    scan_bytes_in_scope(
        bytes,
        SecretMatchScope::HighConfidenceOnly,
        archive_member,
        0,
        false,
    )?;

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
    let mut objects: HashMap<ObjId, Pv> = HashMap::new();
    let mut all_revs: HashMap<ObjId, Vec<Pv>> = HashMap::new();
    let mut ambiguous: HashSet<ObjId> = HashSet::new();
    let mut all_values: Vec<Pv> = Vec::new();
    let mut streams: Vec<PdfStreamRec> = Vec::new();
    let mut trailers: Vec<HashMap<String, Pv>> = Vec::new();
    let mut parsed_obj_offsets: HashSet<usize> = HashSet::new();
    let mut no_endstream_endobj_from = usize::MAX;

    // Linear pass over all top-level indirect objects and streams (every incremental revision).
    let mut cursor = pdf_offset;
    while let Some((obj_id, hdr_start, hdr_end)) =
        next_top_level_obj_header(body, cursor, &mut budget, archive_member)?
    {
        parsed_obj_offsets.insert(hdr_start);
        cursor = parse_object_at(
            body,
            obj_id,
            hdr_end,
            archive_member,
            &mut no_endstream_endobj_from,
            &mut budget,
            &mut objects,
            &mut all_revs,
            &mut ambiguous,
            &mut all_values,
            &mut streams,
        )?;
    }

    // Build complementary non-stream spans once so trailer and classic `xref` searches never scan
    // stream payloads or perform per-candidate linear stream membership checks.
    let initial_ranges: Vec<(usize, usize)> =
        streams.iter().map(|s| (s.raw_start, s.raw_end)).collect();
    let initial_spans = non_stream_spans(pdf_offset, body.len(), &initial_ranges);

    // Parse all trailer dictionaries inside non-stream spans (advancing monotonically past
    // skipped comments/parsed dicts, while preserving `after_ws` on failed speculative dict
    // parses so a genuine `trailer` after an incomplete dict is never skipped).
    for_each_match_outside_ranges(
        body,
        b"trailer",
        &initial_spans,
        &mut budget,
        archive_member,
        |pos, b| {
            let start = pos + 7;
            let mut lx = Lexer::new(body, start);
            lx.skip_ws();
            let after_ws = lx.pos;
            let resume = if body[after_ws.min(body.len())..].starts_with(b"<<") {
                if let Some(Pv::Dict(d)) = parse_value(&mut lx, 0, None, b, archive_member)? {
                    trailers.push(d);
                    lx.pos
                } else {
                    after_ws
                }
            } else {
                after_ws
            };
            b.charge_scan_bytes(lx.pos.saturating_sub(start), archive_member)?;
            Ok(resume)
        },
    )?;

    // Seed pending XRef offsets from classic `xref` tables inside non-stream spans.
    let mut pending_xref_offsets: HashSet<usize> = HashSet::new();
    collect_classic_xref_offsets(
        body,
        pdf_offset,
        &initial_spans,
        &mut pending_xref_offsets,
        &mut budget,
        archive_member,
    )?;

    // Bounded closure loop: process newly discovered XRef offsets, `/Type /XRef` streams, and
    // `/Type /ObjStm` streams until fixpoint so late or nested XRef/ObjStm chains cannot evade.
    let mut handled_pass1: HashSet<usize> = HashSet::new();
    let mut converged = false;
    for _round in 0..MAX_CLOSURE_ROUNDS {
        let mut progressed = false;

        let to_visit: Vec<usize> = pending_xref_offsets.drain().collect();
        for off in to_visit {
            if !parsed_obj_offsets.insert(off) {
                continue;
            }
            if let Some((obj_id, hdr_end)) =
                parse_obj_header_at(body, off, &mut budget, archive_member)?
            {
                progressed = true;
                let _ = parse_object_at(
                    body,
                    obj_id,
                    hdr_end,
                    archive_member,
                    &mut no_endstream_endobj_from,
                    &mut budget,
                    &mut objects,
                    &mut all_revs,
                    &mut ambiguous,
                    &mut all_values,
                    &mut streams,
                )?;
            }
        }

        // Fail closed immediately on any /Encrypt in trailers or XRef streams.
        if trailers
            .iter()
            .any(|t| has_encrypt_key(t, &objects, &ambiguous))
            || streams.iter().any(|s| {
                resolve_name(&objects, s.dict.get("Type")) == Some("XRef")
                    && has_encrypt_key(&s.dict, &objects, &ambiguous)
            })
        {
            return Err(pdf_violation(
                "encrypted_pdf",
                archive_member,
                "encrypted PDF document cannot be scanned safely",
            ));
        }

        streams.sort_unstable_by_key(|s| (s.raw_start, s.raw_end));
        streams.dedup_by_key(|s| s.raw_start);

        let pass1_indices: Vec<usize> = streams
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                if handled_pass1.contains(&s.raw_start) {
                    return None;
                }
                matches!(
                    resolve_name(&objects, s.dict.get("Type")),
                    Some("ObjStm" | "XRef")
                )
                .then_some(i)
            })
            .collect();

        for idx in pass1_indices {
            let s = &streams[idx];
            handled_pass1.insert(s.raw_start);
            progressed = true;
            let obj_type = resolve_name(&objects, s.dict.get("Type"));
            let label = join_member(
                archive_member,
                &format!("<pdf-{}-{}>", obj_type.unwrap_or("stm"), s.obj_id.0),
            );
            let filters = resolve_filters(&objects, &ambiguous, &s.dict, Some(&label))?;
            let decoded = decode_non_image_stream(
                &body[s.raw_start..s.raw_end],
                &filters,
                &objects,
                &ambiguous,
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
                    &mut pending_xref_offsets,
                    &mut budget,
                    Some(&label),
                )?;
                continue;
            }

            let Some(count) =
                resolve_int(&objects, s.dict.get("N")).and_then(|n| usize::try_from(n).ok())
            else {
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    Some(&label),
                    "invalid /N count in PDF object stream",
                ));
            };
            let Some(first) =
                resolve_int(&objects, s.dict.get("First")).and_then(|n| usize::try_from(n).ok())
            else {
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    Some(&label),
                    "invalid /First offset in PDF object stream",
                ));
            };
            if first > decoded.len() {
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    Some(&label),
                    "PDF object stream /First exceeds decoded length",
                ));
            }
            let mut lx = Lexer::new(&decoded[..first], 0);
            let mut pairs: Vec<(u64, usize)> = Vec::with_capacity(count.min(4096));
            let mut prev_off: Option<usize> = None;
            for _ in 0..count {
                budget.objects += 1;
                if budget.objects > MAX_PDF_OBJECTS {
                    return Err(pdf_violation(
                        "pdf_limit_exceeded",
                        Some(&label),
                        "PDF object count limit exceeded inside object stream",
                    ));
                }
                let (Tok::Int(num), Tok::Int(off)) = (lx.next(), lx.next()) else {
                    return Err(pdf_violation(
                        "corrupt_pdf_stream",
                        Some(&label),
                        "truncated PDF object stream header table",
                    ));
                };
                let (Ok(num_u), Ok(off_u)) = (u64::try_from(num), usize::try_from(off)) else {
                    return Err(pdf_violation(
                        "corrupt_pdf_stream",
                        Some(&label),
                        "negative PDF object stream header entry",
                    ));
                };
                let Some(abs_at) = first.checked_add(off_u) else {
                    return Err(pdf_violation(
                        "corrupt_pdf_stream",
                        Some(&label),
                        "overflowing PDF object stream offset",
                    ));
                };
                if abs_at >= decoded.len() || prev_off.is_some_and(|p| off_u <= p) {
                    return Err(pdf_violation(
                        "corrupt_pdf_stream",
                        Some(&label),
                        "duplicate, overlapping, or out-of-range PDF object stream offset",
                    ));
                }
                prev_off = Some(off_u);
                pairs.push((num_u, abs_at));
            }
            for (i, &(num, start)) in pairs.iter().enumerate() {
                let end = pairs.get(i + 1).map_or(decoded.len(), |&(_, next)| next);
                let mut obj_lx = Lexer::new(&decoded[start..end], 0);
                if let Some(v) = parse_value(&mut obj_lx, 0, None, &mut budget, Some(&label))? {
                    all_values.push(v.clone());
                    insert_object(
                        &mut objects,
                        &mut all_revs,
                        &mut ambiguous,
                        (num, 0),
                        v,
                        Some(&label),
                    )?;
                }
            }
        }

        if !progressed && pending_xref_offsets.is_empty() {
            converged = true;
            break;
        }
    }
    if !converged {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            archive_member,
            "PDF XRef/ObjStm closure exceeded safe iteration limit",
        ));
    }

    // Build final sorted/merged complementary non-stream spans once for AllText scanning and
    // `%%EOF` revision discovery.
    let final_ranges: Vec<(usize, usize)> =
        streams.iter().map(|s| (s.raw_start, s.raw_end)).collect();
    let final_spans = non_stream_spans(pdf_offset, pdf_end, &final_ranges);
    for &(span_start, span_end) in &final_spans {
        scan_bytes_in_scope(
            &body[span_start..span_end],
            SecretMatchScope::AllText,
            archive_member,
            span_start as u64,
            true,
        )?;
    }

    // Scan all decoded literal/hex/UTF-16 strings AND check direct/indirect /Filespec filenames.
    for val in &all_values {
        scan_pdf_value_strings(val, archive_member, 0, &mut budget)?;
        check_filespec_filenames(val, &objects, &ambiguous, archive_member, 0, &mut budget)?;
    }
    for trailer in &trailers {
        let tv = Pv::Dict(trailer.clone());
        scan_pdf_value_strings(&tv, archive_member, 0, &mut budget)?;
        check_filespec_filenames(&tv, &objects, &ambiguous, archive_member, 0, &mut budget)?;
    }

    // Enforce incremental revision limit BEFORE planning so pathological revision chains cannot
    // amplify resource/role expansion.
    let mut revision_ends: Vec<usize> = Vec::new();
    for_each_match_outside_ranges(
        body,
        b"%%EOF",
        &final_spans,
        &mut budget,
        archive_member,
        |pos, _b| {
            let end = pos + 5;
            revision_ends.push(end);
            if revision_ends.len() > MAX_PDF_REVISIONS {
                return Err(pdf_violation(
                    "pdf_limit_exceeded",
                    archive_member,
                    "PDF incremental revision count exceeds safe scan limit",
                ));
            }
            Ok(end)
        },
    )?;
    if revision_ends.last().copied() != Some(pdf_end) {
        revision_ends.push(pdf_end);
    }

    let plan = build_roles_and_content_plan(
        &all_revs,
        &all_values,
        &trailers,
        streams.iter().map(|s| (s.obj_id, s.raw_start, &s.dict)),
        &mut budget,
        archive_member,
    )?;

    // Pass 2: inspect all remaining streams. Attachment and content/document roles are enforced
    // BEFORE any image exemption, and conflicting roles fail closed. All revision payloads for
    // the same ObjId are retained with their byte offsets for cutoff-consistent reconstruction.
    let mut cmaps: HashMap<ObjId, Vec<(usize, ToUnicodeMap)>> = HashMap::new();
    let mut decoded_streams_by_id: HashMap<ObjId, Vec<(usize, String, Vec<u8>)>> = HashMap::new();
    let mut decoded_stream_order: Vec<ObjId> = Vec::new();

    for s in &streams {
        if handled_pass1.contains(&s.raw_start) {
            continue;
        }
        let stream_label = join_member(archive_member, &format!("<pdf-stream-{}>", s.obj_id.0));
        let mut effective_end = s.raw_end;
        let length_resolved = resolve_strict(&objects, &ambiguous, s.dict.get("Length"));
        let length_ambiguous = length_resolved.is_err();
        if let Ok(Some(Pv::Int(len))) = length_resolved
            && *len >= 0
            && let Ok(len_u) = usize::try_from(*len)
            && let Some(declared_end) = s.raw_start.checked_add(len_u)
            && declared_end < s.raw_end
        {
            let slack_label = join_member(
                archive_member,
                &format!("<pdf-obj-{}-length-slack>", s.obj_id.0),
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
                    &format!("<pdf-obj-{}-endstream-slack>", s.obj_id.0),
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
        let filters = resolve_filters(&objects, &ambiguous, &s.dict, Some(&stream_label))?;
        let subtype_strict = resolve_strict(&objects, &ambiguous, s.dict.get("Subtype"));
        let type_strict = resolve_strict(&objects, &ambiguous, s.dict.get("Type"));
        let is_image_subtype = matches!(subtype_strict, Ok(Some(Pv::Name(n))) if n == "Image");
        let is_embedded = plan.embedded_file_objs.contains(&s.obj_id)
            || matches!(type_strict, Ok(Some(Pv::Name(n))) if n == "EmbeddedFile");
        let has_non_image_role = plan.non_image_role_objs.contains(&s.obj_id)
            || matches!(type_strict, Ok(Some(Pv::Name(n))) if matches!(n.as_str(), "Metadata" | "ObjStm" | "XRef"));

        if is_embedded {
            if depth >= MAX_ARCHIVE_DEPTH {
                return Err(pdf_violation(
                    "archive_depth_exceeded",
                    Some(&stream_label),
                    "nested PDF embedded file depth limit exceeded",
                ));
            }
            let decoded = decode_non_image_stream(
                raw,
                &filters,
                &objects,
                &ambiguous,
                &s.dict,
                Some(&stream_label),
                depth,
                total_decompressed,
            )?;
            inspect_payload_bytes(&decoded, Some(&stream_label), depth + 1, total_decompressed)?;
            if is_image_subtype {
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    Some(&stream_label),
                    "conflicting PDF Image and EmbeddedFile stream roles",
                ));
            }
            continue;
        }

        if is_image_subtype {
            if has_non_image_role
                || length_ambiguous
                || subtype_strict.is_err()
                || type_strict.is_err()
            {
                let decoded = decode_non_image_stream(
                    raw,
                    &filters,
                    &objects,
                    &ambiguous,
                    &s.dict,
                    Some(&stream_label),
                    depth,
                    total_decompressed,
                )?;
                scan_bytes_in_scope(
                    &decoded,
                    SecretMatchScope::AllText,
                    Some(&stream_label),
                    0,
                    true,
                )?;
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    Some(&stream_label),
                    "conflicting or ambiguous PDF image stream role/metadata",
                ));
            }
            inspect_image_stream(
                raw,
                s.raw_start,
                &filters,
                &objects,
                &ambiguous,
                &s.dict,
                Some(&stream_label),
                depth,
                total_decompressed,
                &mut budget,
            )?;
            continue;
        }

        let decoded = decode_non_image_stream(
            raw,
            &filters,
            &objects,
            &ambiguous,
            &s.dict,
            Some(&stream_label),
            depth,
            total_decompressed,
        )?;
        scan_bytes_in_scope(
            &decoded,
            SecretMatchScope::AllText,
            Some(&stream_label),
            0,
            true,
        )?;
        if let Some(map) = parse_tounicode_cmap(&decoded, &mut budget, Some(&stream_label))? {
            cmaps.entry(s.obj_id).or_default().push((s.raw_start, map));
        } else if !matches!(type_strict, Ok(Some(Pv::Name(n))) if n == "Metadata") {
            budget.charge_retained(decoded.len(), Some(&stream_label))?;
            if !decoded_streams_by_id.contains_key(&s.obj_id) {
                decoded_stream_order.push(s.obj_id);
            }
            decoded_streams_by_id.entry(s.obj_id).or_default().push((
                s.raw_start,
                stream_label,
                decoded,
            ));
        }
    }

    // Intern the active CMap offset snapshot once per `(res_idx, cutoff)` as a compact `u32` ID
    // (charging work + retained memory) so shared resource maps never retain per-page Vec clones.
    let mut res_cutoff_sig: HashMap<(Option<usize>, usize), u32> = HashMap::new();
    let mut sig_interner: HashMap<Vec<usize>, u32> = HashMap::new();
    let mut intern_cmap_sig = |res_idx: Option<usize>,
                               cutoff: usize,
                               budget: &mut PdfBudget|
     -> Result<u32, OutboundUploadViolation> {
        if let Some(&id) = res_cutoff_sig.get(&(res_idx, cutoff)) {
            return Ok(id);
        }
        let font_map = res_idx
            .and_then(|idx| plan.resource_maps.get(idx))
            .unwrap_or(&plan.fallback_fonts);
        let mut offsets: Vec<usize> = Vec::new();
        for ids in font_map.values() {
            budget.spend(1, archive_member)?;
            for id in ids {
                if let Some(revs) = cmaps.get(id)
                    && let Some((off, _)) = revs.iter().rfind(|(off, _)| *off <= cutoff)
                {
                    offsets.push(*off);
                }
            }
        }
        offsets.sort_unstable();
        offsets.dedup();
        let sig_id = if let Some(&existing) = sig_interner.get(&offsets) {
            existing
        } else {
            let next_id = sig_interner.len() as u32;
            offsets.shrink_to_fit();
            budget.charge_retained(
                offsets
                    .capacity()
                    .saturating_mul(std::mem::size_of::<usize>())
                    .saturating_add(32),
                archive_member,
            )?;
            sig_interner.insert(offsets, next_id);
            next_id
        };
        budget.charge_retained(32, archive_member)?;
        res_cutoff_sig.insert((res_idx, cutoff), sig_id);
        Ok(sig_id)
    };

    // Extract and scan ordered Page `/Contents` arrays at each revision cutoff, then scan any
    // remaining Form XObject / unreferenced content streams across every applicable cutoff.
    let mut seen_scans: HashSet<(Vec<usize>, Option<usize>, u32)> = HashSet::new();
    for page in &plan.pages {
        let local_fonts = page.res_idx.and_then(|idx| plan.resource_maps.get(idx));
        for &cutoff in &revision_ends {
            let mut seq: Vec<&[u8]> = Vec::new();
            let mut picked_offsets: Vec<usize> = Vec::new();
            let mut label: Option<&str> = archive_member;
            for &sid in &page.stream_ids {
                if let Some(revs) = decoded_streams_by_id.get(&sid)
                    && let Some(rev_idx) = revs.iter().rposition(|(off, _, _)| *off <= cutoff)
                {
                    let (off, lbl, data) = &revs[rev_idx];
                    if seq.is_empty() {
                        label = Some(lbl.as_str());
                    }
                    picked_offsets.push(*off);
                    seq.push(data.as_slice());
                }
            }
            if seq.is_empty() {
                continue;
            }
            let sig_id = intern_cmap_sig(page.res_idx, cutoff, &mut budget)?;
            let key_cost = picked_offsets.len().saturating_mul(8).saturating_add(32);
            if seen_scans.insert((picked_offsets, page.res_idx, sig_id)) {
                budget.charge_retained(key_cost, archive_member)?;
                scan_content_stream_sequence(
                    &seq,
                    local_fonts,
                    &plan.fallback_fonts,
                    &cmaps,
                    Some(cutoff),
                    label,
                    total_decompressed,
                    &mut budget,
                )?;
            }
        }
    }
    for sid in decoded_stream_order {
        if let Some(revs) = decoded_streams_by_id.get(&sid) {
            for &cutoff in &revision_ends {
                let Some(rev_idx) = revs.iter().rposition(|(off, _, _)| *off <= cutoff) else {
                    continue;
                };
                let (off, lbl, data) = &revs[rev_idx];
                let res_idx = plan
                    .stream_rev_res
                    .get(&(sid, *off))
                    .copied()
                    .or_else(|| plan.stream_res.get(&sid).copied());
                let local_fonts = res_idx.and_then(|idx| plan.resource_maps.get(idx));
                let sig_id = intern_cmap_sig(res_idx, cutoff, &mut budget)?;
                if seen_scans.insert((vec![*off], res_idx, sig_id)) {
                    budget.charge_retained(40, archive_member)?;
                    scan_content_stream_sequence(
                        &[data.as_slice()],
                        local_fonts,
                        &plan.fallback_fonts,
                        &cmaps,
                        Some(cutoff),
                        Some(lbl.as_str()),
                        total_decompressed,
                        &mut budget,
                    )?;
                }
            }
        }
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
#[path = "mod_tests.rs"]
pub(crate) mod tests;
