//! PDF `/ToUnicode` CMap parsing, shared resource indexing, role/page planning, ordered page
//! `/Contents` state tracking, `/ActualText` extraction, and bounded text scanning.

use std::collections::{HashMap, HashSet};

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::MAX_ARCHIVE_TOTAL_BYTES;
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
use crate::outbound_upload_pdf_filters::{
    IMAGE_SCAN_CHUNK, IMAGE_SCAN_OVERLAP, MAX_PDF_STREAM_BYTES, pdf_violation,
};
use crate::outbound_upload_pdf_syntax::{
    Lexer, MAX_PDF_NESTING, ObjId, PdfBudget, Pv, Tok, decode_pdf_text_bytes, find_subslice,
    is_delim, is_ws, parse_value, resolve, resolve_dict,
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

fn collect_tounicode_refs(val: &Pv, out: &mut Vec<ObjId>) {
    match val {
        Pv::Ref(id) if !out.contains(id) => {
            out.push(*id);
        }
        Pv::Ambiguous(items) => {
            for item in items {
                collect_tounicode_refs(item, out);
            }
        }
        _ => {}
    }
}

fn build_resource_font_map(
    res_dict: &HashMap<String, Pv>,
    objects: &HashMap<ObjId, Pv>,
    fallback_fonts: &mut HashMap<String, Vec<ObjId>>,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<HashMap<String, Vec<ObjId>>, OutboundUploadViolation> {
    let mut local = HashMap::new();
    let Some(fonts) = resolve_dict(objects, res_dict.get("Font")) else {
        return Ok(local);
    };
    for (font_name, font_val) in fonts {
        budget.spend(1, member)?;
        let Some(font_dict) = resolve_dict(objects, Some(font_val)) else {
            continue;
        };
        let Some(tu_val) = font_dict.get("ToUnicode") else {
            continue;
        };
        let mut cmap_ids = Vec::new();
        collect_tounicode_refs(tu_val, &mut cmap_ids);
        if cmap_ids.is_empty() {
            continue;
        }
        if cmap_ids.len() > MAX_FONT_CMAP_FANOUT {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF font ToUnicode CMap fanout exceeds safe scan limit",
            ));
        }
        budget.charge_retained(font_name.len().saturating_add(cmap_ids.len() * 16), member)?;
        let fb = fallback_fonts.entry(font_name.clone()).or_default();
        for &cid in &cmap_ids {
            // Cap stored fallback entries at MAX_FONT_CMAP_FANOUT + 1 (sentinel for ambiguous
            // fallback) without failing benign multi-page merges whose pages have unique maps.
            if fb.len() <= MAX_FONT_CMAP_FANOUT && !fb.contains(&cid) {
                budget.charge_retained(16, member)?;
                fb.push(cid);
            }
        }
        local.insert(font_name.clone(), cmap_ids);
    }
    Ok(local)
}

