//! The font layer of pdf_text: ToUnicode CMaps, simple-font encodings (WinAnsi plus /Differences) and glyph widths.

use super::parse::{
    Budget, Dict, Doc, Lexer, MAX_CMAP_CHARS, MAX_CMAP_DEST_UNITS, MAX_CMAP_ENTRIES, Pv, Tok,
    name_of, parse_value,
};
use std::collections::HashMap;
use std::rc::Rc;

/// Windows-1252 differs from Latin-1 only in 0x80..0x9f.
pub(super) const WIN_ANSI_HIGH: [char; 32] = [
    '\u{20ac}', '\u{fffd}', '\u{201a}', '\u{0192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02c6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{fffd}', '\u{017d}', '\u{fffd}',
    '\u{fffd}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02dc}', '\u{2122}', '\u{0161}', '\u{203a}', '\u{0153}', '\u{fffd}', '\u{017e}', '\u{0178}',
];

pub(super) fn glyph_text(name: &str) -> Option<String> {
    if name.len() == 1 && name.bytes().all(|c| c.is_ascii_alphabetic()) {
        return Some(name.to_owned());
    }
    let known = match name {
        "space" => " ",
        "exclam" => "!",
        "quotedbl" => "\"",
        "numbersign" => "#",
        "dollar" => "$",
        "percent" => "%",
        "ampersand" => "&",
        "quotesingle" => "'",
        "parenleft" => "(",
        "parenright" => ")",
        "asterisk" => "*",
        "plus" => "+",
        "comma" => ",",
        "hyphen" => "-",
        "period" => ".",
        "slash" => "/",
        "zero" => "0",
        "one" => "1",
        "two" => "2",
        "three" => "3",
        "four" => "4",
        "five" => "5",
        "six" => "6",
        "seven" => "7",
        "eight" => "8",
        "nine" => "9",
        "colon" => ":",
        "semicolon" => ";",
        "less" => "<",
        "equal" => "=",
        "greater" => ">",
        "question" => "?",
        "at" => "@",
        "bracketleft" => "[",
        "backslash" => "\\",
        "bracketright" => "]",
        "asciicircum" => "^",
        "underscore" => "_",
        "grave" => "\u{60}",
        "braceleft" => "{",
        "bar" => "|",
        "braceright" => "}",
        "asciitilde" => "~",
        "quoteleft" => "\u{2018}",
        "quoteright" => "\u{2019}",
        "quotedblleft" => "\u{201c}",
        "quotedblright" => "\u{201d}",
        "endash" => "\u{2013}",
        "emdash" => "\u{2014}",
        "bullet" => "\u{2022}",
        "ellipsis" => "\u{2026}",
        "fi" => "fi",
        "fl" => "fl",
        "ff" => "ff",
        "ffi" => "ffi",
        "ffl" => "ffl",
        "minus" => "\u{2212}",
        "copyright" => "\u{a9}",
        "registered" => "\u{ae}",
        "trademark" => "\u{2122}",
        "degree" => "\u{b0}",
        "nbspace" => "\u{a0}",
        _ => "",
    };
    if !known.is_empty() {
        return Some(known.to_owned());
    }
    if let Some(hex) = name.strip_prefix("uni")
        && !hex.is_empty()
        && hex.len() % 4 == 0
        && hex.bytes().all(|c| c.is_ascii_hexdigit())
    {
        let units: Vec<u16> = (0..hex.len())
            .step_by(4)
            .filter_map(|i| u16::from_str_radix(&hex[i..i + 4], 16).ok())
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if let Some(hex) = name.strip_prefix('u')
        && (4..=6).contains(&hex.len())
        && hex.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    None
}

pub(super) fn utf16be(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks_exact(2)
        .map(|p| (u16::from(p[0]) << 8) | u16::from(p[1]))
        .collect()
}

pub(super) fn bytes_to_int(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |v, &b| v * 256 + u64::from(b))
}

pub(super) struct ToUnicode {
    ranges: Vec<(usize, u64, u64)>,
    map: HashMap<(usize, u64), String>,
}

