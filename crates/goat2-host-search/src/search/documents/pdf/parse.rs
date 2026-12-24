//! The PDF object layer of pdf_text: lexer, values, indirect objects (object streams included), filters and the
//! page tree. Every structure is bounded by the limits below.

use flate2::{Decompress, FlushDecompress, Status};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The whole file: the worker takes no more than this (the copy in goat2-host-screen reads 4 MiB downloads).
pub(super) const MAX_INPUT_BYTES: usize = crate::search::documents::MAX_INPUT_BYTES;
pub(super) const MAX_OBJECTS: usize = 20_000;
pub(super) const MAX_PAGES: usize = 1_000;
pub(super) const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;
/// Decoded bytes per document, every stream counted each time it is read (repeated references included).
pub(super) const MAX_DECODED_BYTES: usize = 32 * 1024 * 1024;
/// ToUnicode mapping entries written per document, overwrites included.
pub(super) const MAX_CMAP_ENTRIES: usize = 1_000_000;
/// Bytes the object parser may consume per document (objects, trailers, object-stream entries; a re-parse counts).
pub(super) const MAX_PARSED_BYTES: usize = 32 * 1024 * 1024;
/// Values the object parser may build per document, counted as it builds them (a re-parse counts again).
pub(super) const MAX_PARSED_NODES: usize = 1_000_000;
/// Visits per document: page-tree edges, content references and filter stages, each counted before it is
/// followed, failed lookups and empty streams included, so shared arrays cannot multiply the walk.
pub(super) const MAX_WORK: usize = 1_000_000;
/// Longest text one ToUnicode code may map to, in UTF-16 units (ligatures and decompositions are a few).
pub(super) const MAX_CMAP_DEST_UNITS: usize = 256;
/// Text all ToUnicode mappings of a document may hold, in UTF-16 units.
pub(super) const MAX_CMAP_CHARS: usize = 4_000_000;
pub(super) const MAX_NESTING: usize = 32;

#[derive(Clone, Debug)]
pub(super) enum Pv {
    Num(f64),
    Bool,
    Null,
    Name(String),
    Ref(u64),
    Str(Vec<u8>),
    /// Shared: inherited page resources and content arrays are referenced, never deep-copied.
    Arr(Rc<Vec<Pv>>),
    Dict(Dict),
}

/// A dictionary, shared and hashed: a clone is a pointer copy and a lookup is constant time however many keys it
/// has. A repeated key keeps its last value, as the TypeScript copy's Map does.
#[derive(Clone, Debug, Default)]
pub(super) struct Dict(Rc<HashMap<String, Pv>>);

impl Dict {
    pub(super) fn get(&self, key: &str) -> Option<&Pv> {
        self.0.get(key)
    }
    pub(super) fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }
}

