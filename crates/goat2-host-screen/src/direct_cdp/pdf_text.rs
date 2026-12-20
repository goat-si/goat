//! Bounded PDF text extraction for tab.fetch() and tab.read() of PDF documents on the direct backend.
//!
//! The Rust copy of apps/desktop/src/screen/PdfText.ts, decision for decision: the page tree (catalog -> pages,
//! inherited resources), each page's content streams and the Form XObjects they draw, strings decoded with each
//! font's ToUnicode CMap (CID / Identity-H fonts), else the simple font's encoding (WinAnsi plus /Differences).
//! Object streams, FlateDecode, ASCIIHexDecode and ASCII85Decode are read; encrypted documents are reported, never
//! decrypted. Every dimension is capped and a document past a cap answers what was read with truncated: true. Both
//! copies read the fixtures in testdata/pdf.

use serde_json::{Value, json};
use std::collections::HashMap;

mod fonts;
mod parse;

use fonts::{Font, FontKind, Shown, make_font};
use parse::{
    Budget, Dict, Doc, Lexer, MAX_INPUT_BYTES, Pv, Tok, find, is_ws, name_of, parse_value,
};

const MAX_OPERATORS: usize = 2_000_000;
const MAX_FORM_DEPTH: usize = 4;
/// Most characters (UTF-16 units, as in the TypeScript copy) of text one document answers.
pub(crate) const MAX_TEXT_CHARS: usize = 512 * 1024;

/// What came out of a PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PdfStatus {
    /// Readable text came out.
    Text,
    /// The document is encrypted.
    Encrypted,
    /// Pages without any text (scanned or image-only).
    NoText,
    /// Text whose characters cannot be mapped to Unicode, or no readable structure.
    Unreadable,
}

impl PdfStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Encrypted => "encrypted",
            Self::NoText => "no_text",
            Self::Unreadable => "unreadable",
        }
    }
}

/// The text of a PDF and how it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PdfText {
    pub(crate) status: PdfStatus,
    pub(crate) text: String,
    pub(crate) pages: usize,
    pub(crate) truncated: bool,
}

