//! PDF `/ToUnicode` CMap parsing, per-font resource indexing, and content-stream text
//! extraction (`Tj`, `TJ`, `'`, `"`) for `outbound_upload_pdf`.

use std::collections::HashMap;

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
use crate::outbound_upload_pdf_filters::pdf_violation;
use crate::outbound_upload_pdf_syntax::{
    Lexer, PdfBudget, Pv, Tok, decode_pdf_text_bytes, find_subslice, is_delim, is_ws, parse_value,
    resolve_dict,
};

const MAX_PDF_CMAP_ENTRIES: usize = 1_000_000;

#[derive(Default)]
pub(crate) struct ToUnicodeMap {
    pub(crate) entries: HashMap<(u8, u32), String>,
    pub(crate) widths: Vec<u8>,
}

impl ToUnicodeMap {
    fn insert(&mut self, width: u8, code: u32, text: String) {
        if !self.widths.contains(&width) {
            self.widths.push(width);
            self.widths.sort_unstable_by(|a, b| b.cmp(a));
        }
        self.entries.insert((width, code), text);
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
                            map.insert(src.len() as u8, code, utf16be_bytes_to_string(&dst));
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
                                for code in lo..=hi {
                                    budget.cmap_entries += 1;
                                    if budget.cmap_entries > MAX_PDF_CMAP_ENTRIES {
                                        return Err(pdf_violation(
                                            "pdf_limit_exceeded",
                                            member,
                                            "PDF ToUnicode CMap entry limit exceeded",
                                        ));
                                    }
                                    map.insert(width, code, utf16be_bytes_to_string(&dst));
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
                                            map.insert(width, code, utf16be_bytes_to_string(&dst));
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
    objects: &HashMap<u64, Pv>,
    out: &mut HashMap<String, Vec<u64>>,
) {
    let Some(fonts) = resolve_dict(objects, res_dict.get("Font")) else {
        return;
    };
    for (font_name, font_val) in fonts {
        let Some(font_dict) = resolve_dict(objects, Some(font_val)) else {
            continue;
        };
        if let Some(Pv::Ref(cmap_id)) = font_dict.get("ToUnicode") {
            let entry = out.entry(font_name.clone()).or_default();
            if !entry.contains(cmap_id) {
                entry.push(*cmap_id);
            }
        }
    }
}

fn resolve_inherited_resources<'a>(
    dict: &'a HashMap<String, Pv>,
    objects: &'a HashMap<u64, Pv>,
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

pub(crate) type FontCmapIndex = (
    HashMap<u64, HashMap<String, Vec<u64>>>,
    HashMap<String, Vec<u64>>,
);

pub(crate) fn build_font_cmap_index<'a>(
    objects: &HashMap<u64, Pv>,
    all_values: &[Pv],
    stream_dicts: impl Iterator<Item = (u64, &'a HashMap<String, Pv>)>,
) -> FontCmapIndex {
    let mut stream_fonts: HashMap<u64, HashMap<String, Vec<u64>>> = HashMap::new();
    let mut fallback_fonts: HashMap<String, Vec<u64>> = HashMap::new();

    for val in all_values {
        let Pv::Dict(d) = val else { continue };
        let Some(res) = resolve_inherited_resources(d, objects) else {
            continue;
        };
        collect_font_cmaps_from_resources(res, objects, &mut fallback_fonts);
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
            for stream_id in ids {
                let entry = stream_fonts.entry(stream_id).or_default();
                collect_font_cmaps_from_resources(res, objects, entry);
            }
        }
    }
    for (obj_num, dict) in stream_dicts {
        if let Some(res) = resolve_dict(objects, dict.get("Resources")) {
            let entry = stream_fonts.entry(obj_num).or_default();
            collect_font_cmaps_from_resources(res, objects, entry);
            collect_font_cmaps_from_resources(res, objects, &mut fallback_fonts);
        }
    }
    (stream_fonts, fallback_fonts)
}

fn decode_content_string(raw: &[u8], cmap: Option<&ToUnicodeMap>) -> String {
    if let Some(map) = cmap
        && !map.entries.is_empty()
    {
        let mut out = String::new();
        let mut i = 0usize;
        let mut mapped_any = false;
        while i < raw.len() {
            let mut matched = false;
            for &width in &map.widths {
                let w = usize::from(width);
                if w > 0
                    && i + w <= raw.len()
                    && let Some(code) = hex_bytes_to_u32(&raw[i..i + w])
                    && let Some(s) = map.entries.get(&(width, code))
                {
                    out.push_str(s);
                    i += w;
                    mapped_any = true;
                    matched = true;
                    break;
                }
            }
            if !matched {
                out.push(char::from(raw[i]));
                i += 1;
            }
        }
        if mapped_any {
            return out;
        }
    }
    let decoded = decode_pdf_text_bytes(raw);
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Extracts visible text from PDF content-stream operators (`Tj`, `TJ`, `'`, `"`) while tracking
/// `Tf` font selections so each font uses only its own `/ToUnicode` CMap(s) without cross-font
/// glyph collisions or corrupting plain-ASCII fonts.
pub(crate) fn scan_content_stream_text(
    data: &[u8],
    stream_fonts: Option<&HashMap<String, Vec<u64>>>,
    fallback_fonts: &HashMap<String, Vec<u64>>,
    cmaps: &HashMap<u64, ToUnicodeMap>,
    member: Option<&str>,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    if find_subslice(data, b"Tj", 0).is_none()
        && find_subslice(data, b"TJ", 0).is_none()
        && find_subslice(data, b"BT", 0).is_none()
    {
        return Ok(());
    }
    let mut lx = Lexer::new(data, 0);
    let mut operands: Vec<Pv> = Vec::new();
    let mut active_font: Option<String> = None;
    let mut spaced = String::new();
    let mut compact = String::new();
    let mut alt_spaced = String::new();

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
                            let piece = decode_content_string(s, maps.first().copied());
                            if op != "Tj" {
                                spaced.push('\n');
                                compact.push('\n');
                            }
                            spaced.push_str(&piece);
                            compact.push_str(&piece);
                            for extra in maps.iter().skip(1) {
                                alt_spaced.push_str(&decode_content_string(s, Some(extra)));
                            }
                        }
                    }
                    "TJ" => {
                        if let Some(Pv::Arr(items)) = operands.last() {
                            let maps = active_cmaps(active_font.as_deref());
                            for item in items {
                                match item {
                                    Pv::Str(s) => {
                                        let piece = decode_content_string(s, maps.first().copied());
                                        spaced.push_str(&piece);
                                        compact.push_str(&piece);
                                        for extra in maps.iter().skip(1) {
                                            alt_spaced
                                                .push_str(&decode_content_string(s, Some(extra)));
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
                    _ => {}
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
    if !spaced.is_empty() {
        scan_bytes_in_scope(
            spaced.as_bytes(),
            SecretMatchScope::AllText,
            member,
            0,
            true,
        )?;
    }
    if !compact.is_empty() && compact != spaced {
        scan_bytes_in_scope(
            compact.as_bytes(),
            SecretMatchScope::AllText,
            member,
            0,
            true,
        )?;
    }
    if !alt_spaced.is_empty() {
        scan_bytes_in_scope(
            alt_spaced.as_bytes(),
            SecretMatchScope::AllText,
            member,
            0,
            true,
        )?;
    }
    Ok(())
}
