//! PDF syntax lexer, generation-aware object parser, XRef offset extraction, and string scanning
//! for `outbound_upload_pdf`.

use std::collections::{HashMap, HashSet};

use goat2_secret_redaction::SecretMatchScope;

use super::filters::pdf_violation;
use crate::outbound_upload_guard::{
    OutboundUploadViolation, check_outbound_upload_filename, scan_bytes_in_scope,
};

pub(crate) const MAX_PDF_HEADER_SEARCH: usize = 1024;
pub(crate) const MAX_PDF_OBJECTS: usize = 100_000;
pub(crate) const MAX_PDF_STREAMS: usize = 32_768;
pub(crate) const MAX_PDF_NESTING: usize = 64;
pub(crate) const MAX_PDF_WORK: usize = 4_000_000;
pub(crate) const MAX_PDF_SCAN_BYTES: usize = 256 * 1024 * 1024;
pub(crate) const MAX_PDF_RETAINED_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_PDF_CONTENT_SCAN_BYTES: usize = 128 * 1024 * 1024;

/// Generation-aware indirect object identifier `(obj_num, gen_num)`.
pub(crate) type ObjId = (u64, u16);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Pv {
    Int(i64),
    Real,
    Bool(bool),
    Null,
    Name(String),
    Ref(ObjId),
    Str(Vec<u8>),
    Arr(Vec<Pv>),
    Dict(HashMap<String, Pv>),
    /// Preserves all values when a dictionary repeats the same key; string/role scans inspect
    /// every branch while `resolve_strict` rejects ambiguity.
    Ambiguous(Vec<Pv>),
}

pub(crate) struct PdfBudget {
    pub(crate) work: usize,
    pub(crate) scan_bytes: usize,
    pub(crate) objects: usize,
    pub(crate) streams: usize,
    pub(crate) cmap_entries: usize,
    pub(crate) retained_bytes: usize,
    pub(crate) content_scan_bytes: usize,
}

impl PdfBudget {
    pub(crate) fn new() -> Self {
        Self {
            work: 0,
            scan_bytes: 0,
            objects: 0,
            streams: 0,
            cmap_entries: 0,
            retained_bytes: 0,
            content_scan_bytes: 0,
        }
    }

    pub(crate) fn spend(
        &mut self,
        units: usize,
        member: Option<&str>,
    ) -> Result<(), OutboundUploadViolation> {
        self.work = self.work.saturating_add(units);
        if self.work > MAX_PDF_WORK {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF structural scan work budget exceeded",
            ));
        }
        Ok(())
    }

    pub(crate) fn charge_scan_bytes(
        &mut self,
        bytes: usize,
        member: Option<&str>,
    ) -> Result<(), OutboundUploadViolation> {
        self.scan_bytes = self.scan_bytes.saturating_add(bytes);
        if self.scan_bytes > MAX_PDF_SCAN_BYTES {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF parser scan byte budget exceeded",
            ));
        }
        Ok(())
    }

    pub(crate) fn charge_retained(
        &mut self,
        bytes: usize,
        member: Option<&str>,
    ) -> Result<(), OutboundUploadViolation> {
        self.retained_bytes = self.retained_bytes.saturating_add(bytes);
        if self.retained_bytes > MAX_PDF_RETAINED_BYTES {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF structural scan retained-memory budget exceeded",
            ));
        }
        Ok(())
    }

    pub(crate) fn charge_content_bytes(
        &mut self,
        bytes: usize,
        member: Option<&str>,
    ) -> Result<(), OutboundUploadViolation> {
        self.content_scan_bytes = self.content_scan_bytes.saturating_add(bytes);
        if self.content_scan_bytes > MAX_PDF_CONTENT_SCAN_BYTES {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "PDF content-stream scan byte budget exceeded",
            ));
        }
        Ok(())
    }
}