impl PdfText {
    /// The one-line note an agent reads with the text, or in its place; None when the whole text came out.
    pub(crate) fn note(&self) -> Option<&'static str> {
        match self.status {
            PdfStatus::Text => self.truncated.then_some(
                "The PDF was cut at a size limit; this is the text of the part that was read.",
            ),
            PdfStatus::Encrypted => Some(
                "The PDF is encrypted; its text cannot be read. Use tab.screenshot() to view its pages.",
            ),
            PdfStatus::NoText => Some(
                "The PDF has no text layer (scanned or image-only pages). Use tab.screenshot() to view its pages.",
            ),
            PdfStatus::Unreadable => Some(if self.truncated {
                "The PDF was cut at a size limit and the part that was read holds no readable text. Use tab.screenshot() to view its pages."
            } else {
                "The PDF's text could not be read (fonts without a Unicode map, or an unsupported format). Use tab.screenshot() to view its pages."
            }),
        }
    }

    /// The `pdf` object of a fetch or read reply: status, pages and the note when there is one.
    pub(crate) fn info(&self) -> Value {
        let mut info = json!({"status": self.status.as_str(), "pages": self.pages});
        if let Some(note) = self.note() {
            info["note"] = json!(note);
        }
        info
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// Collects shown text in reading order: a new baseline starts a line; within a line a gap wider than a fraction of
/// the font size, measured from where the previous run ended, is a space.
#[derive(Default)]
struct Sink {
    parts: Vec<String>,
    /// Font decoders of this document, by font object number.
    fonts: HashMap<u64, std::rc::Rc<Font>>,
    chars: usize,
    shows: usize,
    unmapped: usize,
    mapped: usize,
    full: bool,
    x: f64,
    y: f64,
    line_x: f64,
    line_y: f64,
    scale_x: f64,
    scale_y: f64,
    font_size: f64,
    last_y: Option<f64>,
    last_end_x: Option<f64>,
    pending_space: bool,
    pending_line: bool,
}

impl Sink {
    fn new() -> Self {
        Self {
            scale_x: 1.0,
            scale_y: 1.0,
            font_size: 1.0,
            ..Self::default()
        }
    }
    fn begin_text(&mut self) {
        (self.x, self.line_x, self.y, self.line_y) = (0.0, 0.0, 0.0, 0.0);
        (self.scale_x, self.scale_y) = (1.0, 1.0);
    }
    fn set_matrix(&mut self, a: f64, d: f64, e: f64, f: f64) {
        self.scale_x = if a == 0.0 { 1.0 } else { a };
        self.scale_y = if d == 0.0 { 1.0 } else { d };
        (self.x, self.line_x, self.y, self.line_y) = (e, e, f, f);
    }
    fn move_line(&mut self, tx: f64, ty: f64) {
        self.line_x += tx * self.scale_x;
        self.line_y += ty * self.scale_y;
        (self.x, self.y) = (self.line_x, self.line_y);
    }
    fn next_line(&mut self) {
        self.pending_line = true;
        self.x = self.line_x;
    }
    fn adjust(&mut self, thousandths: f64, known_widths: bool) {
        self.x -= thousandths / 1000.0 * self.font_size * self.scale_x;
        if !known_widths && thousandths < -200.0 {
            self.pending_space = true;
        }
    }
    fn page(&mut self) {
        if self.chars > 0 {
            self.push("\n\n");
        }
        self.last_y = None;
        self.last_end_x = None;
        self.pending_line = false;
        self.pending_space = false;
    }
    fn show(&mut self, shown: Shown) {
        self.shows += 1;
        self.unmapped += shown.unmapped;
        self.mapped += utf16_len(&shown.text);
        let em = match (self.font_size * self.scale_x).abs() {
            v if v == 0.0 || v.is_nan() => 1.0,
            v => v,
        };
        let start_x = self.x;
        if let Some(adv) = shown.advance {
            self.x += adv * self.font_size * self.scale_x;
        }
        if shown.text.is_empty() {
            return;
        }
        let prev_ends_space = self
            .parts
            .last()
            .is_none_or(|p| p.is_empty() || p.chars().last().is_some_and(is_js_space));
        let tolerance = ((self.font_size * self.scale_y).abs() * 0.3).max(1.0);
        let new_line = self
            .last_y
            .is_some_and(|ly| self.pending_line || (self.y - ly).abs() > tolerance);
        if new_line {
            self.push("\n");
        } else if self.last_y.is_some()
            && !prev_ends_space
            && !shown.text.chars().next().is_some_and(is_js_space)
        {
            let space = match self.last_end_x {
                None => self.pending_space,
                Some(end) => (start_x - end).abs() > em * 0.15,
            };
            if space {
                self.push(" ");
            }
        }
        self.pending_line = false;
        self.pending_space = false;
        self.last_y = Some(self.y);
        self.last_end_x = shown.advance.map(|_| self.x);
        self.push(&shown.text);
    }
    fn push(&mut self, text: &str) {
        if self.full {
            return;
        }
        let room = MAX_TEXT_CHARS - self.chars;
        let len = utf16_len(text);
        if len > room {
            let mut units = 0;
            let mut cut = 0;
            for (at, c) in text.char_indices() {
                if units + c.len_utf16() > room {
                    break;
                }
                units += c.len_utf16();
                cut = at + c.len_utf8();
            }
            self.parts.push(text[..cut].to_owned());
            self.chars += room;
            self.full = true;
            return;
        }
        self.parts.push(text.to_owned());
        self.chars += len;
    }
}

/// The next two-letter operator (ID, EI) standing alone between whitespace, from `from`.
fn find_word(data: &[u8], from: usize, a: u8, b: u8) -> Option<usize> {
    let mut i = from;
    while i + 1 < data.len() {
        if data[i] == a
            && data[i + 1] == b
            && (i == 0 || is_ws(data[i - 1]))
            && (i + 2 >= data.len() || is_ws(data[i + 2]))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn run_content(
    doc: &mut Doc<'_>,
    data: &[u8],
    resources: Option<&Dict>,
    sink: &mut Sink,
    depth: usize,
) {
    let mut lx = Lexer::new(data, 0);
    let mut operands: Vec<Pv> = Vec::new();
    let latin1 = std::rc::Rc::new(Font {
        kind: FontKind::Latin1,
        widths: None,
    });
    let mut font = latin1.clone();
    let mut known_widths = false;
    let num = |ops: &[Pv], i: usize| match ops.len().checked_sub(i).and_then(|k| ops.get(k)) {
        Some(Pv::Num(n)) => *n,
        _ => 0.0,
    };
    loop {
        if sink.full {
            return;
        }
        doc.budget.operators += 1;
        if doc.budget.operators > MAX_OPERATORS {
            doc.budget.truncated = true;
            return;
        }
        let op = match lx.next() {
            Tok::Eof => return,
            Tok::Kw(k) => k,
            t => {
                // Operand values (the items of a TJ array included) count against the operator budget as they are
                // built.
                lx.room = MAX_OPERATORS.saturating_sub(doc.budget.operators);
                let parsed = parse_value(&mut lx, 1, Some(t));
                doc.budget.operators = MAX_OPERATORS - lx.room;
                if lx.exhausted {
                    doc.budget.truncated = true;
                    return;
                }
                let Some(v) = parsed else {
                    return;
                };
                operands.push(v);
                if operands.len() > 64 {
                    operands.remove(0);
                }
                continue;
            }
        };
        let last = operands.last().cloned();
        match op.as_str() {
            "BI" => {
                let Some(id) = find_word(data, lx.pos, b'I', b'D') else {
                    return;
                };
                let Some(end) = find_word(data, id + 3, b'E', b'I') else {
                    return;
                };
                lx.pos = end + 2;
            }
            "BT" => sink.begin_text(),
            "Tf" => {
                if let Some(Pv::Name(name)) =
                    operands.len().checked_sub(2).and_then(|k| operands.get(k))
                {
                    // One decoder per font object per document: a CMap is parsed once however many pages use it.
                    font = match resources.and_then(|r| doc.dict(r.get("Font")).cloned()) {
                        None => latin1.clone(),
                        Some(font_dict) => match font_dict.get(name) {
                            Some(Pv::Ref(num)) => match sink.fonts.get(num) {
                                Some(f) => f.clone(),
                                None => {
                                    let made =
                                        std::rc::Rc::new(make_font(doc, Some(&Pv::Ref(*num))));
                                    sink.fonts.insert(*num, made.clone());
                                    made
                                }
                            },
                            other => std::rc::Rc::new(make_font(doc, other)),
                        },
                    };
                }
                let size = num(&operands, 1);
                sink.font_size = if size == 0.0 { 1.0 } else { size };
            }
            "Td" | "TD" => sink.move_line(num(&operands, 2), num(&operands, 1)),
            "Tm" => sink.set_matrix(
                num(&operands, 6),
                num(&operands, 3),
                num(&operands, 2),
                num(&operands, 1),
            ),
            "T*" => sink.next_line(),
            "Tj" | "'" | "\"" => {
                if op != "Tj" {
                    sink.next_line();
                }
                if let Some(Pv::Str(s)) = &last {
                    let shown = font.decode(
                        s,
                        &mut doc.budget,
                        MAX_TEXT_CHARS.saturating_sub(sink.chars) + 1,
                    );
                    known_widths = shown.advance.is_some();
                    sink.show(shown);
                }
            }
            "TJ" => {
                if let Some(Pv::Arr(items)) = &last {
                    for item in items.iter() {
                        match item {
                            Pv::Num(n) => sink.adjust(*n, known_widths),
                            Pv::Str(s) => {
                                let shown = font.decode(
                                    s,
                                    &mut doc.budget,
                                    MAX_TEXT_CHARS.saturating_sub(sink.chars) + 1,
                                );
                                known_widths = shown.advance.is_some();
                                sink.show(shown);
                            }
                            _ => {}
                        }
                    }
                }
            }
            "Do" if depth < MAX_FORM_DEPTH => {
                if let Some(Pv::Name(name)) = &last
                    && let Some(xobjects) =
                        resources.and_then(|r| doc.dict(r.get("XObject")).cloned())
                    && let Some(form_ref) = xobjects.get(name).cloned()
                    && let Some(form) = doc.stream_of(Some(&form_ref))
                    && name_of(form.dict.get("Subtype")) == Some("Form")
                {
                    let own = doc.dict(form.dict.get("Resources")).cloned();
                    if let Some(body) = doc.decode(Some(&form_ref)) {
                        let res = own.as_ref().or(resources);
                        run_content(doc, &body, res, sink, depth + 1);
                    }
                }
            }
            _ => {}
        }
        operands.clear();
    }
}

fn is_readable(text: &str) -> bool {
    let (mut total, mut printable) = (0usize, 0usize);
    for c in text.chars() {
        let code = u32::from(c);
        if code == 10 || code == 32 {
            continue;
        }
        total += 1;
        if code != 0xfffd && code >= 0x20 && code != 0x7f && !(0x80..0xa0).contains(&code) {
            printable += 1;
        }
    }
    total > 0 && printable as f64 / total as f64 >= 0.85
}

fn tidy(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|&c| !matches!(u32::from(c), 0..=8 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f))
        .collect();
    let lines: Vec<String> = cleaned
        .split('\n')
        .map(|line| {
            let mut out = String::new();
            let mut in_run = false;
            for c in line.chars() {
                if matches!(c, ' ' | '\t' | '\u{a0}') {
                    if !in_run {
                        out.push(' ');
                    }
                    in_run = true;
                } else {
                    out.push(c);
                    in_run = false;
                }
            }
            out.trim_matches(is_js_space).to_owned()
        })
        .collect();
    let mut joined = lines.join("\n");
    while joined.contains("\n\n\n") {
        joined = joined.replace("\n\n\n", "\n\n");
    }
    joined.trim_matches(is_js_space).to_owned()
}

/// Extracts the text of a PDF; never panics, bounded in time and memory by the limits above.
pub(crate) fn extract(input: &[u8], input_truncated: bool) -> PdfText {
    extract_inner(input, input_truncated).0
}

fn extract_inner(input: &[u8], input_truncated: bool) -> (PdfText, Budget, usize) {
    let mut bytes = input;
    let mut cut = input_truncated;
    if bytes.len() > MAX_INPUT_BYTES {
        bytes = &bytes[..MAX_INPUT_BYTES];
        cut = true;
    }
    let head = &bytes[..bytes.len().min(1024)];
    if find(head, b"%PDF-", 0).is_none() {
        return (
            PdfText {
                status: PdfStatus::Unreadable,
                text: String::new(),
                pages: 0,
                truncated: cut,
            },
            Budget::default(),
            0,
        );
    }
    let mut doc = Doc::new(bytes);
    let mut extra: Vec<Vec<u8>> = Vec::new();
    doc.load(&mut extra);
    let pages = doc.pages();
    let page_count = pages.len();
    if doc.encrypted() {
        return (
            PdfText {
                status: PdfStatus::Encrypted,
                text: String::new(),
                pages: page_count,
                truncated: cut || doc.budget.truncated,
            },
            doc.budget,
            0,
        );
    }
    let mut sink = Sink::new();
    let mut pages_visited = 0usize;
    if pages.is_empty() {
        for num in doc.loose_content_streams() {
            if let Some(data) = doc.decode(Some(&Pv::Ref(num))) {
                run_content(&mut doc, &data, None, &mut sink, 0);
            }
            if sink.full || doc.budget.truncated {
                break;
            }
        }
    } else {
        for (page, resources) in &pages {
            pages_visited += 1;
            sink.page();
            let items: std::rc::Rc<Vec<Pv>> = match doc.resolve(page.get("Contents")) {
                Some(Pv::Arr(list)) => list.clone(),
                _ => std::rc::Rc::new(page.get("Contents").cloned().into_iter().collect()),
            };
            // A page's content array is one stream split in parts: join them before reading.
            let mut joined = Vec::new();
            for item in items.iter() {
                // Every reference is work, followed or not, so many pages sharing one large content array cannot
                // multiply it.
                if !doc.spend(1) {
                    break;
                }
                if let Some(data) = doc.decode(Some(item)) {
                    joined.extend_from_slice(&data);
                    joined.push(b'\n');
                }
                // Past a budget nothing more is read: the remaining references are not even looked at.
                if doc.budget.truncated {
                    break;
                }
            }
            run_content(&mut doc, &joined, resources.as_ref(), &mut sink, 0);
            if sink.full || doc.budget.truncated {
                break;
            }
        }
    }
    let truncated = cut || doc.budget.truncated || sink.full;
    let text = tidy(&sink.parts.concat());
    let result = if !text.is_empty() && is_readable(&text) && sink.mapped >= sink.unmapped {
        PdfText {
            status: PdfStatus::Text,
            text,
            pages: page_count,
            truncated,
        }
    } else if sink.shows == 0 && page_count > 0 {
        PdfText {
            status: PdfStatus::NoText,
            text: String::new(),
            pages: page_count,
            truncated,
        }
    } else {
        PdfText {
            status: PdfStatus::Unreadable,
            text: String::new(),
            pages: page_count,
            truncated,
        }
    };
    (result, doc.budget, pages_visited)
}

#[cfg(test)]
#[path = "pdf_text_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pdf_text_bounds_tests.rs"]
mod bounds_tests;