/// A ToUnicode CMap: codespace ranges (the code lengths) and its bfchar / bfrange mappings.
pub(super) fn parse_to_unicode(data: &[u8], budget: &mut Budget) -> ToUnicode {
    #[derive(PartialEq)]
    enum Mode {
        None,
        Space,
        Char,
        Range,
    }
    enum Op {
        Str(Vec<u8>),
        Arr(Rc<Vec<Pv>>),
    }
    let mut lx = Lexer::new(data, 0);
    let mut ranges = Vec::new();
    let mut map: HashMap<(usize, u64), String> = HashMap::new();
    // Every write counts against the document's budget, overwrites included, so repeated ranges cannot spin.
    fn set(
        budget: &mut Budget,
        map: &mut HashMap<(usize, u64), String>,
        key: (usize, u64),
        value: String,
    ) -> bool {
        budget.cmap_entries += 1;
        if budget.cmap_entries > MAX_CMAP_ENTRIES {
            budget.truncated = true;
            return false;
        }
        // A destination longer than any real mapping is skipped (its code stays unmapped), and all mapped text
        // together is capped, so a short CMap cannot hold gigabytes.
        let units = value.encode_utf16().count();
        if units > MAX_CMAP_DEST_UNITS {
            budget.truncated = true;
            return true;
        }
        budget.cmap_chars += units;
        if budget.cmap_chars > MAX_CMAP_CHARS {
            budget.truncated = true;
            return false;
        }
        map.insert(key, value);
        true
    }
    let mut mode = Mode::None;
    let mut ops: Vec<Op> = Vec::new();
    loop {
        match lx.next() {
            Tok::Eof => break,
            Tok::Kw(k) => {
                mode = match k.as_str() {
                    "begincodespacerange" => Mode::Space,
                    "beginbfchar" => Mode::Char,
                    "beginbfrange" => Mode::Range,
                    k if k.starts_with("end") => Mode::None,
                    _ => mode,
                };
                ops.clear();
                continue;
            }
            Tok::Open => {
                // Array elements count against the mapping budget as they are built.
                lx.room = MAX_CMAP_ENTRIES.saturating_sub(budget.cmap_entries);
                let parsed = parse_value(&mut lx, 1, Some(Tok::Open));
                budget.cmap_entries = MAX_CMAP_ENTRIES - lx.room;
                if lx.exhausted {
                    budget.truncated = true;
                    break;
                }
                if let Some(Pv::Arr(a)) = parsed {
                    ops.push(Op::Arr(a));
                }
            }
            Tok::Str(s) => ops.push(Op::Str(s)),
            _ => continue,
        }
        match (&mode, ops.as_slice()) {
            (Mode::Space, [Op::Str(lo), Op::Str(hi)]) => {
                // A codespace range counts against the mapping budget like a mapping.
                budget.cmap_entries += 1;
                if budget.cmap_entries > MAX_CMAP_ENTRIES {
                    budget.truncated = true;
                } else if (1..=4).contains(&lo.len()) {
                    ranges.push((lo.len(), bytes_to_int(lo), bytes_to_int(hi)));
                }
                ops.clear();
            }
            (Mode::Space, [_, _]) => ops.clear(),
            (Mode::Char, [Op::Str(src), Op::Str(dst)]) => {
                if (1..=4).contains(&src.len()) {
                    set(
                        budget,
                        &mut map,
                        (src.len(), bytes_to_int(src)),
                        String::from_utf16_lossy(&utf16be(dst)),
                    );
                }
                ops.clear();
            }
            (Mode::Char, [_, _]) => ops.clear(),
            (Mode::Range, [Op::Str(lo), Op::Str(hi), dst]) => {
                if (1..=4).contains(&lo.len()) {
                    let from = bytes_to_int(lo);
                    let to = bytes_to_int(hi).min(from + 65_535);
                    match dst {
                        Op::Str(d) if d.len() > MAX_CMAP_DEST_UNITS * 2 => budget.truncated = true,
                        Op::Str(d) if d.len() >= 2 => {
                            let base = utf16be(d);
                            if let Some((&last, head)) = base.split_last() {
                                for code in from..=to {
                                    let mut units = head.to_vec();
                                    units.push(last.wrapping_add((code - from) as u16));
                                    if !set(
                                        budget,
                                        &mut map,
                                        (lo.len(), code),
                                        String::from_utf16_lossy(&units),
                                    ) {
                                        break;
                                    }
                                }
                            }
                        }
                        Op::Arr(items) => {
                            for (i, item) in items.iter().enumerate() {
                                let code = from + i as u64;
                                if let Pv::Str(s) = item
                                    && code <= to
                                {
                                    set(
                                        budget,
                                        &mut map,
                                        (lo.len(), code),
                                        String::from_utf16_lossy(&utf16be(s)),
                                    );
                                }
                            }
                        }
                        Op::Str(_) => {}
                    }
                }
                ops.clear();
            }
            (Mode::Range, [_, _, _]) => ops.clear(),
            _ => {}
        }
        if budget.cmap_entries > MAX_CMAP_ENTRIES {
            break;
        }
    }
    ToUnicode { ranges, map }
}

