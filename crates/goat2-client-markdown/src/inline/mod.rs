//! Inline parsing: the commonmark.js delimiter algorithm, emitted as flat styled runs.
//!
//! Linear time on any input:
//! - emphasis uses `openers_bottom` per (character, can open, run length % 6);
//! - code spans find closers in a per-length index of backtick runs whose cursors only move forward;
//! - only the nearest bracket is tried at `]`, and "links cannot contain links" is a watermark on the
//!   bracket stack (images do not move it);
//! - link destination and title scans are memoized, bare destinations nest at most 32 parentheses, and
//!   entity and autolink scans are bounded.
//!
//! GFM: `~~strike~~` (two tildes only, like web's `singleTilde: false`), extended autolinks (`http(s)://`,
//! `www.`) plus bare `goat-thread://v1/<id>`. Emphasis flanking is CJK-friendly (remark-cjk-friendly, as
//! web's pipeline): `**한글(강조)**입니다` is strong. Raw HTML stays text; reference links are not
//! resolved (a later definition would rewrite a settled block).

use crate::entities::lookup_entity;
use crate::model::{
    LinkKind, RichText, RunKind, STYLE_EMPHASIS, STYLE_STRIKETHROUGH, STYLE_STRONG,
};
use crate::span::Utf16Index;
use std::collections::HashMap;

mod autolink;
mod emit;

const BACKTICK: u8 = b'\x60';
const MAX_DESTINATION_PARENS: usize = 32;

/// Leaf text to parse, built from source slices, with the map back to source bytes.
#[derive(Debug, Default)]
pub(crate) struct Content {
    pub text: String,
    pieces: Vec<Piece>,
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    c: usize,
    s: usize,
    len: usize,
}

impl Content {
    pub(crate) fn push_src(&mut self, src: &str, start: usize, end: usize) {
        if end > start {
            self.pieces.push(Piece {
                c: self.text.len(),
                s: start,
                len: end - start,
            });
            self.text.push_str(&src[start..end]);
        }
    }

    /// Text with no source of its own (a line join).
    pub(crate) fn push_str(&mut self, s: &str) {
        self.text.push_str(s);
    }

    /// Source byte where content byte `p` starts.
    fn map_start(&self, p: usize) -> usize {
        let i = self.pieces.partition_point(|x| x.c <= p);
        if i == 0 {
            return self.pieces.first().map_or(0, |x| x.s);
        }
        let x = self.pieces[i - 1];
        x.s + (p - x.c).min(x.len)
    }

