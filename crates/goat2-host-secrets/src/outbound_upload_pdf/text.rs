//! PDF `/ToUnicode` CMap parsing, shared resource indexing, role/page planning, ordered page
//! `/Contents` state tracking, `/ActualText` extraction, and bounded text scanning.

use std::collections::HashMap;

use goat2_secret_redaction::SecretMatchScope;

use super::filters::{IMAGE_SCAN_CHUNK, IMAGE_SCAN_OVERLAP, MAX_PDF_STREAM_BYTES, pdf_violation};
use super::syntax::{
    Lexer, MAX_PDF_NESTING, ObjId, PdfBudget, Pv, Tok, decode_pdf_text_bytes, find_subslice,
    is_delim, is_ws, parse_value,
};
use crate::outbound_upload_archive::MAX_ARCHIVE_TOTAL_BYTES;
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};

const MAX_PDF_CMAP_ENTRIES: usize = 1_000_000;
const MAX_CMAP_DST_BYTES: usize = 64;
pub(crate) const MAX_FONT_CMAP_FANOUT: usize = 8;
const MAX_INLINE_IMG_HEADER: usize = 4096;

#[derive(Default)]
pub(crate) struct ToUnicodeMap {
    pub(crate) entries: HashMap<(u8, u32), String>,
    pub(crate) widths: Vec<u8>,
}

impl ToUnicodeMap {
    fn insert(
        &mut self,
        width: u8,
        code: u32,
        text: String,
        budget: &mut PdfBudget,
        member: Option<&str>,
    ) -> Result<(), OutboundUploadViolation> {
        if text.len() > MAX_CMAP_DST_BYTES {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF ToUnicode CMap destination string exceeds safe length",
            ));
        }
        budget.charge_retained(text.len().saturating_add(16), member)?;
        if !self.widths.contains(&width) {
            self.widths.push(width);
            self.widths.sort_unstable_by(|a, b| b.cmp(a));
        }
        self.entries.insert((width, code), text);
        Ok(())
    }
}

fn hex_bytes_to_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    Some(bytes.iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b)))
}

