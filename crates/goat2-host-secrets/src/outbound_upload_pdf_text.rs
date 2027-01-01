//! PDF `/ToUnicode` CMap parsing, per-font resource indexing, ordered page `/Contents` state
//! tracking, `/ActualText` extraction, and bounded text scanning for `outbound_upload_pdf`.

use std::collections::HashMap;

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::MAX_ARCHIVE_TOTAL_BYTES;
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
use crate::outbound_upload_pdf_filters::{
    IMAGE_SCAN_CHUNK, IMAGE_SCAN_OVERLAP, MAX_PDF_STREAM_BYTES, pdf_violation,
};
use crate::outbound_upload_pdf_syntax::{
    Lexer, MAX_PDF_NESTING, ObjId, PdfBudget, Pv, Tok, decode_pdf_text_bytes, find_subslice,
    is_delim, is_ws, parse_value, resolve_dict,
};

const MAX_PDF_CMAP_ENTRIES: usize = 1_000_000;
const MAX_CMAP_DST_BYTES: usize = 64;
const MAX_FONT_CMAP_FANOUT: usize = 8;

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
                            if budget.cmap_entries > MAX_PDF_CMAP_ENTRIES {
                                return Err(pdf_violation(
                                    "pdf_limit_exceeded",
                                    member,
                                    "PDF ToUnicode CMap entry limit exceeded",
                                ));
                            }
                            if dst.len() > MAX_CMAP_DST_BYTES {
                                return Err(pdf_violation(
                                    "pdf_limit_exceeded",
                                    member,
                                    "PDF ToUnicode CMap destination exceeds safe length",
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
                                            if budget.cmap_entries > MAX_PDF_CMAP_ENTRIES {
                                                return Err(pdf_violation(
                                                    "pdf_limit_exceeded",
                                                    member,
                                                    "PDF ToUnicode CMap entry limit exceeded",
                                                ));
                                            }
                                            if dst.len() > MAX_CMAP_DST_BYTES {
                                                return Err(pdf_violation(
                                                    "pdf_limit_exceeded",
                                                    member,
                                                    "PDF ToUnicode CMap destination exceeds safe length",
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

fn collect_font_cmaps_from_resources(
    res_dict: &HashMap<String, Pv>,
    objects: &HashMap<ObjId, Pv>,
    out: &mut HashMap<String, Vec<ObjId>>,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    let Some(fonts) = resolve_dict(objects, res_dict.get("Font")) else {
        return Ok(());
    };
    for (font_name, font_val) in fonts {
        let Some(font_dict) = resolve_dict(objects, Some(font_val)) else {
            continue;
        };
        if let Some(Pv::Ref(cmap_id)) = font_dict.get("ToUnicode") {
            let entry = out.entry(font_name.clone()).or_default();
            if !entry.contains(cmap_id) {
                if entry.len() >= MAX_FONT_CMAP_FANOUT {
                    return Err(pdf_violation(
                        "pdf_limit_exceeded",
                        member,
                        "PDF font ToUnicode CMap fanout exceeds safe scan limit",
                    ));
                }
                entry.push(*cmap_id);
            }
        }
    }
    Ok(())
}

fn resolve_inherited_resources<'a>(
    dict: &'a HashMap<String, Pv>,
    objects: &'a HashMap<ObjId, Pv>,
) -> Option<&'a HashMap<String, Pv>> {
    if let Some(res) = resolve_dict(objects, dict.get("Resources")) {
        return Some(res);
    }
    let mut parent = resolve_dict(objects, dict.get("Parent"));
    for _ in 0..16 {
        let Some(p) = parent else { break };
        if let Some(res) = resolve_dict(objects, p.get("Resources")) {
            return Some(res);
        }
        parent = resolve_dict(objects, p.get("Parent"));
    }
    None
}

pub(crate) struct PageContentPlan {
    pub(crate) stream_ids: Vec<ObjId>,
    pub(crate) fonts: HashMap<String, Vec<ObjId>>,
}

pub(crate) struct ContentScanPlan {
    pub(crate) pages: Vec<PageContentPlan>,
    pub(crate) stream_fonts: HashMap<ObjId, HashMap<String, Vec<ObjId>>>,
    pub(crate) fallback_fonts: HashMap<String, Vec<ObjId>>,
}

pub(crate) fn build_content_scan_plan<'a>(
    objects: &HashMap<ObjId, Pv>,
    all_values: &[Pv],
    stream_dicts: impl Iterator<Item = (ObjId, &'a HashMap<String, Pv>)>,
    member: Option<&str>,
) -> Result<ContentScanPlan, OutboundUploadViolation> {
    let mut pages = Vec::new();
    let mut stream_fonts: HashMap<ObjId, HashMap<String, Vec<ObjId>>> = HashMap::new();
    let mut fallback_fonts: HashMap<String, Vec<ObjId>> = HashMap::new();

    for val in all_values {
        let Pv::Dict(d) = val else { continue };
        let res = resolve_inherited_resources(d, objects);
        if let Some(r) = res {
            collect_font_cmaps_from_resources(r, objects, &mut fallback_fonts, member)?;
        }
        if let Some(contents) = d.get("Contents") {
            let mut ids = Vec::new();
            match contents {
                Pv::Ref(id) => ids.push(*id),
                Pv::Arr(arr) => {
                    for item in arr {
                        if let Pv::Ref(id) = item {
                            ids.push(*id);
                        }
                    }
                }
                _ => {}
            }
            if !ids.is_empty() {
                let mut page_fonts = HashMap::new();
                if let Some(r) = res {
                    collect_font_cmaps_from_resources(r, objects, &mut page_fonts, member)?;
                    for &sid in &ids {
                        let entry = stream_fonts.entry(sid).or_default();
                        collect_font_cmaps_from_resources(r, objects, entry, member)?;
                    }
                }
                pages.push(PageContentPlan {
                    stream_ids: ids,
                    fonts: page_fonts,
                });
            }
        }
    }
    for (obj_id, dict) in stream_dicts {
        if let Some(r) = resolve_dict(objects, dict.get("Resources")) {
            let entry = stream_fonts.entry(obj_id).or_default();
            collect_font_cmaps_from_resources(r, objects, entry, member)?;
            collect_font_cmaps_from_resources(r, objects, &mut fallback_fonts, member)?;
        }
    }
    Ok(ContentScanPlan {
        pages,
        stream_fonts,
        fallback_fonts,
    })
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
        let keep_target = buf.len().saturating_sub(IMAGE_SCAN_OVERLAP);
        let mut cut = keep_target;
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
        Pv::Arr(items) => {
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

/// Scans an ordered sequence of PDF content streams (e.g. a Page's `/Contents` array) while
/// preserving `active_font`, text buffers (`spaced`/`compact`), and `/ActualText` across stream
/// boundaries under strict expansion and memory bounds.
#[allow(clippy::too_many_arguments)] // reason: sequence scanner needs stream slice, font maps, CMaps, and shared budgets
pub(crate) fn scan_content_stream_sequence(
    streams: &[&[u8]],
    stream_fonts: Option<&HashMap<String, Vec<ObjId>>>,
    fallback_fonts: &HashMap<String, Vec<ObjId>>,
    cmaps: &HashMap<ObjId, ToUnicodeMap>,
    member: Option<&str>,
    total_decompressed: &mut u64,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    let mut active_font: Option<String> = None;
    let mut spaced = String::new();
    let mut compact = String::new();
    let mut alt_spaced = String::new();
    let mut remaining = MAX_PDF_STREAM_BYTES;

    let active_cmaps = |font: Option<&str>| -> Vec<&ToUnicodeMap> {
        let Some(name) = font else {
            return Vec::new();
        };
        let ids = stream_fonts
            .and_then(|m| m.get(name))
            .or_else(|| fallback_fonts.get(name));
        let Some(ids) = ids else {
            return Vec::new();
        };
        ids.iter().filter_map(|id| cmaps.get(id)).collect()
    };

    for &data in streams {
        let mut lx = Lexer::new(data, 0);
        let mut operands: Vec<Pv> = Vec::new();

        loop {
            budget.spend(1, member)?;
            match lx.next() {
                Tok::Eof => break,
                Tok::Kw(op) => {
                    match op.as_str() {
                        "BI" => {
                            if let Some(id_pos) = find_subslice(data, b"ID", lx.pos)
                                && data.get(id_pos + 2).is_some_and(|&c| is_ws(c))
                                && let Some(ei_pos) = find_subslice(data, b"EI", id_pos + 3)
                                && data.get(ei_pos - 1).is_some_and(|&c| is_ws(c))
                                && data
                                    .get(ei_pos + 2)
                                    .is_none_or(|&c| is_ws(c) || is_delim(c))
                            {
                                lx.pos = ei_pos + 2;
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
                                let maps = active_cmaps(active_font.as_deref());
                                let piece = decode_content_string(
                                    s,
                                    maps.first().copied(),
                                    &mut remaining,
                                    total_decompressed,
                                    member,
                                )?;
                                if op != "Tj" {
                                    spaced.push('\n');
                                    compact.push('\n');
                                }
                                spaced.push_str(&piece);
                                compact.push_str(&piece);
                                for extra in maps.iter().skip(1) {
                                    let alt = decode_content_string(
                                        s,
                                        Some(extra),
                                        &mut remaining,
                                        total_decompressed,
                                        member,
                                    )?;
                                    alt_spaced.push_str(&alt);
                                }
                            }
                        }
                        "TJ" => {
                            if let Some(Pv::Arr(items)) = operands.last() {
                                let maps = active_cmaps(active_font.as_deref());
                                for item in items {
                                    match item {
                                        Pv::Str(s) => {
                                            let piece = decode_content_string(
                                                s,
                                                maps.first().copied(),
                                                &mut remaining,
                                                total_decompressed,
                                                member,
                                            )?;
                                            spaced.push_str(&piece);
                                            compact.push_str(&piece);
                                            for extra in maps.iter().skip(1) {
                                                let alt = decode_content_string(
                                                    s,
                                                    Some(extra),
                                                    &mut remaining,
                                                    total_decompressed,
                                                    member,
                                                )?;
                                                alt_spaced.push_str(&alt);
                                            }
                                        }
                                        Pv::Int(n) if *n < -200 => spaced.push(' '),
                                        _ => {}
                                    }
                                }
                            }
                        }
                        "Td" | "TD" | "Tm" | "T*" | "ET" => {
                            spaced.push('\n');
                            compact.push('\n');
                            if !alt_spaced.is_empty() {
                                alt_spaced.push('\n');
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
                    flush_text_window(&mut alt_spaced, member, false)?;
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
    flush_text_window(&mut alt_spaced, member, true)?;
    Ok(())
}