    /// Source byte where content ending at `p` ends.
    fn map_end(&self, p: usize) -> usize {
        let i = self.pieces.partition_point(|x| x.c < p);
        if i == 0 {
            return self.pieces.first().map_or(0, |x| x.s);
        }
        let x = self.pieces[i - 1];
        if p <= x.c + x.len {
            x.s + p - x.c
        } else {
            self.pieces.get(i).map_or(x.s + x.len, |n| n.s)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nk {
    Text,
    Code,
    Soft,
    Hard,
    Removed,
}

#[derive(Debug)]
struct Node {
    kind: Nk,
    text: String,
    c_start: usize,
    c_end: usize,
    /// Delimiter runs, brackets and autolinks never merge with neighbouring text.
    fixed: bool,
    link: Option<usize>,
}

#[derive(Debug)]
struct Delim {
    ch: u8,
    node: usize,
    count: usize,
    orig: usize,
    can_open: bool,
    can_close: bool,
    prev: Option<usize>,
    next: Option<usize>,
}

#[derive(Debug)]
struct Bracket {
    node: usize,
    image: bool,
    prev_delim: Option<usize>,
    c_start: usize,
}

#[derive(Debug)]
struct LinkDraft {
    kind: LinkKind,
    href: String,
    title: Option<String>,
    c_start: usize,
    c_end: usize,
}

/// Next byte matching a set, skipping backslash escapes, memoized for non-decreasing starts.
#[derive(Debug, Default)]
struct Finder {
    valid: bool,
    start: usize,
    end: usize,
}

impl Finder {
    fn find(&mut self, b: &[u8], from: usize, hit: impl Fn(u8) -> bool) -> usize {
        if self.valid && from >= self.start && from <= self.end {
            return self.end;
        }
        let mut i = from;
        while i < b.len() {
            if b[i] == b'\\' && b.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) {
                i += 2;
                continue;
            }
            if hit(b[i]) {
                break;
            }
            i += 1;
        }
        self.valid = true;
        self.start = from;
        self.end = i.min(b.len());
        self.end
    }
}

/// Maximal backtick or dollar runs by length, each with a forward-only cursor.
#[derive(Debug, Default)]
struct RunsByLength {
    by_len: HashMap<usize, (Vec<usize>, usize)>,
}

impl RunsByLength {
    fn build(b: &[u8], marker: u8) -> Self {
        let mut by_len: HashMap<usize, (Vec<usize>, usize)> = HashMap::new();
        // A dollar within a code span cannot close a preceding currency
        // symbol or formula. This scan owns its own forward-only cursor.
        let mut ticks = None;
        let mut i = 0;
        while i < b.len() {
            if marker == b'$' && b[i] == b'\\' {
                i += 2;
            } else if marker == b'$' && b[i] == BACKTICK {
                let width = b[i..].iter().take_while(|&&c| c == BACKTICK).count();
                let index = ticks.get_or_insert_with(|| Self::build(b, BACKTICK));
                i = index.closer(width, i + width).unwrap_or(i) + width;
            } else if b[i] == marker {
                let start = i;
                while i < b.len() && b[i] == marker {
                    i += 1;
                }
                by_len.entry(i - start).or_default().0.push(start);
            } else {
                i += 1;
            }
        }
        Self { by_len }
    }

    /// The first run of exactly `len` markers starting at or after `from`.
    fn closer(&mut self, len: usize, from: usize) -> Option<usize> {
        let (runs, cursor) = self.by_len.get_mut(&len)?;
        while *cursor < runs.len() && runs[*cursor] < from {
            *cursor += 1;
        }
        runs.get(*cursor).copied()
    }
}

pub(crate) fn is_unicode_punct(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    matches!(c as u32,
        0x00A1..=0x00A9 | 0x00AB..=0x00AC | 0x00AE..=0x00B1 | 0x00B4 | 0x00B6..=0x00B8 | 0x00BB | 0x00BF
        | 0x00D7 | 0x00F7 | 0x2010..=0x2027 | 0x2030..=0x205E | 0x20A0..=0x20C0 | 0x2100..=0x214F
        | 0x2190..=0x23FF | 0x2500..=0x27BF | 0x2900..=0x2BFF | 0x2E00..=0x2E7F | 0x3001..=0x3003
        | 0x3008..=0x3020 | 0x3030 | 0x303D | 0x30FB | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F | 0xFF01..=0xFF0F
        | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65 | 0xFFE0..=0xFFEE | 0x1F000..=0x1FAFF)
}

/// Hangul, kana, CJK ideographs and CJK punctuation / full-width forms.
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x3000..=0x303F | 0x3040..=0x30FF | 0x3100..=0x318F
        | 0x31A0..=0x31FF | 0x3200..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

/// Currency-safe plausibility gate for single-dollar `$inner$` spans in `t[inner_start..close]`.
///
/// Rejects currency patterns (`$100-$200`, `$10/$20`, `$100–$200`, `$5 and $10`, `$100-$USD`,
/// `$10/$mo`, `$100-$200($x$)`, `$100은($x$)`) while preserving legitimate inline math (`$x^2$`,
/// `$1 + 1 = 2$`, `$2x + 3y$`, `$10^6$`, `$x$입니다`, `**확률 $p$**로`).
pub(crate) fn is_currency_safe_inline_dollar(t: &str, inner_start: usize, close: usize) -> bool {
    let b = t.as_bytes();
    if inner_start >= close
        || b[inner_start].is_ascii_whitespace()
        || b[close - 1].is_ascii_whitespace()
    {
        return false;
    }
    if b[inner_start..close].contains(&b'\n') {
        return false;
    }
    // A closing single `$` is never immediately followed by an ASCII alphanumeric or `_`
    // (rejects `$100-$200`, `$10/$20`, `$100-$USD`, `$10/$mo`; allows `$x$입니다`, `$x$,`, `$x$)`).
    if b.get(close + 1)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return false;
    }
    // Never end an inline formula on a dangling opening bracket/paren like `$200($` before `$x$`.
    if matches!(b[close - 1], b'(' | b'[') {
        return false;
    }
    if b[inner_start].is_ascii_digit() {
        // Reject dangling connectors right before the closing `$` (`$100-$`, `$10/$`, `$100,$`, `$100–$`).
        if matches!(b[close - 1], b'-' | b'+' | b'/' | b',' | b';' | b':' | b'~') {
            return false;
        }
        let inner = &t[inner_start..close];
        if inner.ends_with('\u{2013}') || inner.ends_with('\u{2014}') {
            return false;
        }
        // Scan past leading currency digits `[0-9.,]+`.
        let mut after_num = inner_start;
        while after_num < close
            && (b[after_num].is_ascii_digit() || matches!(b[after_num], b'.' | b','))
        {
            after_num += 1;
        }
        if after_num < close {
            let has_backslash = b[inner_start..close].contains(&b'\\');
            if !has_backslash && inner.chars().any(is_cjk) {
                return false;
            }
            if b[after_num].is_ascii_whitespace() {
                let has_math_op = b[inner_start..close].iter().any(|&c| {
                    matches!(
                        c,
                        b'\\'
                            | b'^'
                            | b'_'
                            | b'='
                            | b'+'
                            | b'-'
                            | b'*'
                            | b'/'
                            | b'<'
                            | b'>'
                            | b'{'
                            | b'}'
                    )
                });
                if !has_math_op {
                    return false;
                }
            }
        }
    }
    true
}

/// (left-flanking, right-flanking) for a delimiter run between `before` and `after` (`\n` at the
/// edges). A CJK character on the far side counts like whitespace next to punctuation.
fn flanking(before: char, after: char) -> (bool, bool) {
    let (bw, aw) = (before.is_whitespace(), after.is_whitespace());
    let (bp, ap) = (is_unicode_punct(before), is_unicode_punct(after));
    let left = !aw && (!ap || bw || bp || is_cjk(before));
    let right = !bw && (!bp || aw || ap || is_cjk(after));
    (left, right)
}

fn is_special(b: u8) -> bool {
    matches!(
        b,
        b'\n' | b'\\' | BACKTICK | b'$' | b'*' | b'_' | b'~' | b'[' | b'!' | b']' | b'<' | b'&'
    )
}

fn is_autolink_letter(b: u8) -> bool {
    matches!(b, b'h' | b'H' | b'w' | b'W' | b'g' | b'G')
}

/// Decodes backslash escapes and entities (link destinations and titles, code info strings).
pub(crate) fn decode_text(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut copied = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if b.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => {
                out.push_str(&s[copied..i]);
                out.push(b[i + 1] as char);
                i += 2;
                copied = i;
            }
            b'&' => match parse_entity(b, i) {
                Some((decoded, end)) => {
                    out.push_str(&s[copied..i]);
                    out.push_str(&decoded);
                    i = end;
                    copied = i;
                }
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    out.push_str(&s[copied..]);
    out
}

/// `&name;`, `&#123;` or `&#x1F600;` at `p`: the decoded text and the end. Scans at most 33 bytes.
fn parse_entity(b: &[u8], p: usize) -> Option<(String, usize)> {
    let mut i = p + 1;
    if b.get(i) == Some(&b'#') {
        i += 1;
        let hex = matches!(b.get(i), Some(b'x' | b'X'));
        if hex {
            i += 1;
        }
        let start = i;
        let max = if hex { 6 } else { 7 };
        while i < b.len()
            && i - start < max
            && (if hex {
                b[i].is_ascii_hexdigit()
            } else {
                b[i].is_ascii_digit()
            })
        {
            i += 1;
        }
        if i == start || b.get(i) != Some(&b';') {
            return None;
        }
        let digits = std::str::from_utf8(&b[start..i]).ok()?;
        let code = u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok()?;
        let c = if code == 0 {
            '\u{FFFD}'
        } else {
            char::from_u32(code).unwrap_or('\u{FFFD}')
        };
        return Some((c.to_string(), i + 1));
    }
    let start = i;
    while i < b.len() && i - start < 32 && b[i].is_ascii_alphanumeric() {
        i += 1;
    }
    if i == start || b.get(i) != Some(&b';') || !b[start].is_ascii_alphabetic() {
        return None;
    }
    let name = std::str::from_utf8(&b[start..i]).ok()?;
    lookup_entity(name).map(|v| (v.to_string(), i + 1))
}

/// Destination range, optional title range and end of an inline link's `(...)` tail.
type LinkTail = ((usize, usize), Option<(usize, usize)>, usize);

/// (kind, style, link, image, display text, content start, content end) of a run being emitted.
type PendingRun = (
    RunKind,
    u8,
    Option<usize>,
    Option<usize>,
    String,
    usize,
    usize,
);

struct Parser<'a> {
    t: &'a str,
    b: &'a [u8],
    pos: usize,
    nodes: Vec<Node>,
    delims: Vec<Delim>,
    head: Option<usize>,
    last: Option<usize>,
    brackets: Vec<Bracket>,
    watermark: usize,
    styles: Vec<(usize, usize, u8)>,
    links: Vec<LinkDraft>,
    /// (first node, close node, link) of explicit links and images.
    link_ranges: Vec<(usize, usize, usize)>,
    image_ranges: Vec<(usize, usize, usize)>,
    ticks: Option<RunsByLength>,
    dollars: Option<RunsByLength>,
    angle: Finder,
    dquote: Finder,
    squote: Finder,
    paren: Finder,
}

/// Parses leaf content into display text and runs.
pub(crate) fn parse_inline(content: &Content, utf16: &Utf16Index) -> RichText {
    let t = content.text.as_str();
    let mut p = Parser {
        t,
        b: t.as_bytes(),
        pos: 0,
        nodes: Vec::new(),
        delims: Vec::new(),
        head: None,
        last: None,
        brackets: Vec::new(),
        watermark: 0,
        styles: Vec::new(),
        links: Vec::new(),
        link_ranges: Vec::new(),
        image_ranges: Vec::new(),
        ticks: None,
        dollars: None,
        angle: Finder::default(),
        dquote: Finder::default(),
        squote: Finder::default(),
        paren: Finder::default(),
    };
    p.run();
    p.emit(content, utf16)
}

impl Parser<'_> {
    fn run(&mut self) {
        while self.pos < self.b.len() {
            let c = self.b[self.pos];
            match c {
                b'\n' => self.newline(),
                b'\\' => self.backslash(),
                BACKTICK => self.code_span(),
                b'$' => self.literal_math(),
                b'*' | b'_' => self.delim_run(c),
                b'~' => self.tilde(),
                b'[' => {
                    let node = self.push_node(Nk::Text, "[".into(), self.pos, self.pos + 1, true);
                    self.push_bracket(node, false);
                    self.pos += 1;
                }
                b'!' if self.b.get(self.pos + 1) == Some(&b'[') => {
                    let node = self.push_node(Nk::Text, "![".into(), self.pos, self.pos + 2, true);
                    self.push_bracket(node, true);
                    self.pos += 2;
                }
                b']' => self.close_bracket(),
                b'<' => {
                    if !self.angle_autolink() {
                        let end = self.raw_tag_end().unwrap_or(self.pos + 1);
                        self.push_text(self.pos, end);
                        self.pos = end;
                    }
                }
                b'&' => self.entity(),
                _ => {
                    if !(is_autolink_letter(c)
                        && self.at_boundary(self.pos)
                        && self.extended_autolink())
                    {
                        self.plain();
                    }
                }
            }
        }
        self.process_emphasis(None);
    }

