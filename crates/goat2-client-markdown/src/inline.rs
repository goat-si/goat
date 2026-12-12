//! Inline parsing: the commonmark.js delimiter algorithm, emitted as flat styled runs.
//!
//! Linear time on any input:
//! - emphasis uses `openers_bottom` per (character, can open, run length % 3);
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
use crate::links::classify_link;
use crate::model::{
    InlineRun, Link, LinkKind, RichText, RunKind, STYLE_CODE, STYLE_EMPHASIS, STYLE_STRIKETHROUGH,
    STYLE_STRONG,
};
use crate::span::Utf16Index;
use std::collections::HashMap;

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

/// Maximal backtick runs by length, each with a forward-only cursor.
#[derive(Debug, Default)]
struct Ticks {
    by_len: HashMap<usize, (Vec<usize>, usize)>,
}

impl Ticks {
    fn build(b: &[u8]) -> Self {
        let mut by_len: HashMap<usize, (Vec<usize>, usize)> = HashMap::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == BACKTICK {
                let start = i;
                while i < b.len() && b[i] == BACKTICK {
                    i += 1;
                }
                by_len.entry(i - start).or_default().0.push(start);
            } else {
                i += 1;
            }
        }
        Self { by_len }
    }

    /// The first run of exactly `len` backticks starting at or after `from`.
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
        b'\n' | b'\\' | BACKTICK | b'*' | b'_' | b'~' | b'[' | b'!' | b']' | b'<' | b'&'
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
    ticks: Option<Ticks>,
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
                        self.push_text(self.pos, self.pos + 1);
                        self.pos += 1;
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
            let kept = last.text.trim_end_matches(' ').len();
            let trailing = last.text.len() - kept;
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

    fn code_span(&mut self) {
        let at = self.pos;
        let n = self.b[at..].iter().take_while(|&&c| c == BACKTICK).count();
        let b = self.b;
        let ticks = self.ticks.get_or_insert_with(|| Ticks::build(b));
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
                left && (!right || is_unicode_punct(before)),
                right && (!left || is_unicode_punct(after)),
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
        // openers_bottom[char][can_open][orig % 3]
        let mut openers_bottom = [[[bottom; 3]; 2]; 3];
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
            let slot = (kind, usize::from(cd.can_open), cd.orig % 3);
            let floor = openers_bottom[slot.0][slot.1][slot.2];
            let mut opener = cd.prev;
            let mut found = None;
            while let Some(o) = opener {
                if Some(o) == bottom || Some(o) == floor {
                    break;
                }
                let od = &self.delims[o];
                let cd = &self.delims[c];
                let odd = kind != 2
                    && (cd.can_open || od.can_close)
                    && !cd.orig.is_multiple_of(3)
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
        let opener = self.pop_bracket().expect("bracket");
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
    #[allow(clippy::type_complexity)]
    fn link_tail(&mut self, p: usize) -> Option<((usize, usize), Option<(usize, usize)>, usize)> {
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

    fn push_autolink(&mut self, display: String, href: String, start: usize, end: usize) {
        let link = self.links.len();
        self.links.push(LinkDraft {
            kind: LinkKind::Autolink,
            href,
            title: None,
            c_start: start,
            c_end: end,
        });
        let node = self.push_node(Nk::Text, display, start, end, true);
        self.nodes[node].link = Some(link);
        self.pos = end;
    }

    /// `<scheme:...>` or `<user@host>`.
    fn angle_autolink(&mut self) -> bool {
        let b = self.b;
        let at = self.pos;
        let mut i = at + 1;
        while i < b.len() && !matches!(b[i], b'<' | b'>') && b[i] > b' ' && b[i] != 0x7f {
            i += 1;
        }
        if b.get(i) != Some(&b'>') {
            return false;
        }
        let inner = &self.t[at + 1..i];
        let href = if is_uri_autolink(inner) {
            inner.to_string()
        } else if is_email(inner) {
            format!("mailto:{inner}")
        } else {
            return false;
        };
        self.push_autolink(inner.to_string(), href, at, i + 1);
        true
    }

    /// GFM extended autolinks and bare `goat-thread://v1/<id>`.
    fn extended_autolink(&mut self) -> bool {
        let at = self.pos;
        let rest = &self.b[at..];
        let starts =
            |p: &str| rest.len() >= p.len() && rest[..p.len()].eq_ignore_ascii_case(p.as_bytes());
        if starts("goat-thread://v1/") {
            let id_start = at + "goat-thread://v1/".len();
            let mut end = id_start;
            while end < self.b.len()
                && !self.b[end].is_ascii_whitespace()
                && !matches!(self.b[end], b'(' | b')' | b'<' | b'>' | b'[' | b']')
            {
                end += 1;
            }
            while end > id_start
                && matches!(
                    self.b[end - 1],
                    b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'"'
                )
            {
                end -= 1;
            }
            while !self.t.is_char_boundary(end) {
                end += 1;
            }
            if end == id_start {
                return false;
            }
            let text = self.t[at..end].to_string();
            self.push_autolink(text.clone(), text, at, end);
            return true;
        }
        let (www, domain_start) = if starts("https://") {
            (false, at + 8)
        } else if starts("http://") {
            (false, at + 7)
        } else if starts("www.") {
            (true, at)
        } else {
            return false;
        };
        // Valid domain: segments of [A-Za-z0-9_-] separated by "."; no "_" in the last two segments.
        let b = self.b;
        let mut d = domain_start;
        while d < b.len() && (b[d].is_ascii_alphanumeric() || matches!(b[d], b'-' | b'_' | b'.')) {
            d += 1;
        }
        let domain = &self.t[domain_start..d];
        let segments: Vec<&str> = domain.trim_end_matches('.').split('.').collect();
        if domain.is_empty()
            || segments.iter().any(|s| s.is_empty())
            || segments.iter().rev().take(2).any(|s| s.contains('_'))
        {
            return false;
        }
        if www && segments.len() < 2 {
            return false;
        }
        let mut end = d;
        while end < b.len() && !b[end].is_ascii_whitespace() && b[end] != b'<' {
            end += 1;
        }
        while !self.t.is_char_boundary(end) {
            end += 1;
        }
        let mut opens = self.t[at..end].bytes().filter(|&c| c == b'(').count();
        let mut closes = self.t[at..end].bytes().filter(|&c| c == b')').count();
        while let Some(last) = self.t[..end].chars().next_back() {
            if end <= domain_start {
                break;
            }
            if matches!(
                last,
                '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | '\'' | '"'
            ) {
                end -= 1;
            } else if last == ')' && closes > opens {
                end -= 1;
                closes -= 1;
            } else if last == ';' {
                let before = &self.t[at..end - 1];
                let amp = before.rfind('&');
                match amp {
                    Some(a)
                        if a + 1 < before.len()
                            && before[a + 1..].bytes().all(|c| c.is_ascii_alphanumeric()) =>
                    {
                        let cut = &self.t[at + a..end];
                        opens -= cut.bytes().filter(|&c| c == b'(').count();
                        closes -= cut.bytes().filter(|&c| c == b')').count();
                        end = at + a;
                    }
                    _ => break,
                }
            } else {
                break;
            }
        }
        if end <= domain_start {
            return false;
        }
        let text = self.t[at..end].to_string();
        let href = if www {
            format!("http://{text}")
        } else {
            text.clone()
        };
        self.push_autolink(text, href, at, end);
        true
    }

    fn emit(self, content: &Content, utf16: &Utf16Index) -> RichText {
        let n = self.nodes.len();
        let mut diff = vec![[0i32; 3]; n + 1];
        for &(from, to, bit) in &self.styles {
            let k = match bit {
                STYLE_STRONG => 0,
                STYLE_EMPHASIS => 1,
                _ => 2,
            };
            if from < to {
                diff[from][k] += 1;
                diff[to][k] -= 1;
            }
        }
        let mut link_of: Vec<Option<usize>> = self.nodes.iter().map(|n| n.link).collect();
        for &(from, to, link) in &self.link_ranges {
            for slot in &mut link_of[from..to] {
                *slot = Some(link);
            }
        }
        // Outermost image per node; an image's run is emitted at its close node.
        let mut image_of: Vec<Option<usize>> = vec![None; n];
        let mut image_at_close: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut images = self.image_ranges.clone();
        images.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut covered_to = 0;
        for &(from, to, link) in &images {
            if from >= covered_to {
                for slot in &mut image_of[from..to] {
                    *slot = Some(link);
                }
                image_at_close.insert(to, (from, link));
                covered_to = to + 1;
            }
        }
        let mut close_of_link: HashMap<usize, usize> = HashMap::new();
        for &(_, to, link) in &self.link_ranges {
            close_of_link.insert(to, link);
        }

        let mut out = RichText::default();
        let mut remap: Vec<Option<u32>> = vec![None; self.links.len()];
        let mut link_display: Vec<Option<(u64, u64, u64, u64)>> = Vec::new();
        let mut utf16_len = 0u64;
        let mut style = [0i32; 3];
        let mut used_order: Vec<usize> = Vec::new();

        let source_span = |s: usize, e: usize| {
            utf16.span(
                content.map_start(s),
                content.map_end(e).max(content.map_start(s)),
            )
        };
        let index_of = |link: usize,
                        remap: &mut Vec<Option<u32>>,
                        used: &mut Vec<usize>,
                        disp: &mut Vec<Option<(u64, u64, u64, u64)>>|
         -> u32 {
            *remap[link].get_or_insert_with(|| {
                used.push(link);
                disp.push(None);
                (used.len() - 1) as u32
            })
        };

        for i in 0..=n {
            if i < n {
                for (k, s) in style.iter_mut().enumerate() {
                    *s += diff[i][k];
                }
            }
            let bits = (if style[0] > 0 { STYLE_STRONG } else { 0 })
                | (if style[1] > 0 { STYLE_EMPHASIS } else { 0 })
                | (if style[2] > 0 { STYLE_STRIKETHROUGH } else { 0 });
            let mut pieces: Vec<PendingRun> = Vec::new();
            if let Some(&(from, img)) = image_at_close.get(&i) {
                let alt: String = (from..i)
                    .filter(|&j| self.nodes[j].kind != Nk::Removed)
                    .map(|j| {
                        if matches!(self.nodes[j].kind, Nk::Soft | Nk::Hard) {
                            " "
                        } else {
                            self.nodes[j].text.as_str()
                        }
                    })
                    .collect();
                let draft = &self.links[img];
                let outer = if i < n { link_of[i] } else { None };
                pieces.push((
                    RunKind::Image,
                    bits,
                    outer,
                    Some(img),
                    alt,
                    draft.c_start,
                    draft.c_end,
                ));
            } else if i < n && image_of[i].is_none() {
                let node = &self.nodes[i];
                let kind = match node.kind {
                    Nk::Text => Some(RunKind::Text),
                    Nk::Code => Some(RunKind::Code),
                    Nk::Soft => Some(RunKind::SoftBreak),
                    Nk::Hard => Some(RunKind::HardBreak),
                    Nk::Removed => None,
                };
                if let Some(kind) = kind
                    && !node.text.is_empty()
                {
                    let b = if kind == RunKind::Code {
                        bits | STYLE_CODE
                    } else {
                        bits
                    };
                    pieces.push((
                        kind,
                        b,
                        link_of[i],
                        None,
                        node.text.clone(),
                        node.c_start,
                        node.c_end,
                    ));
                }
            }
            for (kind, bits, link, image, text, cs, ce) in pieces {
                let text = if text.contains('\0') {
                    text.replace('\0', "\u{FFFD}")
                } else {
                    text
                };
                let start_byte = out.text.len() as u64;
                let start_u16 = utf16_len;
                out.text.push_str(&text);
                utf16_len += text.encode_utf16().count() as u64;
                let display = crate::span::Span {
                    byte_start: start_byte,
                    byte_end: out.text.len() as u64,
                    utf16_start: start_u16,
                    utf16_end: utf16_len,
                };
                let source = source_span(cs, ce);
                let link_idx =
                    link.map(|l| index_of(l, &mut remap, &mut used_order, &mut link_display));
                let image_idx =
                    image.map(|l| index_of(l, &mut remap, &mut used_order, &mut link_display));
                for idx in [link_idx, image_idx].into_iter().flatten() {
                    let d = &mut link_display[idx as usize];
                    *d = Some(match *d {
                        Some((bs, _, us, _)) => (bs, display.byte_end, us, display.utf16_end),
                        None => (
                            display.byte_start,
                            display.byte_end,
                            display.utf16_start,
                            display.utf16_end,
                        ),
                    });
                }
                if let Some(prev) = out.runs.last_mut()
                    && kind == RunKind::Text
                    && prev.kind == RunKind::Text
                    && prev.style == bits
                    && prev.link == link_idx
                    && prev.image.is_none()
                    && image_idx.is_none()
                {
                    prev.display.byte_end = display.byte_end;
                    prev.display.utf16_end = display.utf16_end;
                    prev.source.byte_end = prev.source.byte_end.max(source.byte_end);
                    prev.source.utf16_end = prev.source.utf16_end.max(source.utf16_end);
                    continue;
                }
                out.runs.push(InlineRun {
                    kind,
                    style: bits,
                    link: link_idx,
                    image: image_idx,
                    display,
                    source,
                });
            }
            // A link whose text is empty still gets an entry, empty at its position.
            if let Some(&link) = close_of_link.get(&i)
                && image_of.get(i).copied().flatten().is_none()
            {
                let idx = index_of(link, &mut remap, &mut used_order, &mut link_display);
                let d = &mut link_display[idx as usize];
                if d.is_none() {
                    *d = Some((
                        out.text.len() as u64,
                        out.text.len() as u64,
                        utf16_len,
                        utf16_len,
                    ));
                }
            }
        }
        out.links = used_order
            .iter()
            .zip(link_display)
            .map(|(&l, d)| {
                let draft = &self.links[l];
                let (bs, be, us, ue) = d.unwrap_or_default();
                Link {
                    kind: draft.kind,
                    href: draft.href.clone(),
                    title: draft.title.clone(),
                    target: classify_link(&draft.href),
                    display: crate::span::Span {
                        byte_start: bs,
                        byte_end: be,
                        utf16_start: us,
                        utf16_end: ue,
                    },
                    source: source_span(draft.c_start, draft.c_end),
                }
            })
            .collect();
        out
    }
}

fn is_uri_autolink(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    let scheme = &s[..colon];
    (2..=32).contains(&scheme.len())
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
}

fn is_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.bytes().all(|c| {
            c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_{|}~-".contains(&c) || c == BACKTICK
        })
        && !domain.is_empty()
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}