fn utf16be_bytes_to_string(bytes: &[u8]) -> String {
    if bytes.len() == 1 {
        return char::from(bytes[0]).to_string();
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

pub(crate) fn parse_tounicode_cmap(
    data: &[u8],
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<Option<ToUnicodeMap>, OutboundUploadViolation> {
    if find_subslice(data, b"beginbfchar", 0).is_none()
        && find_subslice(data, b"beginbfrange", 0).is_none()
    {
        return Ok(None);
    }
    let mut map = ToUnicodeMap::default();
    let mut lx = Lexer::new(data, 0);
    loop {
        budget.spend(1, member)?;
        match lx.next() {
            Tok::Eof => break,
            Tok::Kw(ref k) if k == "beginbfchar" => loop {
                budget.spend(1, member)?;
                match lx.next() {
                    Tok::Eof => break,
                    Tok::Kw(ref end) if end == "endbfchar" => break,
                    Tok::Str(src) => {
                        if let Tok::Str(dst) = lx.next()
                            && let Some(code) = hex_bytes_to_u32(&src)
                        {
                            budget.cmap_entries += 1;
                            if budget.cmap_entries > MAX_PDF_CMAP_ENTRIES
                                || dst.len() > MAX_CMAP_DST_BYTES
                            {
                                return Err(pdf_violation(
                                    "pdf_limit_exceeded",
                                    member,
                                    "PDF ToUnicode CMap limit exceeded",
                                ));
                            }
                            map.insert(
                                src.len() as u8,
                                code,
                                utf16be_bytes_to_string(&dst),
                                budget,
                                member,
                            )?;
                        }
                    }
                    _ => {}
                }
            },
            Tok::Kw(ref k) if k == "beginbfrange" => loop {
                budget.spend(1, member)?;
                match lx.next() {
                    Tok::Eof => break,
                    Tok::Kw(ref end) if end == "endbfrange" => break,
                    Tok::Str(lo_b) => {
                        let Tok::Str(hi_b) = lx.next() else { continue };
                        let (Some(lo), Some(hi)) =
                            (hex_bytes_to_u32(&lo_b), hex_bytes_to_u32(&hi_b))
                        else {
                            continue;
                        };
                        if hi < lo || hi - lo > 65_536 {
                            return Err(pdf_violation(
                                "pdf_limit_exceeded",
                                member,
                                "PDF ToUnicode CMap range exceeds safe limit",
                            ));
                        }
                        let width = lo_b.len() as u8;
                        match lx.next() {
                            Tok::Str(mut dst) => {
                                if dst.len() > MAX_CMAP_DST_BYTES {
                                    return Err(pdf_violation(
                                        "pdf_limit_exceeded",
                                        member,
                                        "PDF ToUnicode CMap destination exceeds safe length",
                                    ));
                                }
                                for code in lo..=hi {
                                    budget.cmap_entries += 1;
                                    if budget.cmap_entries > MAX_PDF_CMAP_ENTRIES {
                                        return Err(pdf_violation(
                                            "pdf_limit_exceeded",
                                            member,
                                            "PDF ToUnicode CMap entry limit exceeded",
                                        ));
                                    }
                                    map.insert(
                                        width,
                                        code,
                                        utf16be_bytes_to_string(&dst),
                                        budget,
                                        member,
                                    )?;
                                    if dst.len() >= 2 {
                                        let n = dst.len();
                                        let last = u16::from_be_bytes([dst[n - 2], dst[n - 1]])
                                            .wrapping_add(1)
                                            .to_be_bytes();
                                        dst[n - 2] = last[0];
                                        dst[n - 1] = last[1];
                                    } else if let Some(b) = dst.last_mut() {
                                        *b = b.wrapping_add(1);
                                    }
                                }
                            }
                            Tok::Open => {
                                for code in lo..=hi {
                                    match lx.next() {
                                        Tok::Str(dst) => {
                                            budget.cmap_entries += 1;
                                            if budget.cmap_entries > MAX_PDF_CMAP_ENTRIES
                                                || dst.len() > MAX_CMAP_DST_BYTES
                                            {
                                                return Err(pdf_violation(
                                                    "pdf_limit_exceeded",
                                                    member,
                                                    "PDF ToUnicode CMap limit exceeded",
                                                ));
                                            }
                                            map.insert(
                                                width,
                                                code,
                                                utf16be_bytes_to_string(&dst),
                                                budget,
                                                member,
                                            )?;
                                        }
                                        Tok::Close | Tok::Eof => break,
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            },
            _ => {}
        }
    }
    Ok((!map.entries.is_empty()).then_some(map))
}

fn decode_content_string(
    raw: &[u8],
    cmap: Option<&ToUnicodeMap>,
    remaining: &mut usize,
    total_decompressed: &mut u64,
    member: Option<&str>,
) -> Result<String, OutboundUploadViolation> {
    let out = if let Some(map) = cmap
        && !map.entries.is_empty()
    {
        let mut s = String::new();
        let mut i = 0usize;
        let mut mapped_any = false;
        while i < raw.len() {
            let mut matched = false;
            for &width in &map.widths {
                let w = usize::from(width);
                if w > 0
                    && i + w <= raw.len()
                    && let Some(code) = hex_bytes_to_u32(&raw[i..i + w])
                    && let Some(piece) = map.entries.get(&(width, code))
                {
                    if piece.len() > *remaining {
                        return Err(pdf_violation(
                            "pdf_limit_exceeded",
                            member,
                            "PDF CMap text extraction exceeded safe expansion budget",
                        ));
                    }
                    *remaining -= piece.len();
                    *total_decompressed = total_decompressed.saturating_add(piece.len() as u64);
                    if *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES {
                        return Err(pdf_violation(
                            "pdf_limit_exceeded",
                            member,
                            "PDF CMap text extraction exceeded total scan budget",
                        ));
                    }
                    s.push_str(piece);
                    i += w;
                    mapped_any = true;
                    matched = true;
                    break;
                }
            }
            if !matched {
                s.push(char::from(raw[i]));
                i += 1;
            }
        }
        if mapped_any {
            s
        } else {
            let decoded = decode_pdf_text_bytes(raw);
            String::from_utf8_lossy(&decoded).into_owned()
        }
    } else {
        let decoded = decode_pdf_text_bytes(raw);
        String::from_utf8_lossy(&decoded).into_owned()
    };
    if out.len() > *remaining {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF text extraction exceeded safe expansion budget",
        ));
    }
    Ok(out)
}

fn flush_text_window(
    buf: &mut String,
    member: Option<&str>,
    final_flush: bool,
) -> Result<(), OutboundUploadViolation> {
    if buf.is_empty() || (!final_flush && buf.len() < IMAGE_SCAN_CHUNK) {
        return Ok(());
    }
    scan_bytes_in_scope(buf.as_bytes(), SecretMatchScope::AllText, member, 0, true)?;
    if final_flush {
        buf.clear();
    } else {
        let mut cut = buf.len().saturating_sub(IMAGE_SCAN_OVERLAP);
        while cut < buf.len() && !buf.is_char_boundary(cut) {
            cut += 1;
        }
        buf.drain(..cut);
    }
    Ok(())
}

fn inspect_operand_value(
    val: &Pv,
    spaced: &mut String,
    compact: &mut String,
    depth: usize,
    member: Option<&str>,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF content operand nesting limit exceeded",
        ));
    }
    budget.spend(1, member)?;
    match val {
        Pv::Str(raw) if !raw.is_empty() => {
            let decoded = decode_pdf_text_bytes(raw);
            scan_bytes_in_scope(&decoded, SecretMatchScope::AllText, member, 0, true)?;
        }
        Pv::Arr(items) | Pv::Ambiguous(items) => {
            for item in items {
                inspect_operand_value(item, spaced, compact, depth + 1, member, budget)?;
            }
        }
        Pv::Dict(dict) => {
            for (k, v) in dict {
                if matches!(k.as_str(), "ActualText" | "Alt" | "E")
                    && let Pv::Str(raw) = v
                {
                    let decoded = decode_pdf_text_bytes(raw);
                    let text = String::from_utf8_lossy(&decoded);
                    spaced.push_str(&text);
                    compact.push_str(&text);
                }
                inspect_operand_value(v, spaced, compact, depth + 1, member, budget)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Resolves active ToUnicode CMaps for `font` at revision `cutoff` (or all revisions if `None`).
/// An explicit local binding with an empty `Vec` (e.g. ordinary Helvetica `/F1` with no `/ToUnicode`)
/// stays plain-text and NEVER falls back to unrelated pages' same-name CMaps.
fn resolve_active_cmaps<'a>(
    font: Option<&str>,
    local_fonts: Option<&HashMap<String, Vec<ObjId>>>,
    fallback_fonts: &HashMap<String, Vec<ObjId>>,
    cmaps: &'a HashMap<ObjId, Vec<(usize, ToUnicodeMap)>>,
    cutoff: Option<usize>,
    member: Option<&str>,
) -> Result<Vec<&'a ToUnicodeMap>, OutboundUploadViolation> {
    let Some(name) = font else {
        return Ok(Vec::new());
    };
    let (ids, from_fallback) = match local_fonts.and_then(|m| m.get(name)) {
        Some(v) => (v, false),
        None => match fallback_fonts.get(name) {
            Some(v) => (v, true),
            None => return Ok(Vec::new()),
        },
    };
    if from_fallback && ids.len() > MAX_FONT_CMAP_FANOUT {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "ambiguous fallback PDF font ToUnicode CMap fanout exceeded safe limit",
        ));
    }
    let mut out = Vec::new();
    for id in ids {
        if let Some(revs) = cmaps.get(id) {
            if let Some(c) = cutoff {
                if let Some((_, m)) = revs.iter().rfind(|(off, _)| *off <= c) {
                    if out.len() >= MAX_FONT_CMAP_FANOUT {
                        return Err(pdf_violation(
                            "pdf_limit_exceeded",
                            member,
                            "PDF font ToUnicode CMap fanout exceeded safe limit",
                        ));
                    }
                    out.push(m);
                }
            } else {
                for (_, m) in revs {
                    if out.len() >= MAX_FONT_CMAP_FANOUT {
                        return Err(pdf_violation(
                            "pdf_limit_exceeded",
                            member,
                            "PDF font ToUnicode CMap revision fanout exceeded safe limit",
                        ));
                    }
                    out.push(m);
                }
            }
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)] // reason: text emitter updates primary + separate per-CMap alternate buffers preserving surrounding runs
fn emit_decoded_str(
    raw: &[u8],
    maps: &[&ToUnicodeMap],
    spaced: &mut String,
    compact: &mut String,
    alt_bufs: &mut Vec<String>,
    remaining: &mut usize,
    total_decompressed: &mut u64,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    let piece = decode_content_string(
        raw,
        maps.first().copied(),
        remaining,
        total_decompressed,
        member,
    )?;
    if maps.len() > 1 {
        let needed = maps.len() - 1;
        while alt_bufs.len() < needed {
            // Seed each newly forked alternate buffer with the accumulated surrounding prefix so
            // cross-run strings like `AB + (CD | XY) + EF` reconstruct both `ABCDEF` and `ABXYEF`.
            alt_bufs.push(spaced.clone());
        }
        for (idx, alt) in alt_bufs.iter_mut().enumerate() {
            if let Some(&extra) = maps.get(idx + 1) {
                let decoded =
                    decode_content_string(raw, Some(extra), remaining, total_decompressed, member)?;
                alt.push_str(&decoded);
            } else {
                alt.push_str(&piece);
            }
        }
    } else {
        for alt in alt_bufs.iter_mut() {
            alt.push_str(&piece);
        }
    }
    spaced.push_str(&piece);
    compact.push_str(&piece);
    Ok(())
}

/// Scans an ordered sequence of PDF content streams (e.g. a Page's `/Contents` array) while
/// preserving `active_font`, text buffers (`spaced`/`compact`), separate per-CMap alternate
/// buffers (with surrounding runs preserved), and `/ActualText` across stream boundaries under
/// strict byte and work bounds.
#[allow(clippy::too_many_arguments)] // reason: sequence scanner needs stream slice, font maps, CMaps, cutoff, and shared budgets
pub(crate) fn scan_content_stream_sequence(
    streams: &[&[u8]],
    local_fonts: Option<&HashMap<String, Vec<ObjId>>>,
    fallback_fonts: &HashMap<String, Vec<ObjId>>,
    cmaps: &HashMap<ObjId, Vec<(usize, ToUnicodeMap)>>,
    cutoff: Option<usize>,
    member: Option<&str>,
    total_decompressed: &mut u64,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    let mut active_font: Option<String> = None;
    let mut spaced = String::new();
    let mut compact = String::new();
    let mut alt_bufs: Vec<String> = Vec::new();
    let mut remaining = MAX_PDF_STREAM_BYTES;

    for &data in streams {
        // Charge aggregate content-stream input bytes upfront (including comment/whitespace-only
        // streams) so shared-stream replays cannot perform unbounded scanning work.
        budget.charge_content_bytes(data.len(), member)?;
        let mut lx = Lexer::new(data, 0);
        let mut operands: Vec<Pv> = Vec::new();
        // Monotonic cursor for delimiter-aware `EI` scanning so repeated `BI` tokens or
        // non-delimited `EI` substrings can never rescan the stream suffix quadratically.
        let mut ei_scan_from = 0usize;

        loop {
            budget.spend(1, member)?;
            match lx.next() {
                Tok::Eof => break,
                Tok::Kw(op) => {
                    match op.as_str() {
                        "BI" if ei_scan_from < data.len() => {
                            let id_limit = data.len().min(lx.pos + MAX_INLINE_IMG_HEADER);
                            if let Some(id_pos) = find_subslice(&data[..id_limit], b"ID", lx.pos)
                                && data.get(id_pos + 2).is_some_and(|&c| is_ws(c))
                            {
                                let mut probe = (id_pos + 3).max(ei_scan_from);
                                let mut found_ei = None;
                                while let Some(ei_pos) = find_subslice(data, b"EI", probe) {
                                    ei_scan_from = ei_pos + 2;
                                    if data.get(ei_pos - 1).is_some_and(|&c| is_ws(c))
                                        && data
                                            .get(ei_pos + 2)
                                            .is_none_or(|&c| is_ws(c) || is_delim(c))
                                    {
                                        found_ei = Some(ei_pos + 2);
                                        break;
                                    }
                                    probe = ei_pos + 2;
                                }
                                if let Some(next_pos) = found_ei {
                                    lx.pos = next_pos;
                                } else {
                                    ei_scan_from = data.len();
                                }
                            }
                        }
                        "Tf" => {
                            if operands.len() >= 2
                                && let Pv::Name(ref font_name) = operands[operands.len() - 2]
                            {
                                active_font = Some(font_name.clone());
                            }
                        }
                        "Tj" | "'" | "\"" => {
                            if let Some(Pv::Str(s)) = operands.last() {
                                let maps = resolve_active_cmaps(
                                    active_font.as_deref(),
                                    local_fonts,
                                    fallback_fonts,
                                    cmaps,
                                    cutoff,
                                    member,
                                )?;
                                if op != "Tj" {
                                    spaced.push('\n');
                                    compact.push('\n');
                                    for alt in &mut alt_bufs {
                                        alt.push('\n');
                                    }
                                }
                                emit_decoded_str(
                                    s,
                                    &maps,
                                    &mut spaced,
                                    &mut compact,
                                    &mut alt_bufs,
                                    &mut remaining,
                                    total_decompressed,
                                    member,
                                )?;
                            }
                        }
                        "TJ" => {
                            if let Some(Pv::Arr(items)) = operands.last() {
                                let maps = resolve_active_cmaps(
                                    active_font.as_deref(),
                                    local_fonts,
                                    fallback_fonts,
                                    cmaps,
                                    cutoff,
                                    member,
                                )?;
                                for item in items {
                                    match item {
                                        Pv::Str(s) => emit_decoded_str(
                                            s,
                                            &maps,
                                            &mut spaced,
                                            &mut compact,
                                            &mut alt_bufs,
                                            &mut remaining,
                                            total_decompressed,
                                            member,
                                        )?,
                                        Pv::Int(n) if *n < -200 => {
                                            spaced.push(' ');
                                            for alt in &mut alt_bufs {
                                                alt.push(' ');
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        "Td" | "TD" | "Tm" | "T*" | "ET" => {
                            spaced.push('\n');
                            compact.push('\n');
                            for alt in &mut alt_bufs {
                                if !alt.is_empty() {
                                    alt.push('\n');
                                }
                            }
                        }
                        _ => {
                            for operand in &operands {
                                inspect_operand_value(
                                    operand,
                                    &mut spaced,
                                    &mut compact,
                                    0,
                                    member,
                                    budget,
                                )?;
                            }
                        }
                    }
                    flush_text_window(&mut spaced, member, false)?;
                    flush_text_window(&mut compact, member, false)?;
                    for alt in &mut alt_bufs {
                        flush_text_window(alt, member, false)?;
                    }
                    operands.clear();
                }
                tok => {
                    if let Some(v) = parse_value(&mut lx, 1, Some(tok), budget, member)? {
                        operands.push(v);
                        if operands.len() > 64 {
                            operands.remove(0);
                        }
                    }
                }
            }
        }
        for operand in &operands {
            inspect_operand_value(operand, &mut spaced, &mut compact, 0, member, budget)?;
        }
    }

    flush_text_window(&mut spaced, member, true)?;
    flush_text_window(&mut compact, member, true)?;
    for alt in &mut alt_bufs {
        flush_text_window(alt, member, true)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