    fn at_boundary(&self, i: usize) -> bool {
        i == 0
            || matches!(
                self.b[i - 1],
                b' ' | b'\t' | b'\n' | b'*' | b'_' | b'~' | b'('
            )
    }

    fn plain(&mut self) {
        let start = self.pos;
        let mut i = start + 1;
        while i < self.b.len() {
            let c = self.b[i];
            if is_special(c) || (is_autolink_letter(c) && self.at_boundary(i)) {
                break;
            }
            i += 1;
        }
        // Specials are ASCII, so `i` is a character boundary; a non-ASCII first byte runs to one too.
        while !self.t.is_char_boundary(i) {
            i += 1;
        }
        self.push_text(start, i);
        self.pos = i;
    }

    fn push_node(
        &mut self,
        kind: Nk,
        text: String,
        c_start: usize,
        c_end: usize,
        fixed: bool,
    ) -> usize {
        self.nodes.push(Node {
            kind,
            text,
            c_start,
            c_end,
            fixed,
            link: None,
        });
        self.nodes.len() - 1
    }

    fn push_text(&mut self, start: usize, end: usize) {
        let s = &self.t[start..end];
        self.push_owned(s.to_string(), start, end);
    }

    fn push_owned(&mut self, text: String, start: usize, end: usize) {
        if let Some(last) = self.nodes.last_mut()
            && last.kind == Nk::Text
            && !last.fixed
            && last.c_end == start
        {
            last.text.push_str(&text);
            last.c_end = end;
            return;
        }
        self.push_node(Nk::Text, text, start, end, false);
    }