fn resolve_contents_stream_ids(
    val: Option<&Pv>,
    objects: &HashMap<ObjId, Pv>,
    out: &mut Vec<ObjId>,
    depth: usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF /Contents nesting depth exceeded",
        ));
    }
    let Some(v) = val else { return Ok(()) };
    budget.spend(1, member)?;
    match v {
        Pv::Ref(id) => {
            if let Some(Pv::Arr(items)) = objects.get(id) {
                for item in items {
                    resolve_contents_stream_ids(
                        Some(item),
                        objects,
                        out,
                        depth + 1,
                        budget,
                        member,
                    )?;
                }
            } else {
                out.push(*id);
            }
        }
        Pv::Arr(items) | Pv::Ambiguous(items) => {
            for item in items {
                resolve_contents_stream_ids(Some(item), objects, out, depth + 1, budget, member)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn collect_refs_recursive(
    val: Option<&Pv>,
    objects: &HashMap<ObjId, Pv>,
    out: &mut HashSet<ObjId>,
    depth: usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF role reference nesting depth exceeded",
        ));
    }
    let Some(v) = val else { return Ok(()) };
    budget.spend(1, member)?;
    match v {
        Pv::Ref(id) => {
            out.insert(*id);
            if let Some(Pv::Arr(items)) = objects.get(id) {
                for item in items {
                    collect_refs_recursive(Some(item), objects, out, depth + 1, budget, member)?;
                }
            }
        }
        Pv::Arr(items) | Pv::Ambiguous(items) => {
            for item in items {
                collect_refs_recursive(Some(item), objects, out, depth + 1, budget, member)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) struct PageContentPlan {
    pub(crate) stream_ids: Vec<ObjId>,
    pub(crate) res_idx: Option<usize>,
}

pub(crate) struct PdfRoleAndContentPlan {
    pub(crate) embedded_file_objs: HashSet<ObjId>,
    pub(crate) non_image_role_objs: HashSet<ObjId>,
    pub(crate) resource_maps: Vec<HashMap<String, Vec<ObjId>>>,
    pub(crate) pages: Vec<PageContentPlan>,
    pub(crate) stream_res: HashMap<ObjId, usize>,
    pub(crate) fallback_fonts: HashMap<String, Vec<ObjId>>,
}

struct PlanBuilder<'a> {
    objects: &'a HashMap<ObjId, Pv>,
    embedded_file_objs: HashSet<ObjId>,
    non_image_role_objs: HashSet<ObjId>,
    resource_maps: Vec<HashMap<String, Vec<ObjId>>>,
    indirect_res_cache: HashMap<ObjId, usize>,
    pages: Vec<PageContentPlan>,
    stream_res: HashMap<ObjId, usize>,
    fallback_fonts: HashMap<String, Vec<ObjId>>,
    member: Option<&'a str>,
}

impl<'a> PlanBuilder<'a> {
    fn intern_resources(
        &mut self,
        res_val: Option<&Pv>,
        budget: &mut PdfBudget,
    ) -> Result<Option<usize>, OutboundUploadViolation> {
        let Some(val) = res_val else {
            return Ok(None);
        };
        if let Pv::Ref(res_id) = val {
            if let Some(&idx) = self.indirect_res_cache.get(res_id) {
                return Ok(Some(idx));
            }
            let Some(res_dict) = resolve_dict(self.objects, Some(val)) else {
                return Ok(None);
            };
            let map = build_resource_font_map(
                res_dict,
                self.objects,
                &mut self.fallback_fonts,
                budget,
                self.member,
            )?;
            let idx = self.resource_maps.len();
            self.resource_maps.push(map);
            self.indirect_res_cache.insert(*res_id, idx);
            return Ok(Some(idx));
        }
        let Some(res_dict) = resolve_dict(self.objects, Some(val)) else {
            return Ok(None);
        };
        let map = build_resource_font_map(
            res_dict,
            self.objects,
            &mut self.fallback_fonts,
            budget,
            self.member,
        )?;
        let idx = self.resource_maps.len();
        self.resource_maps.push(map);
        Ok(Some(idx))
    }

    fn resolve_inherited_res_idx(
        &mut self,
        dict: &HashMap<String, Pv>,
        budget: &mut PdfBudget,
    ) -> Result<Option<usize>, OutboundUploadViolation> {
        if let Some(idx) = self.intern_resources(dict.get("Resources"), budget)? {
            return Ok(Some(idx));
        }
        let mut parent = resolve_dict(self.objects, dict.get("Parent"));
        for _ in 0..16 {
            let Some(p) = parent else { break };
            if let Some(idx) = self.intern_resources(p.get("Resources"), budget)? {
                return Ok(Some(idx));
            }
            parent = resolve_dict(self.objects, p.get("Parent"));
        }
        Ok(None)
    }

    fn visit_value(
        &mut self,
        val: &Pv,
        depth: usize,
        budget: &mut PdfBudget,
    ) -> Result<(), OutboundUploadViolation> {
        if depth > MAX_PDF_NESTING {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                self.member,
                "PDF structure nesting depth exceeded during planning",
            ));
        }
        budget.spend(1, self.member)?;
        match val {
            Pv::Arr(items) | Pv::Ambiguous(items) => {
                for item in items {
                    self.visit_value(item, depth + 1, budget)?;
                }
            }
            Pv::Dict(d) => {
                if let Some(ef_val) = d.get("EF") {
                    self.visit_ef_value(ef_val, 0, budget)?;
                }
                for key in [
                    "Contents",
                    "Metadata",
                    "ToUnicode",
                    "JS",
                    "OpenAction",
                    "AA",
                ] {
                    if let Some(v) = d.get(key) {
                        collect_refs_recursive(
                            Some(v),
                            self.objects,
                            &mut self.non_image_role_objs,
                            0,
                            budget,
                            self.member,
                        )?;
                    }
                }
                if let Some(contents_val) = d.get("Contents") {
                    let mut ids = Vec::new();
                    resolve_contents_stream_ids(
                        Some(contents_val),
                        self.objects,
                        &mut ids,
                        0,
                        budget,
                        self.member,
                    )?;
                    if !ids.is_empty() {
                        let res_idx = self.resolve_inherited_res_idx(d, budget)?;
                        if let Some(idx) = res_idx {
                            for &sid in &ids {
                                self.stream_res.entry(sid).or_insert(idx);
                            }
                        }
                        self.pages.push(PageContentPlan {
                            stream_ids: ids,
                            res_idx,
                        });
                    }
                }
                for v in d.values() {
                    self.visit_value(v, depth + 1, budget)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn visit_ef_value(
        &mut self,
        val: &Pv,
        depth: usize,
        budget: &mut PdfBudget,
    ) -> Result<(), OutboundUploadViolation> {
        if depth > MAX_PDF_NESTING {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                self.member,
                "PDF /EF nesting depth exceeded",
            ));
        }
        match val {
            Pv::Ambiguous(items) => {
                for item in items {
                    self.visit_ef_value(item, depth + 1, budget)?;
                }
            }
            _ => {
                if let Some(Pv::Dict(ef)) = resolve(self.objects, Some(val)) {
                    for v in ef.values() {
                        collect_refs_recursive(
                            Some(v),
                            self.objects,
                            &mut self.embedded_file_objs,
                            0,
                            budget,
                            self.member,
                        )?;
                        collect_refs_recursive(
                            Some(v),
                            self.objects,
                            &mut self.non_image_role_objs,
                            0,
                            budget,
                            self.member,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Shared bounded traversal that collects both stream roles (`/EF`, `/Contents`, `/Metadata`,
/// `/ToUnicode`, `/JS`, `/OpenAction`, `/AA` — including nested direct dicts and indirect
/// `/Contents` arrays) and shared, deduplicated Page/Form font resource maps.
pub(crate) fn build_roles_and_content_plan<'a>(
    objects: &'a HashMap<ObjId, Pv>,
    all_values: &[Pv],
    trailers: &[HashMap<String, Pv>],
    stream_dicts: impl Iterator<Item = (ObjId, &'a HashMap<String, Pv>)>,
    budget: &mut PdfBudget,
    member: Option<&'a str>,
) -> Result<PdfRoleAndContentPlan, OutboundUploadViolation> {
    let mut b = PlanBuilder {
        objects,
        embedded_file_objs: HashSet::new(),
        non_image_role_objs: HashSet::new(),
        resource_maps: Vec::new(),
        indirect_res_cache: HashMap::new(),
        pages: Vec::new(),
        stream_res: HashMap::new(),
        fallback_fonts: HashMap::new(),
        member,
    };
    for val in all_values {
        b.visit_value(val, 0, budget)?;
    }
    for t in trailers {
        b.visit_value(&Pv::Dict(t.clone()), 0, budget)?;
    }
    for (obj_id, dict) in stream_dicts {
        if let Some(idx) = b.intern_resources(dict.get("Resources"), budget)? {
            b.stream_res.entry(obj_id).or_insert(idx);
        }
    }
    Ok(PdfRoleAndContentPlan {
        embedded_file_objs: b.embedded_file_objs,
        non_image_role_objs: b.non_image_role_objs,
        resource_maps: b.resource_maps,
        pages: b.pages,
        stream_res: b.stream_res,
        fallback_fonts: b.fallback_fonts,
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

fn resolve_active_cmaps<'a>(
    font: Option<&str>,
    local_fonts: Option<&HashMap<String, Vec<ObjId>>>,
    fallback_fonts: &HashMap<String, Vec<ObjId>>,
    cmaps: &'a HashMap<ObjId, Vec<ToUnicodeMap>>,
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
            for m in revs {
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
    Ok(out)
}

/// Scans an ordered sequence of PDF content streams (e.g. a Page's `/Contents` array) while
/// preserving `active_font`, text buffers (`spaced`/`compact`), and `/ActualText` across stream
/// boundaries under strict expansion and memory bounds.
#[allow(clippy::too_many_arguments)] // reason: sequence scanner needs stream slice, font maps, CMaps, and shared budgets
pub(crate) fn scan_content_stream_sequence(
    streams: &[&[u8]],
    local_fonts: Option<&HashMap<String, Vec<ObjId>>>,
    fallback_fonts: &HashMap<String, Vec<ObjId>>,
    cmaps: &HashMap<ObjId, Vec<ToUnicodeMap>>,
    member: Option<&str>,
    total_decompressed: &mut u64,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    let mut active_font: Option<String> = None;
    let mut spaced = String::new();
    let mut compact = String::new();
    let mut alt_spaced = String::new();
    let mut remaining = MAX_PDF_STREAM_BYTES;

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
                                let maps = resolve_active_cmaps(
                                    active_font.as_deref(),
                                    local_fonts,
                                    fallback_fonts,
                                    cmaps,
                                    member,
                                )?;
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
                                let maps = resolve_active_cmaps(
                                    active_font.as_deref(),
                                    local_fonts,
                                    fallback_fonts,
                                    cmaps,
                                    member,
                                )?;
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

#[cfg(test)]
#[path = "outbound_upload_pdf_text_tests.rs"]
mod tests;