pub(super) enum Widths {
    Composite {
        widths: HashMap<i64, f64>,
        dw: f64,
    },
    Simple {
        list: Vec<Option<f64>>,
        first: f64,
        scale: f64,
    },
}

impl Widths {
    pub(super) fn of(&self, code: u64) -> f64 {
        match self {
            Self::Composite { widths, dw } => {
                i64::try_from(code)
                    .ok()
                    .and_then(|c| widths.get(&c))
                    .copied()
                    .unwrap_or(*dw)
                    / 1000.0
            }
            Self::Simple { list, first, scale } => {
                let idx = code as f64 - first;
                let v = if idx >= 0.0 && idx.fract() == 0.0 {
                    list.get(idx as usize).copied().flatten()
                } else {
                    None
                };
                v.unwrap_or(500.0) * scale
            }
        }
    }
}

/// A CID as written in /W: a non-negative integer that fits 32 bits.
fn as_cid(v: f64) -> Option<u64> {
    (v.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&v)).then_some(v as u64)
}

/// Glyph widths; `work` counts every width written, stopping at `limit` (the document's mapping budget left), so a
/// range like [1e20 1e20 500] or many overlapping ranges cannot spin.
pub(super) fn make_widths(
    doc: &Doc<'_>,
    font: &Dict,
    composite: bool,
    limit: usize,
    work: &mut usize,
) -> Option<Widths> {
    let num = |v: Option<&Pv>| match doc.resolve(v) {
        Some(Pv::Num(n)) => Some(*n),
        _ => None,
    };
    if composite {
        let Some(Pv::Arr(desc)) = doc.resolve(font.get("DescendantFonts")) else {
            return None;
        };
        let cid = doc.dict(desc.first())?;
        let dw = num(cid.get("DW")).unwrap_or(1000.0);
        let mut widths = HashMap::new();
        if let Some(Pv::Arr(w)) = doc.resolve(cid.get("W")) {
            let mut i = 0;
            'scan: while i < w.len() {
                // Every entry is work before its payload is read, so empty lists and reversed ranges in a /W array
                // shared by many fonts cannot multiply the walk.
                *work += 1;
                if *work > limit {
                    break;
                }
                let Some(first) = num(w.get(i)).and_then(as_cid) else {
                    break;
                };
                match doc.resolve(w.get(i + 1)) {
                    Some(Pv::Arr(list)) => {
                        for (k, v) in list.iter().enumerate() {
                            *work += 1;
                            if *work > limit {
                                break 'scan;
                            }
                            if let Some(n) = num(Some(v)) {
                                widths.insert(first as i64 + k as i64, n);
                            }
                        }
                        i += 2;
                    }
                    Some(Pv::Num(last)) => {
                        let (Some(last), Some(width)) = (as_cid(*last), num(w.get(i + 2))) else {
                            break;
                        };
                        for c in first..=last.min(first + 65_535) {
                            *work += 1;
                            if *work > limit {
                                break 'scan;
                            }
                            widths.insert(c as i64, width);
                        }
                        i += 3;
                    }
                    _ => break,
                }
            }
        }
        return Some(Widths::Composite { widths, dw });
    }
    let Some(Pv::Arr(raw)) = doc.resolve(font.get("Widths")) else {
        return None;
    };
    let first = num(font.get("FirstChar"))?;
    let type3 = name_of(font.get("Subtype")) == Some("Type3");
    let scale = match doc.resolve(font.get("FontMatrix")) {
        Some(Pv::Arr(m)) if type3 => num(m.first()).map_or(0.001, f64::abs),
        _ => 0.001,
    };
    // A Widths array shared by many fonts is work per font: it is charged to the mapping budget.
    *work += raw.len();
    if *work > limit {
        return None;
    }
    let list = raw.iter().map(|v| num(Some(v))).collect();
    Some(Widths::Simple { list, first, scale })
}