    fn push_bracket(&mut self, node: usize, image: bool) {
        let c_start = self.nodes[node].c_start;
        self.brackets.push(Bracket {
            node,
            image,
            prev_delim: self.last,
            c_start,
        });
    }

    fn pop_bracket(&mut self) -> Option<Bracket> {
        let b = self.brackets.pop();
        self.watermark = self.watermark.min(self.brackets.len());
        b
    }

    fn skip_spaces(&mut self) {
        while matches!(self.b.get(self.pos), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    fn newline(&mut self) {
        let at = self.pos;
        let mut hard = false;
        if let Some(last) = self.nodes.last_mut()
            && last.kind == Nk::Text
            && !last.fixed
        {
            // Only literal spaces count: "&#32;" before a line ending is text, not a hard break.
            let source = &self.t[last.c_start..last.c_end];
            let literal = source.len() - source.trim_end_matches(' ').len();
            let trailing = literal.min(last.text.len() - last.text.trim_end_matches(' ').len());
            let kept = last.text.len() - trailing;
            hard = trailing >= 2;
            if trailing > 0 {
                last.text.truncate(kept);
                last.c_end = last.c_end.saturating_sub(trailing).max(last.c_start);
                if last.text.is_empty() {
                    last.kind = Nk::Removed;
                }
            }
        }
        let kind = if hard { Nk::Hard } else { Nk::Soft };
        self.push_node(kind, "\n".into(), at, at + 1, true);
        self.pos += 1;
        self.skip_spaces();
    }

    fn backslash(&mut self) {
        let at = self.pos;
        match self.b.get(at + 1) {
            Some(b'\n') => {
                self.push_node(Nk::Hard, "\n".into(), at, at + 2, true);
                self.pos += 2;
                self.skip_spaces();
            }
            Some(&c) if c.is_ascii_punctuation() => {
                self.push_owned((c as char).to_string(), at, at + 2);
                self.pos += 2;
            }
            _ => {
                self.push_text(at, at + 1);
                self.pos += 1;
            }
        }
    }

    // This renderer displays formulas as source. Keep the markers and their contents
    // together so emphasis cannot consume a subscript or cross a formula boundary, while
    // never mistaking currency ranges (`$100-$200`, `$10/$20`, `$100 and **$200**-$300`)
    // for inline math.
    fn literal_math(&mut self) {
        let at = self.pos;
        let b = self.b;
        let width = b[at..].iter().take_while(|&&c| c == b'$').count();
        let mut end = at + width;
        if width <= 2
            && b.get(end)
                .is_some_and(|c| !c.is_ascii_whitespace() || width == 2)
        {
            let dollars = self
                .dollars
                .get_or_insert_with(|| RunsByLength::build(b, b'$'));
            if let Some(close) = dollars.closer(width, end)
                && (width == 2 || is_currency_safe_inline_dollar(self.t, end, close))
            {
                end = close + width;
            }
        }
        self.push_text(at, end);
        self.pos = end;
    }

    // Raw HTML is displayed literally. Stop on another '<' so a run of invalid
    // tags cannot rescan a suffix. Angle autolinks have already had first refusal.
    fn raw_tag_end(&self) -> Option<usize> {
        let start = self.pos + 1;
        let b = self.b;
        let first = *b.get(start)?;
        if !first.is_ascii_alphabetic() && !matches!(first, b'/' | b'!' | b'?') {
            return None;
        }
        let mut quote = None;
        for (offset, &byte) in b[start..].iter().enumerate() {
            match byte {
                b'<' => return None,
                b'\'' | b'"' if quote == Some(byte) => quote = None,
                b'\'' | b'"' if quote.is_none() => quote = Some(byte),
                b'>' if quote.is_none() => {
                    let end = start + offset + 1;
                    // A complete HTML block occupies the paragraph. Do not treat an
                    // inline tag preceding ordinary Markdown as the whole block.
                    if self.pos == 0 {
                        let name = self.t[start..end].split([' ', '\t', '\n', '>']).next()?;
                        if !name.is_empty()
                            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                            && self.t.trim_end().ends_with(&format!("</{name}>"))
                        {
                            return Some(b.len());
                        }
                    }
                    return Some(end);
                }
                _ => {}
            }
        }
        None
    }

    fn code_span(&mut self) {
        let at = self.pos;
        let n = self.b[at..].iter().take_while(|&&c| c == BACKTICK).count();
        let b = self.b;
        let ticks = self
            .ticks
            .get_or_insert_with(|| RunsByLength::build(b, BACKTICK));
        match ticks.closer(n, at + n) {
            Some(close) => {
                let raw = self.t[at + n..close].replace('\n', " ");
                let strip = raw.len() >= 2
                    && raw.starts_with(' ')
                    && raw.ends_with(' ')
                    && raw.bytes().any(|c| c != b' ');
                let code = if strip {
                    raw[1..raw.len() - 1].to_string()
                } else {
                    raw
                };
                self.push_node(Nk::Code, code, at, close + n, true);
                self.pos = close + n;
            }
            None => {
                self.push_text(at, at + n);
                self.pos = at + n;
            }
        }
    }

    fn char_before(&self, i: usize) -> char {
        self.t[..i].chars().next_back().unwrap_or('\n')
    }

    fn char_at(&self, i: usize) -> char {
        self.t[i..].chars().next().unwrap_or('\n')
    }

    fn delim_run(&mut self, ch: u8) {
        let at = self.pos;
        let n = self.b[at..].iter().take_while(|&&c| c == ch).count();
        self.push_delim(ch, at, n);
    }

    fn tilde(&mut self) {
        let at = self.pos;
        let n = self.b[at..].iter().take_while(|&&c| c == b'~').count();
        if n == 2 {
            self.push_delim(b'~', at, n);
        } else {
            self.push_text(at, at + n);
            self.pos = at + n;
        }
    }

    fn push_delim(&mut self, ch: u8, at: usize, n: usize) {
        let (before, after) = (self.char_before(at), self.char_at(at + n));
        let (left, right) = flanking(before, after);
        let (can_open, can_close) = if ch == b'_' {
            (
                // Relax intraword underscores for CJK+punctuation boundaries, and for double+
                // CJK-flanked `__` bold runs while keeping single intraword `_` (e.g.
                // `snake_case_name`, `한국어_일반_단어`) literal.
                left && (!right
                    || is_unicode_punct(before)
                    || (is_cjk(before) && (is_unicode_punct(after) || (n >= 2 && is_cjk(after))))),
                right && (!left || is_unicode_punct(after) || is_cjk(after)),
            )
        } else {
            (left, right)
        };
        let node = self.push_node(Nk::Text, self.t[at..at + n].to_string(), at, at + n, true);
        self.pos = at + n;
        if can_open || can_close {
            let id = self.delims.len();
            self.delims.push(Delim {
                ch,
                node,
                count: n,
                orig: n,
                can_open,
                can_close,
                prev: self.last,
                next: None,
            });
            match self.last {
                Some(l) => self.delims[l].next = Some(id),
                None => self.head = Some(id),
            }
            self.last = Some(id);
        }
    }

    fn remove_delim(&mut self, d: usize) {
        let (prev, next) = (self.delims[d].prev, self.delims[d].next);
        match prev {
            Some(p) => self.delims[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.delims[n].prev = prev,
            None => self.last = prev,
        }
    }

    fn process_emphasis(&mut self, bottom: Option<usize>) {
        // openers_bottom[char][can_open][orig % 6] (tracks both mod-3 and parity for even-pair runs)
        let mut openers_bottom = [[[bottom; 6]; 2]; 3];
        let mut closer = match bottom {
            Some(b) => self.delims[b].next,
            None => self.head,
        };
        while let Some(c) = closer {
            let cd = &self.delims[c];
            if !cd.can_close {
                closer = cd.next;
                continue;
            }
            let kind = match cd.ch {
                b'*' => 0,
                b'_' => 1,
                _ => 2,
            };
            let slot = (kind, usize::from(cd.can_open), cd.orig % 6);
            let floor = openers_bottom[slot.0][slot.1][slot.2];
            let mut opener = cd.prev;
            let mut found = None;
            while let Some(o) = opener {
                if Some(o) == bottom || Some(o) == floor {
                    break;
                }
                let od = &self.delims[o];
                let cd = &self.delims[c];
                let both_even = od.orig.is_multiple_of(2) && cd.orig.is_multiple_of(2);
                let odd = kind != 2
                    && (cd.can_open || od.can_close)
                    && !cd.orig.is_multiple_of(3)
                    && !both_even
                    && (od.orig + cd.orig).is_multiple_of(3);
                if od.ch == cd.ch && od.can_open && !odd {
                    found = Some(o);
                    break;
                }
                opener = od.prev;
            }
            match found {
                Some(o) => {
                    let used =
                        if kind == 2 || (self.delims[c].count >= 2 && self.delims[o].count >= 2) {
                            2
                        } else {
                            1
                        };
                    self.delims[o].count -= used;
                    self.delims[c].count -= used;
                    let (on, cn) = (self.delims[o].node, self.delims[c].node);
                    let open_node = &mut self.nodes[on];
                    open_node.text.truncate(open_node.text.len() - used);
                    open_node.c_end -= used;
                    let close_node = &mut self.nodes[cn];
                    close_node.text.drain(..used);
                    close_node.c_start += used;
                    let bit = if kind == 2 {
                        STYLE_STRIKETHROUGH
                    } else if used == 2 {
                        STYLE_STRONG
                    } else {
                        STYLE_EMPHASIS
                    };
                    self.styles.push((on + 1, cn, bit));
                    // Delimiters between opener and closer can no longer match.
                    self.delims[o].next = Some(c);
                    self.delims[c].prev = Some(o);
                    if self.delims[o].count == 0 {
                        self.nodes[on].kind = Nk::Removed;
                        self.remove_delim(o);
                    }
                    if self.delims[c].count == 0 {
                        self.nodes[cn].kind = Nk::Removed;
                        let next = self.delims[c].next;
                        self.remove_delim(c);
                        closer = next;
                    }
                }
                None => {
                    let cd = &self.delims[c];
                    closer = cd.next;
                    openers_bottom[slot.0][slot.1][slot.2] = cd.prev;
                    if !cd.can_open {
                        self.remove_delim(c);
                    }
                }
            }
        }
        while self.last.is_some() && self.last != bottom {
            let l = self.last.unwrap_or_default();
            self.remove_delim(l);
        }
    }

    fn close_bracket(&mut self) {
        let at = self.pos;
        let Some(top) = self.brackets.last() else {
            self.push_text(at, at + 1);
            self.pos += 1;
            return;
        };
        let active = top.image || self.brackets.len() > self.watermark;
        let tail = if active { self.link_tail(at + 1) } else { None };
        let Some((dest, title, end)) = tail else {
            self.pop_bracket();
            self.push_text(at, at + 1);
            self.pos += 1;
            return;
        };
        let Some(opener) = self.pop_bracket() else {
            return;
        };
        self.nodes[opener.node].kind = Nk::Removed;
        let close = self.push_node(Nk::Removed, String::new(), at, end, true);
        let link = self.links.len();
        self.links.push(LinkDraft {
            kind: if opener.image {
                LinkKind::Image
            } else {
                LinkKind::Inline
            },
            href: decode_text(&self.t[dest.0..dest.1]),
            title: title.map(|(s, e)| decode_text(&self.t[s..e])),
            c_start: opener.c_start,
            c_end: end,
        });
        let range = (opener.node + 1, close, link);
        if opener.image {
            self.image_ranges.push(range);
        } else {
            self.link_ranges.push(range);
        }
        self.process_emphasis(opener.prev_delim);
        if !opener.image {
            // Links cannot contain links: every "[" still open becomes plain text.
            self.watermark = self.brackets.len();
        }
        self.pos = end;
    }

    fn spnl(&self, mut i: usize) -> usize {
        while matches!(self.b.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        if self.b.get(i) == Some(&b'\n') {
            i += 1;
            while matches!(self.b.get(i), Some(b' ' | b'\t')) {
                i += 1;
            }
        }
        i
    }

    /// `(dest "title")` at `p`: destination range, title range, end.
    fn link_tail(&mut self, p: usize) -> Option<LinkTail> {
        let b = self.b;
        if b.get(p) != Some(&b'(') {
            return None;
        }
        let mut i = self.spnl(p + 1);
        let dest;
        if b.get(i) == Some(&b'<') {
            let j = self
                .angle
                .find(b, i + 1, |c| matches!(c, b'<' | b'>' | b'\n'));
            if b.get(j) != Some(&b'>') {
                return None;
            }
            dest = (i + 1, j);
            i = j + 1;
        } else {
            let s = i;
            let mut depth = 0usize;
            while i < b.len() {
                let c = b[i];
                if c == b'\\' && b.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) {
                    i += 2;
                    continue;
                }
                if c == b'(' {
                    depth += 1;
                    if depth > MAX_DESTINATION_PARENS {
                        return None;
                    }
                } else if c == b')' {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                } else if c <= b' ' || c == 0x7f {
                    break;
                }
                i += 1;
            }
            if depth != 0 || (i == s && b.get(i) != Some(&b')')) {
                return None;
            }
            dest = (s, i);
        }
        let before = i;
        i = self.spnl(i);
        let mut title = None;
        if i > before {
            let quote = b.get(i).copied();
            let close = match quote {
                Some(b'"') => Some((self.dquote.find(b, i + 1, |c| c == b'"'), b'"')),
                Some(b'\'') => Some((self.squote.find(b, i + 1, |c| c == b'\''), b'\'')),
                Some(b'(') => Some((self.paren.find(b, i + 1, |c| c == b'(' || c == b')'), b')')),
                _ => None,
            };
            if let Some((j, want)) = close {
                if b.get(j) != Some(&want) {
                    return None;
                }
                title = Some((i + 1, j));
                i = self.spnl(j + 1);
            }
        }
        if b.get(i) == Some(&b')') {
            Some((dest, title, i + 1))
        } else {
            None
        }
    }

    fn entity(&mut self) {
        let at = self.pos;
        match parse_entity(self.b, at) {
            Some((decoded, end)) => {
                self.push_owned(decoded, at, end);
                self.pos = end;
            }
            None => {
                self.push_text(at, at + 1);
                self.pos += 1;
            }
        }
    }
}