pub(super) fn name_of(v: Option<&Pv>) -> Option<&str> {
    match v {
        Some(Pv::Name(n)) => Some(n.as_str()),
        _ => None,
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Budget {
    pub(super) decoded: usize,
    pub(super) cmap_entries: usize,
    pub(super) cmap_chars: usize,
    pub(super) parsed: usize,
    pub(super) nodes: usize,
    pub(super) work: usize,
    pub(super) operators: usize,
    pub(super) truncated: bool,
}

pub(super) fn is_ws(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delim(c: u8) -> bool {
    matches!(
        c,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

#[derive(Debug)]
pub(super) enum Tok {
    Num(f64, bool),
    Name(String),
    Str(Vec<u8>),
    Kw(String),
    Open,
    Close,
    DictOpen,
    DictClose,
    Eof,
}

pub(super) struct Lexer<'a> {
    pub(super) b: &'a [u8],
    pub(super) pos: usize,
    /// Values parse_value may still build from this lexer; past it parse_value answers None and sets exhausted.
    pub(super) room: usize,
    pub(super) exhausted: bool,
}

pub(super) fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// Some(is_integer) when `word` is a PDF number (\d+\.?\d* or \.\d+ with an optional sign).
pub(super) fn number_kind(word: &str) -> Option<bool> {
    let body = word.strip_prefix(['+', '-']).unwrap_or(word);
    let (int_part, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    if !digits(int_part) || !frac.is_none_or(digits) {
        return None;
    }
    match frac {
        None if !int_part.is_empty() => Some(true),
        Some(f) if !int_part.is_empty() || !f.is_empty() => Some(false),
        _ => None,
    }
}

impl<'a> Lexer<'a> {
    pub(super) fn new(b: &'a [u8], pos: usize) -> Self {
        Self {
            b,
            pos,
            room: usize::MAX,
            exhausted: false,
        }
    }

    pub(super) fn at(&self, i: usize) -> Option<u8> {
        self.b.get(i).copied()
    }

    pub(super) fn skip_ws(&mut self) {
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

    pub(super) fn next(&mut self) -> Tok {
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
                let word: String = self.b[start..end].iter().map(|&b| b as char).collect();
                match number_kind(&word) {
                    Some(int) => Tok::Num(word.parse::<f64>().unwrap_or(0.0), int),
                    None => Tok::Kw(word),
                }
            }
        }
    }

    pub(super) fn name(&mut self) -> String {
        self.pos += 1;
        let mut out = String::new();
        let mut len = 0usize;
        while let Some(c) = self.at(self.pos).filter(|&c| !is_ws(c) && !is_delim(c)) {
            if c == b'#'
                && self.pos + 2 < self.b.len()
                && let (Some(hi), Some(lo)) = (
                    self.at(self.pos + 1).and_then(hex_digit),
                    self.at(self.pos + 2).and_then(hex_digit),
                )
            {
                if len < 256 {
                    out.push(((hi << 4) | lo) as char);
                    len += 1;
                }
                self.pos += 3;
                continue;
            }
            if len < 256 {
                out.push(c as char);
                len += 1;
            }
            self.pos += 1;
        }
        out
    }

    pub(super) fn hex(&mut self) -> Vec<u8> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut hi: Option<u8> = None;
        while let Some(c) = self.at(self.pos).filter(|&c| c != b'>') {
            self.pos += 1;
            let Some(d) = hex_digit(c) else { continue };
            match hi.take() {
                None => hi = Some(d),
                Some(h) => out.push((h << 4) | d),
            }
        }
        if let Some(h) = hi {
            out.push(h << 4);
        }
        self.pos += 1;
        out
    }

    pub(super) fn literal(&mut self) -> Vec<u8> {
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
                            match self.at(self.pos) {
                                Some(d @ b'0'..=b'7') => {
                                    code = code * 8 + u32::from(d - b'0');
                                    self.pos += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push((code & 0xff) as u8);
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

/// Parses one value; None on malformed or too deeply nested input (the caller stops reading it), or once the
/// lexer's room is spent: every value is counted before it is built, so a budget holds however large the array.
pub(super) fn parse_value(lx: &mut Lexer<'_>, depth: usize, first: Option<Tok>) -> Option<Pv> {
    if depth > MAX_NESTING {
        return None;
    }
    if lx.room == 0 {
        lx.exhausted = true;
        return None;
    }
    lx.room -= 1;
    let tok = match first {
        Some(t) => t,
        None => lx.next(),
    };
    match tok {
        Tok::Num(v, int) => {
            if !int || v < 0.0 {
                return Some(Pv::Num(v));
            }
            let save = lx.pos;
            if let Tok::Num(_, true) = lx.next()
                && let Tok::Kw(r) = lx.next()
                && r == "R"
            {
                return Some(Pv::Ref(v as u64));
            }
            lx.pos = save;
            Some(Pv::Num(v))
        }
        Tok::Name(n) => Some(Pv::Name(n)),
        Tok::Str(s) => Some(Pv::Str(s)),
        Tok::Open => {
            let mut items = Vec::new();
            loop {
                match lx.next() {
                    Tok::Close => return Some(Pv::Arr(Rc::new(items))),
                    Tok::Eof => return None,
                    t => items.push(parse_value(lx, depth + 1, Some(t))?),
                }
            }
        }
        Tok::DictOpen => {
            let mut dict: HashMap<String, Pv> = HashMap::new();
            loop {
                match lx.next() {
                    Tok::DictClose => return Some(Pv::Dict(Dict(Rc::new(dict)))),
                    Tok::Name(k) => {
                        let v = parse_value(lx, depth + 1, None)?;
                        dict.insert(k, v);
                    }
                    _ => return None,
                }
            }
        }
        Tok::Kw(k) => match k.as_str() {
            "true" | "false" => Some(Pv::Bool),
            "null" => Some(Pv::Null),
            _ => None,
        },
        _ => None,
    }
}

pub(super) struct Stream {
    pub(super) dict: Dict,
    pub(super) raw: std::ops::Range<usize>,
}

pub(super) struct Obj {
    pub(super) value: Pv,
    pub(super) stream: Option<Stream>,
}

pub(super) struct Doc<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) objects: HashMap<u64, Obj>,
    /// Object numbers in first-definition order (a JavaScript Map's iteration order).
    pub(super) order: Vec<u64>,
    /// Trailer dictionaries and cross-reference stream dictionaries (where /Encrypt is).
    pub(super) trailers: Vec<Dict>,
    pub(super) budget: Budget,
}

pub(super) fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() || needle.is_empty() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

/// The next "N G obj" header at or after `from`: (object number, start of the header, end of "obj").
pub(super) fn next_object_header(b: &[u8], from: usize) -> Option<(u64, usize, usize)> {
    let mut at = from;
    loop {
        let i = find(b, b"obj", at)?;
        at = i + 1;
        let after_ok = b
            .get(i + 3)
            .is_none_or(|&c| !(c.is_ascii_alphanumeric() || c == b'_'));
        if !after_ok {
            continue;
        }
        // Back over: whitespace, generation digits, whitespace, object number digits.
        let mut j = i;
        let ws1 = j;
        while j > 0 && is_ws(b[j - 1]) {
            j -= 1;
        }
        if j == ws1 {
            continue;
        }
        let gen_end = j;
        while j > 0 && b[j - 1].is_ascii_digit() {
            j -= 1;
        }
        if j == gen_end {
            continue;
        }
        let ws2 = j;
        while j > 0 && is_ws(b[j - 1]) {
            j -= 1;
        }
        if j == ws2 {
            continue;
        }
        let num_end = j;
        while j > 0 && b[j - 1].is_ascii_digit() {
            j -= 1;
        }
        if j == num_end {
            continue;
        }
        let num: u64 = std::str::from_utf8(&b[j..num_end])
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(u64::MAX);
        if num == u64::MAX {
            continue;
        }
        return Some((num, j, i + 3));
    }
}

impl<'a> Doc<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            objects: HashMap::new(),
            order: Vec::new(),
            trailers: Vec::new(),
            budget: Budget::default(),
        }
    }

    pub(super) fn insert(&mut self, num: u64, obj: Obj) {
        if self.objects.insert(num, obj).is_none() {
            self.order.push(num);
        }
    }

    /// Charges `units` of document work; false once the work budget is spent (the caller stops there).
    pub(super) fn spend(&mut self, units: usize) -> bool {
        self.budget.work = self.budget.work.saturating_add(units);
        if self.budget.work <= MAX_WORK {
            return true;
        }
        self.budget.truncated = true;
        false
    }

    /// Parses one value at `start` within what is left of the document's parse budgets: the lexer sees only the
    /// bytes left and may build only the values left, so nothing past a budget is ever allocated, and failed objects
    /// re-parsed from every header inside them, trailers inside strings or object-stream offsets cannot multiply the
    /// work. None once a budget is spent (the load stops there); the value is None when the input does not parse.
    fn parse_at(&mut self, data: &[u8], start: usize) -> Option<(Option<Pv>, usize)> {
        let left = MAX_PARSED_BYTES.saturating_sub(self.budget.parsed);
        let clip = data.len().min(start.saturating_add(left));
        let mut lx = Lexer::new(&data[..clip], start);
        lx.room = MAX_PARSED_NODES.saturating_sub(self.budget.nodes);
        let value = parse_value(&mut lx, 0, None);
        self.budget.nodes = MAX_PARSED_NODES - lx.room;
        self.budget.parsed += lx.pos.min(clip).saturating_sub(start);
        if lx.exhausted || (clip < data.len() && lx.pos >= clip) {
            self.budget.truncated = true;
            return None;
        }
        Some((value, lx.pos))
    }

    pub(super) fn load(&mut self, extra: &mut Vec<Vec<u8>>) {
        let b = self.bytes;
        let mut from = 0usize;
        while let Some((num, _start, header_end)) = next_object_header(b, from) {
            if self.objects.len() >= MAX_OBJECTS {
                self.budget.truncated = true;
                break;
            }
            from = header_end;
            let Some((parsed, after)) = self.parse_at(b, header_end) else {
                break;
            };
            let Some(value) = parsed else {
                continue;
            };
            let mut lx = Lexer::new(b, after);
            let is_stream = matches!(lx.next(), Tok::Kw(ref k) if k == "stream");
            let stream = match (&value, is_stream) {
                (Pv::Dict(dict), true) => {
                    let mut start = lx.pos;
                    if b.get(start) == Some(&13) {
                        start += 1;
                    }
                    if b.get(start) == Some(&10) {
                        start += 1;
                    }
                    let mut end = None;
                    if let Some(Pv::Num(len)) = dict.get("Length")
                        && *len >= 0.0
                        && len.fract() == 0.0
                    {
                        let stop = start.saturating_add(*len as usize);
                        if stop <= b.len() {
                            // As the TypeScript copy: "endstream" within the 32 bytes after the declared length.
                            let tail = &b[stop..b.len().min(stop + 32)];
                            let k = tail.iter().take_while(|&&c| is_ws(c)).count();
                            if tail[k..].starts_with(b"endstream") {
                                end = Some(stop);
                            }
                        }
                    }
                    let end =
                        end.unwrap_or_else(|| find(b, b"endstream", start).unwrap_or(b.len()));
                    from = from.max(end);
                    Some(Stream {
                        dict: dict.clone(),
                        raw: start.min(end)..end,
                    })
                }
                _ => {
                    from = from.max(after);
                    None
                }
            };
            self.insert(num, Obj { value, stream });
        }
        let mut at = 0usize;
        while let Some(i) = find(b, b"trailer", at) {
            if self.budget.truncated {
                break;
            }
            at = i + 7;
            let mut k = at;
            while k < b.len() && is_ws(b[k]) {
                k += 1;
            }
            if !b[k.min(b.len())..].starts_with(b"<<") {
                continue;
            }
            let Some((parsed, _)) = self.parse_at(b, at) else {
                break;
            };
            if let Some(Pv::Dict(d)) = parsed {
                self.trailers.push(d);
            }
        }
        let snapshot: Vec<u64> = self.order.clone();
        for num in snapshot {
            let Some(stream) = self.objects.get(&num).and_then(|o| o.stream.as_ref()) else {
                continue;
            };
            match name_of(stream.dict.get("Type")) {
                Some("XRef") => {
                    let dict = stream.dict.clone();
                    self.trailers.push(dict);
                }
                Some("ObjStm") => {
                    let dict = stream.dict.clone();
                    let raw = stream.raw.clone();
                    let bytes = self.bytes;
                    if let Some(data) = self.decode_raw(&dict, &bytes[raw]) {
                        extra.push(data);
                        self.load_object_stream(&dict, extra.len() - 1, extra);
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn load_object_stream(&mut self, dict: &Dict, index: usize, extra: &[Vec<u8>]) {
        let (Some(Pv::Num(count)), Some(Pv::Num(first))) = (dict.get("N"), dict.get("First"))
        else {
            return;
        };
        let Some(data) = extra.get(index) else { return };
        let mut lx = Lexer::new(data, 0);
        let mut entries = Vec::new();
        let mut i = 0.0;
        while i < *count && entries.len() < MAX_OBJECTS {
            match (lx.next(), lx.next()) {
                (Tok::Num(a, _), Tok::Num(b, _)) => entries.push((a, b)),
                _ => break,
            }
            i += 1.0;
        }
        // Each offset is parsed once: entries that alias an offset another entry already took are skipped.
        let mut offsets: HashSet<u64> = HashSet::new();
        for (num, offset) in entries {
            if self.objects.len() >= MAX_OBJECTS {
                self.budget.truncated = true;
                return;
            }
            let num = num as u64;
            if self.objects.contains_key(&num) || !offsets.insert(offset.to_bits()) {
                continue;
            }
            let at = first + offset;
            if at < 0.0 {
                continue;
            }
            let Some((parsed, _)) = self.parse_at(data, at as usize) else {
                return;
            };
            if let Some(value) = parsed {
                self.insert(
                    num,
                    Obj {
                        value,
                        stream: None,
                    },
                );
            }
        }
    }

    pub(super) fn encrypted(&self) -> bool {
        self.trailers.iter().any(|t| t.has("Encrypt"))
    }

    pub(super) fn resolve<'s>(&'s self, v: Option<&'s Pv>) -> Option<&'s Pv> {
        let mut cur = v;
        for _ in 0..16 {
            match cur {
                Some(Pv::Ref(r)) => cur = self.objects.get(r).map(|o| &o.value),
                _ => return cur,
            }
        }
        match cur {
            Some(Pv::Ref(_)) => None,
            other => other,
        }
    }

    pub(super) fn dict<'s>(&'s self, v: Option<&'s Pv>) -> Option<&'s Dict> {
        match self.resolve(v) {
            Some(Pv::Dict(d)) => Some(d),
            _ => None,
        }
    }

    pub(super) fn stream_of<'s>(&'s self, v: Option<&'s Pv>) -> Option<&'s Stream> {
        let mut cur = v;
        for _ in 0..16 {
            let Some(Pv::Ref(r)) = cur else { return None };
            let obj = self.objects.get(r)?;
            if let Some(s) = &obj.stream {
                return Some(s);
            }
            cur = Some(&obj.value);
        }
        None
    }

    pub(super) fn decode(&mut self, stream_ref: Option<&Pv>) -> Option<Vec<u8>> {
        let (dict, raw) = {
            let s = self.stream_of(stream_ref)?;
            (s.dict.clone(), s.raw.clone())
        };
        let bytes = self.bytes;
        self.decode_raw(&dict, &bytes[raw])
    }

    /// The decoded stream bytes, or None for an unsupported filter, corrupt data or past the decoded-bytes budget.
    /// Every read counts, its input before anything is copied and its output after, so a content array or form that
    /// repeats one stream cannot multiply the work, and nothing is read once the budget is spent.
    pub(super) fn decode_raw(&mut self, dict: &Dict, raw: &[u8]) -> Option<Vec<u8>> {
        // Every read is work, one unit plus one per filter stage, charged before the filters are even listed: a
        // large filter array shared by an empty stream that many references repeat cannot multiply the work.
        let stages = match self.resolve(dict.get("Filter")) {
            Some(Pv::Arr(items)) => items.len(),
            _ => 1,
        };
        if !self.spend(1 + stages) {
            return None;
        }
        if self.budget.decoded.saturating_add(raw.len()) > MAX_DECODED_BYTES {
            self.budget.truncated = true;
            return None;
        }
        self.budget.decoded += raw.len();
        let data = self.decode_filters(dict, raw)?;
        if self.budget.decoded.saturating_add(data.len()) > MAX_DECODED_BYTES {
            self.budget.truncated = true;
            return None;
        }
        self.budget.decoded += data.len();
        Some(data)
    }

    fn decode_filters(&mut self, dict: &Dict, raw: &[u8]) -> Option<Vec<u8>> {
        let filters: Vec<Option<String>> = match self.resolve(dict.get("Filter")) {
            None | Some(Pv::Null) => Vec::new(),
            Some(Pv::Arr(items)) => items
                .iter()
                .map(|f| name_of(self.resolve(Some(f))).map(str::to_owned))
                .collect(),
            Some(other) => vec![name_of(Some(other)).map(str::to_owned)],
        };
        let mut data = raw.to_vec();
        for f in filters {
            match f.as_deref() {
                Some("FlateDecode" | "Fl") => {
                    let room =
                        MAX_STREAM_BYTES.min(MAX_DECODED_BYTES.saturating_sub(self.budget.decoded));
                    if room == 0 {
                        self.budget.truncated = true;
                        return None;
                    }
                    match inflate(&data, room) {
                        Inflated::Ok(out) => data = out,
                        Inflated::TooLarge => {
                            self.budget.truncated = true;
                            return None;
                        }
                        Inflated::Corrupt => return None,
                    }
                }
                Some("ASCIIHexDecode" | "AHx") => data = ascii_hex(&data),
                Some("ASCII85Decode" | "A85") => match ascii85(&data, MAX_STREAM_BYTES) {
                    Some(out) => data = out,
                    None => {
                        self.budget.truncated = true;
                        return None;
                    }
                },
                _ => return None,
            }
            // Every stage stays within the per-stream cap, so a filter chain cannot grow past it.
            if data.len() > MAX_STREAM_BYTES {
                self.budget.truncated = true;
                return None;
            }
        }
        Some(data)
    }

    /// Pages in reading order with their resources: the catalog's page tree, else every page object by number.
    pub(super) fn pages(&mut self) -> Vec<(Dict, Option<Dict>)> {
        let mut out: Vec<(Dict, Option<Dict>)> = Vec::new();
        let mut catalog: Option<Dict> = None;
        for num in &self.order {
            if let Some(Obj {
                value: Pv::Dict(d), ..
            }) = self.objects.get(num)
                && name_of(d.get("Type")) == Some("Catalog")
            {
                catalog = Some(d.clone());
            }
        }
        let mut seen: HashSet<u64> = HashSet::new();
        let mut cut = false;
        let mut work = self.budget.work;
        if let Some(cat) = &catalog {
            let root = cat.get("Pages").cloned();
            let mut walk = Walk {
                seen: &mut seen,
                out: &mut out,
                cut: &mut cut,
                work: &mut work,
            };
            self.walk(root.as_ref(), None, 0, &mut walk);
        }
        self.budget.work = work;
        if cut {
            self.budget.truncated = true;
        }
        if !out.is_empty() {
            return out;
        }
        let mut loose: Vec<u64> = self
            .order
            .iter()
            .copied()
            .filter(|n| {
                matches!(self.objects.get(n), Some(Obj { value: Pv::Dict(d), .. }) if name_of(d.get("Type")) == Some("Page"))
            })
            .collect();
        loose.sort_unstable();
        for n in loose.into_iter().take(MAX_PAGES) {
            if let Some(Obj {
                value: Pv::Dict(d), ..
            }) = self.objects.get(&n)
            {
                let resources = self.dict(d.get("Resources")).cloned();
                out.push((d.clone(), resources));
            }
        }
        out
    }

    pub(super) fn walk<'s>(
        &'s self,
        node_ref: Option<&'s Pv>,
        inherited: Option<&'s Dict>,
        depth: usize,
        w: &mut Walk<'_>,
    ) {
        if depth > 64 {
            return;
        }
        if let Some(Pv::Ref(r)) = node_ref
            && !w.seen.insert(*r)
        {
            return;
        }
        let Some(node) = self.dict(node_ref) else {
            return;
        };
        let resources = self.dict(node.get("Resources")).or(inherited);
        match self.resolve(node.get("Kids")) {
            Some(Pv::Arr(kids)) => {
                for kid in kids.iter() {
                    if w.out.len() >= MAX_PAGES {
                        *w.cut = true;
                        return;
                    }
                    // Every edge is work, so a /Kids array shared by many nodes cannot multiply the walk.
                    *w.work += 1;
                    if *w.work > MAX_WORK {
                        *w.cut = true;
                        return;
                    }
                    self.walk(Some(kid), resources, depth + 1, w);
                }
            }
            _ => {
                if name_of(node.get("Type")) == Some("Page") || node.has("Contents") {
                    w.out.push((node.clone(), resources.cloned()));
                }
            }
        }
    }

    /// Streams that look like page content when no page survived (a cut download).
    pub(super) fn loose_content_streams(&self) -> Vec<u64> {
        let mut nums: Vec<u64> = self
            .order
            .iter()
            .copied()
            .filter(|n| {
                self.objects
                    .get(n)
                    .and_then(|o| o.stream.as_ref())
                    .is_some_and(|s| {
                        !s.dict.has("Type")
                            && !s.dict.has("Subtype")
                            && !s.dict.has("Length1")
                            && !s.dict.has("N")
                    })
            })
            .collect();
        nums.sort_unstable();
        nums
    }
}

/// What one page-tree walk carries: the nodes it visited, the pages it found, whether a cap cut it, and the
/// document work it has spent.
pub(super) struct Walk<'w> {
    seen: &'w mut HashSet<u64>,
    out: &'w mut Vec<(Dict, Option<Dict>)>,
    cut: &'w mut bool,
    work: &'w mut usize,
}

pub(super) enum Inflated {
    Ok(Vec<u8>),
    TooLarge,
    Corrupt,
}

/// Inflates a zlib stream up to `room` bytes. A stream cut short answers what it held (as zlib's sync flush
/// does); one past `room` is TooLarge; corrupt data is Corrupt.
pub(super) fn inflate(data: &[u8], room: usize) -> Inflated {
    let mut d = Decompress::new(true);
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let (in_before, out_before) = (d.total_in(), d.total_out());
        let consumed = usize::try_from(in_before).map_or(data.len(), |c| c.min(data.len()));
        let status = match d.decompress(&data[consumed..], &mut chunk, FlushDecompress::Sync) {
            Ok(status) => status,
            Err(_) => return Inflated::Corrupt,
        };
        let produced = usize::try_from(d.total_out() - out_before).unwrap_or(usize::MAX);
        if out.len().saturating_add(produced) > room {
            return Inflated::TooLarge;
        }
        out.extend_from_slice(&chunk[..produced.min(chunk.len())]);
        if status == Status::StreamEnd || (d.total_in() == in_before && d.total_out() == out_before)
        {
            return Inflated::Ok(out);
        }
    }
}

pub(super) fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut hi: Option<u8> = None;
    for &c in data {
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

/// ASCII85 decoding, or None past `cap` output bytes ("z" turns one byte into four).
pub(super) fn ascii85(data: &[u8], cap: usize) -> Option<Vec<u8>> {
    pub(super) fn flush(group: &[u64], n: usize, out: &mut Vec<u8>) {
        let v = group.iter().fold(0u64, |v, &g| v * 85 + g);
        let bytes = [
            ((v >> 24) & 0xff) as u8,
            ((v >> 16) & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
        ];
        out.extend_from_slice(&bytes[..n]);
    }
    let mut out = Vec::new();
    let mut group: Vec<u64> = Vec::with_capacity(5);
    for &c in data {
        if c == b'~' {
            break;
        }
        if is_ws(c) {
            continue;
        }
        if out.len() > cap {
            return None;
        }
        if c == b'z' && group.is_empty() {
            out.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        if !(0x21..=0x75).contains(&c) {
            continue;
        }
        group.push(u64::from(c - 0x21));
        if group.len() == 5 {
            flush(&group, 4, &mut out);
            group.clear();
        }
    }
    if group.len() > 1 {
        let n = group.len() - 1;
        while group.len() < 5 {
            group.push(84);
        }
        flush(&group, n, &mut out);
    }
    Some(out)
}