/// Codespace ranges per code length, merged and sorted, so finding a code's length is a binary search.
fn codespace_index(ranges: &[(usize, u64, u64)]) -> Vec<(usize, Vec<(u64, u64)>)> {
    let mut by_len: Vec<(usize, Vec<(u64, u64)>)> = Vec::new();
    for &(len, lo, hi) in ranges {
        match by_len.iter_mut().find(|(l, _)| *l == len) {
            Some((_, list)) => list.push((lo, hi)),
            None => by_len.push((len, vec![(lo, hi)])),
        }
    }
    by_len.sort_unstable_by_key(|(len, _)| *len);
    for (_, list) in &mut by_len {
        list.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(list.len());
        for &(lo, hi) in list.iter() {
            match merged.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        *list = merged;
    }
    by_len
}

fn in_spans(spans: &[(u64, u64)], code: u64) -> bool {
    let at = spans.partition_point(|&(_, hi)| hi < code);
    spans.get(at).is_some_and(|&(lo, _)| lo <= code)
}

pub(super) enum FontKind {
    Mapped {
        cmap: ToUnicode,
        /// Codespace spans per code length, merged and sorted (a code's length is a binary search).
        index: Vec<(usize, Vec<(u64, u64)>)>,
        fallback: usize,
    },
    UnmappedComposite,
    Simple {
        differences: HashMap<u8, String>,
    },
    Latin1,
}

pub(super) struct Font {
    pub(super) kind: FontKind,
    pub(super) widths: Option<Widths>,
}

pub(super) struct Shown {
    pub(super) text: String,
    pub(super) unmapped: usize,
    pub(super) advance: Option<f64>,
}

impl Font {
    /// Decodes at most `room` UTF-16 units of text: nothing past the room the sink has left is ever built.
    pub(super) fn decode(&self, bytes: &[u8], budget: &mut Budget, room: usize) -> Shown {
        let mut text = String::new();
        let mut unmapped = 0;
        let mut advance = 0.0;
        match &self.kind {
            FontKind::Latin1 => {
                text = bytes.iter().take(room).map(|&b| b as char).collect();
            }
            FontKind::UnmappedComposite => {
                unmapped = bytes.len().div_ceil(2);
            }
            FontKind::Simple { differences } => {
                let mut units = 0usize;
                for &b in bytes {
                    // A glyph name can map one byte to many units: the length produced so far is checked first.
                    if units >= room {
                        budget.truncated = true;
                        break;
                    }
                    if let Some(d) = differences.get(&b) {
                        units += d.encode_utf16().count();
                        text.push_str(d);
                    } else if (0x80..=0x9f).contains(&b) {
                        units += 1;
                        text.push(WIN_ANSI_HIGH[usize::from(b - 0x80)]);
                    } else {
                        units += 1;
                        text.push(b as char);
                    }
                    if let Some(w) = &self.widths {
                        advance += w.of(u64::from(b));
                    }
                }
            }
            FontKind::Mapped {
                cmap,
                index,
                fallback,
            } => {
                let mut i = 0;
                let mut units = 0usize;
                while i < bytes.len() {
                    if units >= room {
                        budget.truncated = true;
                        break;
                    }
                    // Each glyph is work: past the operator budget the rest of the string is not decoded.
                    budget.operators += 1;
                    if budget.operators > super::MAX_OPERATORS {
                        budget.truncated = true;
                        break;
                    }
                    let mut len = 0;
                    for (l, spans) in index {
                        if i + l > bytes.len() {
                            break;
                        }
                        if in_spans(spans, bytes_to_int(&bytes[i..i + l])) {
                            len = *l;
                            break;
                        }
                    }
                    if len == 0 {
                        len = (*fallback).min(bytes.len() - i);
                    }
                    let code = bytes_to_int(&bytes[i..i + len]);
                    match cmap.map.get(&(len, code)) {
                        Some(t) => {
                            units += t.encode_utf16().count();
                            text.push_str(t);
                        }
                        None => unmapped += 1,
                    }
                    if let Some(w) = &self.widths {
                        advance += w.of(code);
                    }
                    i += len;
                }
            }
        }
        let advance = match (&self.kind, &self.widths) {
            (FontKind::Simple { .. } | FontKind::Mapped { .. }, Some(_)) => Some(advance),
            _ => None,
        };
        Shown {
            text,
            unmapped,
            advance,
        }
    }
}

pub(super) fn make_font(doc: &mut Doc<'_>, font_ref: Option<&Pv>) -> Font {
    let Some(font) = doc.dict(font_ref).cloned() else {
        return Font {
            kind: FontKind::Simple {
                differences: HashMap::new(),
            },
            widths: None,
        };
    };
    let composite = name_of(font.get("Subtype")) == Some("Type0");
    let limit = MAX_CMAP_ENTRIES.saturating_sub(doc.budget.cmap_entries);
    let mut work = 0;
    let widths = make_widths(doc, &font, composite, limit, &mut work);
    doc.budget.cmap_entries += work;
    if work > limit {
        doc.budget.truncated = true;
    }
    let cmap = doc
        .decode(font.get("ToUnicode"))
        .map(|d| parse_to_unicode(&d, &mut doc.budget));
    if let Some(cmap) = cmap
        && !cmap.map.is_empty()
    {
        let index = codespace_index(&cmap.ranges);
        let fallback = if composite { 2 } else { 1 };
        return Font {
            kind: FontKind::Mapped {
                cmap,
                index,
                fallback,
            },
            widths,
        };
    }
    if composite {
        return Font {
            kind: FontKind::UnmappedComposite,
            widths: None,
        };
    }
    let mut differences = HashMap::new();
    let diffs: Option<Rc<Vec<Pv>>> = match doc.resolve(font.get("Encoding")) {
        Some(Pv::Dict(enc)) => match doc.resolve(enc.get("Differences")) {
            Some(Pv::Arr(d)) => Some(d.clone()),
            _ => None,
        },
        _ => None,
    };
    if let Some(diffs) = diffs {
        // A Differences array shared by many fonts is work per font: every entry is charged to the mapping budget.
        let room = MAX_CMAP_ENTRIES.saturating_sub(doc.budget.cmap_entries);
        doc.budget.cmap_entries += diffs.len().min(room + 1);
        if diffs.len() > room {
            doc.budget.truncated = true;
        }
        let mut code: f64 = 0.0;
        for item in diffs.iter().take(room) {
            match item {
                Pv::Num(n) => code = *n,
                Pv::Name(n) => {
                    if let Some(t) = glyph_text(n)
                        && (0.0..=255.0).contains(&code)
                        && code.fract() == 0.0
                    {
                        differences.insert(code as u8, t);
                    }
                    code += 1.0;
                }
                _ => {}
            }
        }
    }
    Font {
        kind: FontKind::Simple { differences },
        widths,
    }
}