pub(crate) fn is_ws(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

pub(crate) fn is_delim(c: u8) -> bool {
    matches!(
        c,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

pub(crate) fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

pub(crate) fn find_subslice(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() || needle.is_empty() || needle.len() > hay.len() - from {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

pub(crate) fn rfind_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).rposition(|w| w == needle)
}

pub(crate) fn find_pdf_header_offset(head: &[u8]) -> Option<usize> {
    let limit = head.len().min(MAX_PDF_HEADER_SEARCH + 5);
    let mut from = 0usize;
    while let Some(pos) = find_subslice(&head[..limit], b"%PDF-", from) {
        if pos >= MAX_PDF_HEADER_SEARCH {
            break;
        }
        if pos + 8 <= head.len()
            && head[pos + 5].is_ascii_digit()
            && head[pos + 6] == b'.'
            && head[pos + 7].is_ascii_digit()
        {
            return Some(pos);
        }
        from = pos + 5;
    }
    None
}

#[derive(Debug)]
pub(crate) enum Tok {
    Int(i64),
    Real,
    Name(String),
    Str(Vec<u8>),
    Kw(String),
    Open,
    Close,
    DictOpen,
    DictClose,
    Eof,
}

pub(crate) struct Lexer<'a> {
    pub(crate) b: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(b: &'a [u8], pos: usize) -> Self {
        Self { b, pos }
    }

    fn at(&self, i: usize) -> Option<u8> {
        self.b.get(i).copied()
    }

    pub(crate) fn skip_ws(&mut self) {
        while let Some(c) = self.at(self.pos) {
            if is_ws(c) {
                self.pos += 1;
            } else if c == b'%' {
                while self.at(self.pos).is_some_and(|c| c != 10 && c != 13) {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    pub(crate) fn next(&mut self) -> Tok {
        self.skip_ws();
        let Some(c) = self.at(self.pos) else {
            return Tok::Eof;
        };
        match c {
            b'[' => {
                self.pos += 1;
                Tok::Open
            }
            b']' => {
                self.pos += 1;
                Tok::Close
            }
            b'<' if self.at(self.pos + 1) == Some(b'<') => {
                self.pos += 2;
                Tok::DictOpen
            }
            b'>' if self.at(self.pos + 1) == Some(b'>') => {
                self.pos += 2;
                Tok::DictClose
            }
            b'<' => Tok::Str(self.hex()),
            b'(' => Tok::Str(self.literal()),
            b'/' => Tok::Name(self.name()),
            b'{' | b'}' | b'>' | b')' => {
                self.pos += 1;
                Tok::Kw((c as char).to_string())
            }
            _ => {
                let start = self.pos;
                while self.at(self.pos).is_some_and(|c| !is_ws(c) && !is_delim(c)) {
                    self.pos += 1;
                }
                let end = self.pos.min(start + 64);
                let word = std::str::from_utf8(&self.b[start..end]).unwrap_or("");
                if let Ok(i) = word.parse::<i64>() {
                    Tok::Int(i)
                } else if is_pdf_real(word) {
                    Tok::Real
                } else {
                    Tok::Kw(word.to_owned())
                }
            }
        }
    }

    fn name(&mut self) -> String {
        self.pos += 1;
        let mut out = String::new();
        while let Some(c) = self.at(self.pos).filter(|&c| !is_ws(c) && !is_delim(c)) {
            if c == b'#'
                && self.pos + 2 < self.b.len()
                && let (Some(hi), Some(lo)) = (
                    self.at(self.pos + 1).and_then(hex_digit),
                    self.at(self.pos + 2).and_then(hex_digit),
                )
            {
                if out.len() < 256 {
                    out.push(((hi << 4) | lo) as char);
                }
                self.pos += 3;
                continue;
            }
            if out.len() < 256 {
                out.push(c as char);
            }
            self.pos += 1;
        }
        out
    }

    fn hex(&mut self) -> Vec<u8> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut hi: Option<u8> = None;
        while let Some(c) = self.at(self.pos) {
            self.pos += 1;
            if c == b'>' {
                break;
            }
            let Some(d) = hex_digit(c) else { continue };
            match hi.take() {
                None => hi = Some(d),
                Some(h) => out.push((h << 4) | d),
            }
        }
        if let Some(h) = hi {
            out.push(h << 4);
        }
        out
    }

    fn literal(&mut self) -> Vec<u8> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut depth = 1u32;
        while let Some(c) = self.at(self.pos) {
            self.pos += 1;
            if c == b'\\' {
                let Some(n) = self.at(self.pos) else { break };
                self.pos += 1;
                match n {
                    b'n' => out.push(10),
                    b'r' => out.push(13),
                    b't' => out.push(9),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    13 => {
                        if self.at(self.pos) == Some(10) {
                            self.pos += 1;
                        }
                    }
                    10 => {}
                    b'0'..=b'7' => {
                        let mut code = u32::from(n - b'0');
                        for _ in 0..2 {
                            if let Some(d @ b'0'..=b'7') = self.at(self.pos) {
                                code = code * 8 + u32::from(d - b'0');
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                        out.push((code & 0xFF) as u8);
                    }
                    other => out.push(other),
                }
                continue;
            }
            if c == b'(' {
                depth += 1;
            } else if c == b')' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            out.push(c);
        }
        out
    }
}

fn is_pdf_real(word: &str) -> bool {
    let body = word.strip_prefix(['+', '-']).unwrap_or(word);
    let Some((i, f)) = body.split_once('.') else {
        return false;
    };
    (!i.is_empty() || !f.is_empty())
        && i.bytes().all(|b| b.is_ascii_digit())
        && f.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn parse_value(
    lx: &mut Lexer<'_>,
    depth: usize,
    first: Option<Tok>,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<Option<Pv>, OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF object nesting depth limit exceeded",
        ));
    }
    budget.spend(1, member)?;
    let tok = match first {
        Some(t) => t,
        None => lx.next(),
    };
    match tok {
        Tok::Int(v) => {
            if v >= 0 {
                let save = lx.pos;
                if let Tok::Int(g) = lx.next()
                    && let Ok(gen_u16) = u16::try_from(g)
                    && let Tok::Kw(ref r) = lx.next()
                    && r == "R"
                {
                    return Ok(Some(Pv::Ref((v as u64, gen_u16))));
                }
                lx.pos = save;
            }
            Ok(Some(Pv::Int(v)))
        }
        Tok::Real => Ok(Some(Pv::Real)),
        Tok::Name(n) => {
            budget.charge_retained(n.len(), member)?;
            Ok(Some(Pv::Name(n)))
        }
        Tok::Str(s) => {
            budget.charge_retained(s.len(), member)?;
            Ok(Some(Pv::Str(s)))
        }
        Tok::Open => {
            let mut items = Vec::new();
            loop {
                match lx.next() {
                    Tok::Close => return Ok(Some(Pv::Arr(items))),
                    Tok::Eof => return Ok(None),
                    t => {
                        let Some(v) = parse_value(lx, depth + 1, Some(t), budget, member)? else {
                            return Ok(None);
                        };
                        items.push(v);
                    }
                }
            }
        }
        Tok::DictOpen => {
            let mut dict: HashMap<String, Pv> = HashMap::new();
            loop {
                match lx.next() {
                    Tok::DictClose => return Ok(Some(Pv::Dict(dict))),
                    Tok::Name(k) => {
                        budget.charge_retained(k.len(), member)?;
                        let Some(v) = parse_value(lx, depth + 1, None, budget, member)? else {
                            return Ok(None);
                        };
                        match dict.remove(&k) {
                            None => {
                                dict.insert(k, v);
                            }
                            Some(Pv::Ambiguous(mut vals)) => {
                                vals.push(v);
                                dict.insert(k, Pv::Ambiguous(vals));
                            }
                            Some(prev) => {
                                dict.insert(k, Pv::Ambiguous(vec![prev, v]));
                            }
                        }
                    }
                    _ => return Ok(None),
                }
            }
        }
        Tok::Kw(k) => match k.as_str() {
            "true" => Ok(Some(Pv::Bool(true))),
            "false" => Ok(Some(Pv::Bool(false))),
            "null" => Ok(Some(Pv::Null)),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

/// Parses an indirect object header `N G obj` anchored at `pos`, charging work and exact scanned
/// bytes to `budget` on both success and failure.
pub(crate) fn parse_obj_header_at(
    b: &[u8],
    pos: usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<Option<(ObjId, usize)>, OutboundUploadViolation> {
    budget.spend(1, member)?;
    let mut i = pos.min(b.len());
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    let start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        budget.charge_scan_bytes(i.saturating_sub(pos), member)?;
        return Ok(None);
    }
    let num_end = i;
    let ws1 = i;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    if i == ws1 || i >= b.len() || !b[i].is_ascii_digit() {
        budget.charge_scan_bytes(i.saturating_sub(pos), member)?;
        return Ok(None);
    }
    let gen_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let gen_end = i;
    let ws2 = i;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    let matched = if i > ws2
        && b.get(i..i + 3) == Some(b"obj")
        && b.get(i + 3)
            .is_none_or(|&next| is_ws(next) || is_delim(next))
        && let Ok(num) = std::str::from_utf8(&b[start..num_end])
            .unwrap_or("")
            .parse::<u64>()
        && let Ok(gen_num) = std::str::from_utf8(&b[gen_start..gen_end])
            .unwrap_or("")
            .parse::<u16>()
    {
        i += 3;
        Some(((num, gen_num), i))
    } else {
        None
    };
    budget.charge_scan_bytes(i.saturating_sub(pos), member)?;
    Ok(matched)
}

/// Finds the next `N G obj` header starting at `from`, charging scanned bytes to `budget`.
/// Does NOT skip `(` or `%` comments so an attacker cannot wrap a real compressed stream inside
/// a stray `(` or `%` line while relying on the PDF xref table to jump directly into it.
pub(crate) fn next_top_level_obj_header(
    b: &[u8],
    from: usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<Option<(ObjId, usize, usize)>, OutboundUploadViolation> {
    let mut i = from.min(b.len());
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || is_ws(b[i - 1]) || is_delim(b[i - 1])) {
            if let Some((obj_id, hdr_end)) = parse_obj_header_at(b, i, budget, member)? {
                budget.charge_scan_bytes(i.saturating_sub(from), member)?;
                return Ok(Some((obj_id, i, hdr_end)));
            }
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    budget.charge_scan_bytes(i.saturating_sub(from), member)?;
    Ok(None)
}

pub(crate) fn find_endstream_for_indirect_length(
    b: &[u8],
    start: usize,
    no_endstream_endobj_from: &mut usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<Option<(usize, usize)>, OutboundUploadViolation> {
    if start >= *no_endstream_endobj_from {
        let Some(pos) = find_subslice(b, b"endstream", start) else {
            budget.charge_scan_bytes(b.len().saturating_sub(start), member)?;
            return Ok(None);
        };
        budget.charge_scan_bytes((pos + 9).saturating_sub(start), member)?;
        budget.spend(1, member)?;
        return Ok(Some((strip_stream_eol(b, start, pos), pos + 9)));
    }
    let mut from = start;
    let mut first_pos = None;
    while let Some(pos) = find_subslice(b, b"endstream", from) {
        if first_pos.is_none() {
            first_pos = Some(pos);
        }
        let after = pos + 9;
        budget.charge_scan_bytes(after.saturating_sub(from), member)?;
        budget.spend(1, member)?;
        let mut lx = Lexer::new(b, after);
        lx.skip_ws();
        budget.charge_scan_bytes(lx.pos.saturating_sub(after), member)?;
        if b.get(lx.pos..lx.pos + 6) == Some(b"endobj") {
            return Ok(Some((strip_stream_eol(b, start, pos), after)));
        }
        from = lx.pos.max(after);
    }
    budget.charge_scan_bytes(b.len().saturating_sub(from), member)?;
    *no_endstream_endobj_from = (*no_endstream_endobj_from).min(start);
    let Some(pos) = first_pos else {
        return Ok(None);
    };
    Ok(Some((strip_stream_eol(b, start, pos), pos + 9)))
}

fn strip_stream_eol(b: &[u8], start: usize, pos: usize) -> usize {
    let mut data_end = pos;
    if data_end > start && b[data_end - 1] == b'\n' {
        data_end -= 1;
        if data_end > start && b[data_end - 1] == b'\r' {
            data_end -= 1;
        }
    } else if data_end > start && b[data_end - 1] == b'\r' {
        data_end -= 1;
    }
    data_end
}

/// Builds sorted, merged complementary `[start, end)` non-stream spans within `[from, body_len)`
/// given arbitrary stream `[raw_start, raw_end)` ranges.
pub(crate) fn non_stream_spans(
    from: usize,
    body_len: usize,
    ranges: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mut sorted: Vec<(usize, usize)> = ranges
        .iter()
        .copied()
        .filter(|&(s, e)| e > from && s < body_len && s < e)
        .collect();
    sorted.sort_unstable();
    let mut spans = Vec::new();
    let mut cursor = from.min(body_len);
    for (s, e) in sorted {
        let s = s.max(from).min(body_len);
        let e = e.max(from).min(body_len);
        if s > cursor {
            spans.push((cursor, s));
        }
        cursor = cursor.max(e);
    }
    if cursor < body_len {
        spans.push((cursor, body_len));
    }
    spans
}

/// Invokes `f(abs_pos, budget)` for every occurrence of `needle` inside the complementary
/// non-stream `spans` of `body`, charging `PdfBudget` work and searched bytes while advancing
/// monotonically to the absolute byte position returned by `f` so skipped comments/tokens are
/// never rescanned.
pub(crate) fn for_each_match_outside_ranges<F>(
    body: &[u8],
    needle: &[u8],
    spans: &[(usize, usize)],
    budget: &mut PdfBudget,
    member: Option<&str>,
    mut f: F,
) -> Result<(), OutboundUploadViolation>
where
    F: FnMut(usize, &mut PdfBudget) -> Result<usize, OutboundUploadViolation>,
{
    if needle.is_empty() {
        return Ok(());
    }
    let mut resume_abs = 0usize;
    for &(span_start, span_end) in spans {
        let effective_start = span_start.max(resume_abs);
        if span_end.saturating_sub(effective_start) < needle.len() {
            continue;
        }
        let slice = &body[span_start..span_end];
        let mut rel = effective_start - span_start;
        while rel < slice.len() {
            let Some(found) = find_subslice(slice, needle, rel) else {
                budget.charge_scan_bytes(slice.len().saturating_sub(rel), member)?;
                break;
            };
            let after_match = found + needle.len();
            budget.charge_scan_bytes(after_match.saturating_sub(rel), member)?;
            budget.spend(1, member)?;
            let next_abs = f(span_start + found, budget)?;
            resume_abs = resume_abs.max(next_abs);
            rel = after_match.max(resume_abs.saturating_sub(span_start));
        }
    }
    Ok(())
}

/// Collects in-use object byte offsets from classic `xref` tables inside complementary non-stream
/// spans.
pub(crate) fn collect_classic_xref_offsets(
    body: &[u8],
    pdf_offset: usize,
    spans: &[(usize, usize)],
    out: &mut HashSet<usize>,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    for_each_match_outside_ranges(body, b"xref", spans, budget, member, |pos, b| {
        let at = pos + 4;
        if pos > 0 && !is_ws(body[pos - 1]) && !is_delim(body[pos - 1]) {
            return Ok(at);
        }
        if !body.get(at).is_some_and(|&c| c == b'\n' || c == b'\r') {
            return Ok(at);
        }
        let mut lx = Lexer::new(body, at);
        let resume;
        loop {
            lx.skip_ws();
            let before_tok = lx.pos;
            let Tok::Int(_first_obj) = lx.next() else {
                resume = before_tok;
                break;
            };
            let Tok::Int(count) = lx.next() else {
                resume = before_tok;
                break;
            };
            if count <= 0 || count > MAX_PDF_OBJECTS as i64 {
                resume = before_tok;
                break;
            }
            for _ in 0..count {
                b.spend(1, member)?;
                let Tok::Int(off) = lx.next() else { break };
                let Tok::Int(_gen) = lx.next() else { break };
                let Tok::Kw(flag) = lx.next() else { break };
                if flag == "n"
                    && let Ok(off_u) = usize::try_from(off)
                    && let Some(abs) = pdf_offset.checked_add(off_u)
                    && abs < body.len()
                {
                    out.insert(abs);
                }
            }
        }
        b.charge_scan_bytes(lx.pos.saturating_sub(at), member)?;
        Ok(resume)
    })
}

/// Collects type-1 object byte offsets from a decompressed `/Type /XRef` cross-reference stream.
pub(crate) fn collect_xref_stream_offsets(
    decoded: &[u8],
    dict: &HashMap<String, Pv>,
    objects: &HashMap<ObjId, Pv>,
    pdf_bounds: (usize, usize),
    out: &mut HashSet<usize>,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    let (pdf_offset, body_len) = pdf_bounds;
    let Some(Pv::Arr(w_arr)) = resolve(objects, dict.get("W")) else {
        return Ok(());
    };
    if w_arr.len() != 3 {
        return Ok(());
    }
    let (Some(w0), Some(w1), Some(w2)) = (
        resolve_int(objects, w_arr.first()).and_then(|v| usize::try_from(v).ok()),
        resolve_int(objects, w_arr.get(1)).and_then(|v| usize::try_from(v).ok()),
        resolve_int(objects, w_arr.get(2)).and_then(|v| usize::try_from(v).ok()),
    ) else {
        return Ok(());
    };
    if w0 > 8 || w1 > 8 || w2 > 8 {
        return Ok(());
    }
    let entry_len = w0 + w1 + w2;
    if entry_len == 0 {
        return Ok(());
    }
    let read_be =
        |slice: &[u8]| -> u64 { slice.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)) };
    for chunk in decoded.chunks_exact(entry_len) {
        budget.spend(1, member)?;
        let kind = if w0 == 0 { 1 } else { read_be(&chunk[..w0]) };
        if kind == 1 && w1 > 0 {
            let off = read_be(&chunk[w0..w0 + w1]);
            if let Ok(off_u) = usize::try_from(off)
                && let Some(abs) = pdf_offset.checked_add(off_u)
                && abs < body_len
            {
                out.insert(abs);
            }
        }
    }
    Ok(())
}

pub(crate) fn decode_pdf_text_bytes(raw: &[u8]) -> Vec<u8> {
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units).into_bytes();
    }
    if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units).into_bytes();
    }
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return raw[3..].to_vec();
    }
    raw.to_vec()
}

pub(crate) fn scan_pdf_value_strings(
    val: &Pv,
    member: Option<&str>,
    depth: usize,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF value nesting depth exceeded during string scan",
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
                scan_pdf_value_strings(item, member, depth + 1, budget)?;
            }
        }
        Pv::Dict(dict) => {
            for v in dict.values() {
                scan_pdf_value_strings(v, member, depth + 1, budget)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Checks both direct and indirect `/Filespec` filenames (`/F`, `/UF`, `/DOS`, `/Mac`, `/Unix`)
/// once all indirect objects and `/ObjStm` objects have been loaded, failing closed on unresolved
/// or ambiguous filename references.
pub(crate) fn check_filespec_filenames(
    val: &Pv,
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    member: Option<&str>,
    depth: usize,
    budget: &mut PdfBudget,
) -> Result<(), OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF value nesting depth exceeded during filespec check",
        ));
    }
    budget.spend(1, member)?;
    match val {
        Pv::Arr(items) | Pv::Ambiguous(items) => {
            for item in items {
                check_filespec_filenames(item, objects, ambiguous, member, depth + 1, budget)?;
            }
        }
        Pv::Dict(dict) => {
            let is_filespec = matches!(resolve(objects, dict.get("Type")), Some(Pv::Name(n)) if n == "Filespec")
                || dict.contains_key("EF");
            for (k, v) in dict {
                if is_filespec && matches!(k.as_str(), "F" | "UF" | "DOS" | "Mac" | "Unix") {
                    match resolve_strict(objects, ambiguous, Some(v)) {
                        Ok(Some(Pv::Str(raw))) => {
                            let name_bytes = decode_pdf_text_bytes(raw);
                            let name = String::from_utf8_lossy(&name_bytes);
                            check_outbound_upload_filename(&name)?;
                        }
                        Ok(Some(Pv::Null)) => {}
                        Ok(_) => {}
                        Err(()) => {
                            return Err(pdf_violation(
                                "corrupt_pdf_stream",
                                member,
                                "unresolved or ambiguous PDF Filespec filename reference",
                            ));
                        }
                    }
                }
                check_filespec_filenames(v, objects, ambiguous, member, depth + 1, budget)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Strictly resolves an optional PDF value: returns `Ok(None)` only if the key was absent,
/// `Ok(Some(v))` if direct or uniquely resolved without ambiguity, and `Err(())` if an indirect
/// reference is missing, cyclic, or redefined across revisions (`ambiguous`).
pub(crate) fn resolve_strict<'a>(
    objects: &'a HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    v: Option<&'a Pv>,
) -> Result<Option<&'a Pv>, ()> {
    let Some(mut cur) = v else {
        return Ok(None);
    };
    for _ in 0..16 {
        match cur {
            Pv::Ambiguous(_) => return Err(()),
            Pv::Ref(id) => {
                if ambiguous.contains(id) {
                    return Err(());
                }
                cur = objects.get(id).ok_or(())?;
            }
            other => return Ok(Some(other)),
        }
    }
    Err(())
}

pub(crate) fn resolve<'a>(objects: &'a HashMap<ObjId, Pv>, v: Option<&'a Pv>) -> Option<&'a Pv> {
    let mut cur = v;
    for _ in 0..16 {
        match cur {
            Some(Pv::Ref(id)) => cur = objects.get(id),
            _ => return cur,
        }
    }
    match cur {
        Some(Pv::Ref(_)) => None,
        other => other,
    }
}

pub(crate) fn resolve_name<'a>(
    objects: &'a HashMap<ObjId, Pv>,
    v: Option<&'a Pv>,
) -> Option<&'a str> {
    match resolve(objects, v) {
        Some(Pv::Name(s)) => Some(s.as_str()),
        _ => None,
    }
}

pub(crate) fn resolve_int(objects: &HashMap<ObjId, Pv>, v: Option<&Pv>) -> Option<i64> {
    match resolve(objects, v) {
        Some(Pv::Int(n)) => Some(*n),
        _ => None,
    }
}
