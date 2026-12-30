//! The `:mark` scanner: linear time, no regular expressions, and no allocation for text without a mark.
//!
//! ```text
//! mark       = ":mark[" label "]" [ [ " " ] attributes ]
//! attributes = "{" *( separator / name ( "=" / ":" ) value ) "}"      names: rank, tone
//! value      = 1 / 2 / 3, neutral / good / warn / danger, bare or in quotes
//! ```
//!
//! - `:mark[` after another `:` or after a backslash is text. After a letter it is a mark (Korean needs no space).
//! - The label is Markdown. Its brackets balance, a backslash escapes and brackets in inline code do not count.
//! - Nothing is a mark in fenced code, indented code or inline code.
//! - A mark stays in its block (paragraph, list item, heading, table cell). One that is never closed there is plain
//!   text: its opener is removed and nothing is painted.
//! - Marks do not nest. The outer one counts and the inner syntax is removed.
//! - Unknown names and values are ignored: the rank is 2 and the tone neutral. The last valid value counts.
//! - Braces that hold prose stay: more than one word without a value, or one next to other names. Such braces, and
//!   braces that never close, lose only a valid rank and tone they start with.
//! - A space before the braces is allowed when they set a rank or a tone and hold nothing else.

use std::borrow::Cow;
use std::ops::Range;

use super::{InlineMarkRank, InlineMarkTone};

pub mod feed;

const OPENER: &str = ":mark[";
/// Code spans with longer backtick runs are read as text.
const MAX_BACKTICKS: usize = 32;

/// A marked range of [InlineMarkedText::text].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineMarkSpan {
    pub start: usize,
    pub end: usize,
    pub utf16_start: usize,
    pub utf16_end: usize,
    pub rank: InlineMarkRank,
    pub tone: InlineMarkTone,
}

/// Markdown without mark syntax, and where the marks were. Spans are in order, never empty and never overlap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineMarkedText<'a> {
    pub text: Cow<'a, str>,
    pub marks: Vec<InlineMarkSpan>,
}

/// The marks of a complete message.
pub fn parse_inline_marks(text: &str) -> InlineMarkedText<'_> {
    marked(text, false)
}

/// The marks of a message that is still being written. The text of an open mark shows as it arrives and is painted once
/// the mark closes. An opener or attributes cut off at the end are held back, so no directive syntax shows.
pub fn parse_inline_marks_streaming(text: &str) -> InlineMarkedText<'_> {
    marked(text, true)
}

/// A complete message without mark syntax. The Markdown inside the marks stays.
pub fn strip_inline_marks(text: &str) -> Cow<'_, str> {
    match scan(text, false) {
        Some(found) => without(text, &found.cuts),
        None => Cow::Borrowed(text),
    }
}

/// [strip_inline_marks] for a message that is still being written.
pub fn strip_inline_marks_streaming(text: &str) -> Cow<'_, str> {
    match scan(text, true) {
        Some(found) => without(text, &found.cuts),
        None => Cow::Borrowed(text),
    }
}

/// How many bytes of a message that is still being written hold only complete marks. For a renderer that reads the
/// directive syntax itself: what comes after is an unfinished mark.
pub fn inline_mark_safe_prefix_len(text: &str) -> usize {
    scan(text, true)
        .and_then(|found| found.unfinished)
        .unwrap_or(text.len())
}

fn marked(text: &str, streaming: bool) -> InlineMarkedText<'_> {
    let Some(mut found) = scan(text, streaming) else {
        return InlineMarkedText {
            text: Cow::Borrowed(text),
            marks: Vec::new(),
        };
    };
    let text = without(text, &found.cuts);
    let (mut at, mut units) = (0, 0);
    let mut utf16 = |to: usize| {
        units += text[at..to].encode_utf16().count();
        at = to;
        units
    };
    for mark in &mut found.marks {
        mark.utf16_start = utf16(mark.start);
        mark.utf16_end = utf16(mark.end);
    }
    InlineMarkedText {
        text,
        marks: found.marks,
    }
}

fn without<'a>(text: &'a str, cuts: &[Range<usize>]) -> Cow<'a, str> {
    if cuts.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for cut in cuts {
        out.push_str(&text[at..cut.start]);
        at = cut.end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// None when the text cannot hold a mark.
fn scan(text: &str, streaming: bool) -> Option<Scanner<'_>> {
    let cut_off = (1..OPENER.len()).find(|&n| streaming && text.ends_with(&OPENER[..n]));
    let last_opener = match cut_off {
        Some(length) => text.len() - length,
        None => text.rfind(OPENER)?,
    };
    let mut scanner = Scanner::new(text, streaming);
    scanner.blocks(last_opener);
    Some(scanner)
}

struct Scanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    streaming: bool,
    /// Source ranges of mark syntax, in order.
    cuts: Vec<Range<usize>>,
    /// Bytes in the cuts so far.
    removed: usize,
    marks: Vec<InlineMarkSpan>,
    /// Where the outermost mark starts that the end of the text cuts off.
    unfinished: Option<usize>,
    /// Only for a feed. The fields below stay empty without it.
    feed: Option<feed::FeedMode>,
    /// Where the part of a streamed text starts that waits for the rest, and what its cut attributes set so far.
    held: Option<(usize, Option<(InlineMarkRank, InlineMarkTone)>)>,
    /// Backslashes the marks need.
    escapes: Vec<usize>,
    /// Where each closed mark opens and closes in the source, inner ones too.
    pairs: Vec<(usize, usize, (InlineMarkRank, InlineMarkTone))>,
}

/// A mark that is not closed yet.
struct Open {
    source: usize,
    /// Where its text starts in the output.
    start: usize,
    /// Brackets of the label that are open.
    brackets: usize,
    /// A "\\[" in the label that no "\\]" has followed yet.
    escaped_bracket: Option<usize>,
}

#[derive(Clone, Copy, Default)]
struct Attributes {
    end: usize,
    rank: InlineMarkRank,
    tone: InlineMarkTone,
    /// They set a rank or a tone, or try to.
    recognized: bool,
    /// The end of a streamed text cuts them off.
    cut_off: bool,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str, streaming: bool) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            streaming,
            cuts: Vec::new(),
            removed: 0,
            marks: Vec::new(),
            unfinished: None,
            feed: None,
            held: None,
            escapes: Vec::new(),
            pairs: Vec::new(),
        }
    }

    /// Splits the text into the blocks a mark cannot leave, and skips code.
    fn blocks(&mut self, last_opener: usize) {
        let mut at = 0;
        let mut block: Option<usize> = None;
        let mut fence: Option<Line> = None;
        // The column a line of the innermost list item starts at, 0 outside lists.
        let mut column = 0;
        while at < self.bytes.len() && (block.is_some() || at <= last_opener) {
            let end = self.text[at..]
                .find('\n')
                .map_or(self.bytes.len(), |n| at + n + 1);
            let mut line = Line::read(&self.bytes[at..end]);
            let start = std::mem::replace(&mut at, end);
            if let Some(open) = &fence {
                if line.quotes >= open.quotes {
                    if line.closes(open) {
                        fence = None;
                    }
                    continue;
                }
                fence = None;
            }
            if line.kind != LineKind::Blank && !line.item && line.indent >= column + 4 {
                if block.is_none() {
                    // Without a paragraph to continue this is indented code.
                    continue;
                }
                line.kind = LineKind::Text;
            }
            let continues = block.is_some() && line.kind == LineKind::Text;
            if line.kind != LineKind::Blank && !line.item && !continues {
                column = column.min(line.indent);
            }
            if line.item {
                column = line.indent;
            }
            if line.item || line.kind != LineKind::Text {
                self.block(block.take(), start, false);
            }
            match line.kind {
                LineKind::Text => {
                    block.get_or_insert(start);
                }
                LineKind::Heading => self.block(Some(start), end, false),
                LineKind::TableRow => self.block(Some(start), end, true),
                LineKind::Fence { .. } => fence = Some(line),
                LineKind::Blank | LineKind::Rule => {}
            }
        }
        self.block(block, self.bytes.len(), false);
    }

    /// Reads the marks of one block.
    fn block(&mut self, start: Option<usize>, end: usize, table_row: bool) {
        let Some(start) = start else { return };
        let at_text_end = self.streaming && end == self.bytes.len();
        let feed::FeedMode { parsed, excerpt } = self.feed.unwrap_or_default();
        let block = &self.text[start..end];
        let may_hold = |text: &str| {
            text.contains(OPENER) || self.feed.is_some() && text.contains(feed::KEPT_ESCAPE)
        };
        if !at_text_end && !excerpt && !may_hold(block) {
            return;
        }
        let mut open: Vec<Open> = Vec::new();
        let mut last_runs: Option<[usize; MAX_BACKTICKS + 1]> = None;
        // Backticks came that later text may close, so what follows may turn out to be code.
        let mut maybe_code = false;
        let mut i = start;
        while i < end {
            match self.bytes[i] {
                b'\\' if !parsed && i + 1 < end && self.bytes[i + 1].is_ascii_punctuation() => {
                    if self.feed.is_some() {
                        self.note_escape(i, end, open.last_mut());
                    }
                    i += 2;
                }
                b'\x01' if self.feed.is_some() => {
                    self.cut(i..i + 1);
                    let guards = |b: &u8| matches!(b, b':' | b'[' | b']' | b'{');
                    i += 1 + usize::from(self.bytes[i + 1..end].first().is_some_and(guards));
                }
                b'`' if !parsed => {
                    let ticks = run_length(&self.bytes[i..end]);
                    let last =
                        last_runs.get_or_insert_with(|| last_backtick_runs(self.bytes, i, end));
                    if last.get(ticks).is_some_and(|&run| run > i) {
                        i = after_backtick_run(self.bytes, i + ticks, end, ticks);
                    } else {
                        maybe_code |= at_text_end && !excerpt;
                        i += ticks;
                    }
                }
                b':' if i == 0 || self.bytes[i - 1] != b':' => {
                    let rest = &self.bytes[i..end];
                    let opens = rest.starts_with(OPENER.as_bytes());
                    // A colon in front of the "…" of an excerpt is one of the message.
                    let is_cut_off = at_text_end
                        && OPENER.as_bytes().starts_with(rest)
                        && (!excerpt || rest.len() > 1);
                    if (opens && maybe_code) || is_cut_off {
                        self.hold(i, end);
                        i = end;
                    } else if opens {
                        self.open(&mut open, i);
                        i += OPENER.len();
                    } else {
                        i += 1;
                    }
                }
                b'[' => {
                    if let Some(mark) = open.last_mut() {
                        mark.brackets += 1;
                    }
                    i += 1;
                }
                b']' if maybe_code && !open.is_empty() => {
                    self.hold(i, end);
                    i = end;
                }
                b']' if !open.is_empty() || excerpt => i = self.close_bracket(&mut open, i, end),
                b'|' if table_row => {
                    open.clear();
                    i += 1;
                }
                _ => i += 1,
            }
        }
        if at_text_end && let Some(mark) = open.first() {
            // An opener cut off inside this mark starts later.
            self.unfinished = Some(mark.source);
        }
    }

    /// Holds back the rest of a streamed text: what it means depends on what comes next.
    fn hold(&mut self, at: usize, end: usize) {
        self.unfinished.get_or_insert(at);
        self.held = Some((at, None));
        self.cut(at..end);
    }

    fn cut(&mut self, range: Range<usize>) {
        self.removed += range.len();
        self.cuts.push(range);
    }

    fn open(&mut self, open: &mut Vec<Open>, at: usize) {
        self.cut(at..at + OPENER.len());
        open.push(Open {
            source: at,
            start: at + OPENER.len() - self.removed,
            brackets: 0,
            escaped_bracket: None,
        });
    }

    /// The `]` at `at` inside a mark: where to go on.
    fn close_bracket(&mut self, open: &mut Vec<Open>, at: usize, end: usize) -> usize {
        let attributes = self.attributes(at + 1, end);
        let Some(mark) = open.last_mut() else {
            // The end of a mark whose start the excerpt has lost.
            if attributes.recognized || (attributes.cut_off && end - at > 2) {
                self.cut(at..attributes.end);
                return attributes.end;
            }
            return at + 1;
        };
        // `]{rank=1}` ends the mark even when the label left a bracket open.
        if mark.brackets > 0 && !attributes.recognized {
            if attributes.cut_off {
                self.hold(at, end);
                return end;
            }
            mark.brackets -= 1;
            return at + 1;
        }
        let span = InlineMarkSpan {
            start: mark.start,
            end: at - self.removed,
            utf16_start: 0,
            utf16_end: 0,
            rank: attributes.rank,
            tone: attributes.tone,
        };
        while self
            .marks
            .pop_if(|inner| inner.start >= span.start)
            .is_some()
        {}
        if span.start < span.end {
            self.marks.push(span);
        }
        if attributes.cut_off {
            self.unfinished = open.first().map(|mark| mark.source);
            self.held = Some((at, Some((attributes.rank, attributes.tone))));
        }
        if let Some(mark) = open.pop()
            && self.feed.is_some()
        {
            self.escapes.extend(mark.escaped_bracket);
            let look = (attributes.rank, attributes.tone);
            self.pairs.push((mark.source, at, look));
        }
        self.cut(at..attributes.end);
        attributes.end
    }

    /// The attributes right after a label, up to `end`.
    fn attributes(&self, at: usize, end: usize) -> Attributes {
        let bytes = &self.bytes[..end];
        let streaming = self.streaming && end == self.bytes.len();
        let nothing = Attributes {
            end: at,
            ..Attributes::default()
        };
        let cut_off = Attributes {
            end,
            cut_off: true,
            ..Attributes::default()
        };
        let spaced = bytes.get(at) == Some(&b' ');
        let brace = at + usize::from(spaced);
        match bytes.get(brace) {
            Some(b'{') => {}
            None if streaming => return cut_off,
            _ => return nothing,
        }
        let is_separator = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b',');
        let is_blank = |b: u8| b == 0 && self.feed.is_some();
        let ends_word =
            |b: u8| is_separator(b) || is_blank(b) || matches!(b, b'{' | b'}' | b'[' | b']');
        let until = |from: usize, stop: &dyn Fn(u8) -> bool| {
            bytes[from..]
                .iter()
                .position(|&b| stop(b))
                .map_or(end, |n| from + n)
        };
        // All of the braces, and the valid rank and tone they start with.
        let (mut all, mut lead) = (nothing, nothing);
        let (mut names, mut words) = (0, 0);
        let mut i = brace + 1;
        let closed = loop {
            i = until(i, &|b| !is_separator(b));
            match bytes.get(i) {
                Some(b'}') => break true,
                None | Some(b'{' | b'[' | b']') => break false,
                Some(&b) if is_blank(b) => break false,
                Some(b'=' | b':') => {
                    i += 1;
                    continue;
                }
                Some(_) => {}
            }
            let name = i..until(i, &|b| ends_word(b) || matches!(b, b'=' | b':'));
            i = until(name.end, &|b| b != b' ');
            let name = &self.text[name];
            if !matches!(bytes.get(i), Some(b'=' | b':')) {
                // `.class` and `#id` are attributes too.
                words += usize::from(!name.starts_with(['.', '#']));
                // A word at the very end may still turn into a name.
                if words > 1 && i < end {
                    break false;
                }
                continue;
            }
            names += 1;
            i = until(i + 1, &|b| b != b' ');
            let mut value = i..until(i, &ends_word);
            i = value.end;
            if let Some(&quote @ (b'"' | b'\'')) = bytes.get(value.start) {
                value.start += 1;
                let close = until(value.start, &|b| {
                    b == quote || is_blank(b) || matches!(b, b'{' | b'}' | b'\n')
                });
                if bytes.get(close) == Some(&quote) {
                    value.end = close;
                    i = close + 1;
                }
            }
            let value = self.text[value.start..value.end.max(value.start)].trim();
            let valid = if name.eq_ignore_ascii_case("rank") {
                let rank = InlineMarkRank::from_attribute(value);
                all.rank = rank.unwrap_or(all.rank);
                rank.is_some()
            } else if name.eq_ignore_ascii_case("tone") {
                let tone = InlineMarkTone::from_attribute(value);
                all.tone = tone.unwrap_or(all.tone);
                tone.is_some()
            } else {
                continue;
            };
            all.recognized = true;
            if valid && words == 0 {
                lead = Attributes { end: i, ..all };
            }
        };
        if closed {
            let only_attributes = words == 0 || names == 0 || lead.recognized;
            let taken = if spaced {
                all.recognized && words == 0
            } else {
                only_attributes
            };
            if taken {
                return Attributes { end: i + 1, ..all };
            }
        } else if streaming && i == end {
            let start = self.text[brace + 1..end].trim_start();
            let may_name = |name: &str| name.starts_with(start) || start.starts_with(name);
            if !spaced || may_name("rank") || may_name("tone") {
                return Attributes {
                    rank: all.rank,
                    tone: all.tone,
                    recognized: all.recognized,
                    ..cut_off
                };
            }
        }
        if spaced { nothing } else { lead }
    }
}

fn run_length(bytes: &[u8]) -> usize {
    let first = bytes.first();
    bytes.iter().take_while(|b| Some(*b) == first).count()
}

/// Where the last run of each number of backticks starts, so that a run nothing closes costs no search.
fn last_backtick_runs(bytes: &[u8], from: usize, end: usize) -> [usize; MAX_BACKTICKS + 1] {
    let mut last = [0; MAX_BACKTICKS + 1];
    let mut i = from;
    while i < end {
        if bytes[i] == b'`' {
            let ticks = run_length(&bytes[i..end]);
            if let Some(run) = last.get_mut(ticks) {
                *run = i;
            }
            i += ticks;
        } else {
            i += 1;
        }
    }
    last
}

fn after_backtick_run(bytes: &[u8], from: usize, end: usize, ticks: usize) -> usize {
    let mut i = from;
    while i < end {
        if bytes[i] == b'`' {
            let run = run_length(&bytes[i..end]);
            i += run;
            if run == ticks {
                return i;
            }
        } else {
            i += 1;
        }
    }
    end
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Blank,
    Text,
    Heading,
    TableRow,
    /// A thematic break or the underline of a heading.
    Rule,
    Fence {
        mark: u8,
        length: usize,
        /// Nothing after the fence, so it can close one.
        bare: bool,
    },
}

/// What a line is, as far as marks need to know.
#[derive(Debug, Clone, Copy)]
struct Line {
    /// Block quote markers in front.
    quotes: usize,
    /// Columns in front of the content, after the quote markers.
    indent: usize,
    /// It starts a list item.
    item: bool,
    kind: LineKind,
}

impl Line {
    fn read(line: &[u8]) -> Self {
        let mut rest = line.trim_ascii_end();
        let rule = rule_length(rest);
        let mut found = Self {
            quotes: 0,
            indent: 0,
            item: false,
            kind: LineKind::Blank,
        };
        loop {
            while let [space @ (b' ' | b'\t'), after @ ..] = rest {
                found.indent += if *space == b'\t' { 4 } else { 1 };
                rest = after;
            }
            if let [b'>', after @ ..] = rest
                && (found.indent < 4 || found.item)
            {
                found.quotes += 1;
                found.indent = 0;
                rest = after.strip_prefix(b" ").unwrap_or(after);
                continue;
            }
            if rest.len() <= rule && has_three_marks(rest) {
                found.kind = LineKind::Rule;
                return found;
            }
            let Some(marker) = list_marker(rest) else {
                break;
            };
            found.item = true;
            found.indent += marker;
            rest = &rest[marker..];
        }
        found.kind = match rest {
            [] => LineKind::Blank,
            [b'|', ..] => LineKind::TableRow,
            [b'#', ..] if is_heading(rest) => LineKind::Heading,
            [mark @ (b'`' | b'~'), ..] => {
                let length = run_length(rest);
                let info = &rest[length..];
                if length >= 3 && (*mark == b'~' || !info.contains(&b'`')) {
                    LineKind::Fence {
                        mark: *mark,
                        length,
                        bare: info.is_empty(),
                    }
                } else {
                    LineKind::Text
                }
            }
            _ => LineKind::Text,
        };
        found
    }

    fn closes(&self, open: &Self) -> bool {
        let (
            LineKind::Fence { mark, length, bare },
            LineKind::Fence {
                mark: open_mark,
                length: open_length,
                ..
            },
        ) = (self.kind, open.kind)
        else {
            return false;
        };
        bare && !self.item
            && mark == open_mark
            && length >= open_length
            && self.quotes == open.quotes
            && self.indent <= open.indent + 3
    }
}

fn is_heading(line: &[u8]) -> bool {
    let level = run_length(line);
    level <= 6 && line.get(level).is_none_or(u8::is_ascii_whitespace)
}

/// How much of the end of the line is one rule character and blanks. Measured once per line: every list marker in front
/// asks again whether the rest is a rule.
fn rule_length(line: &[u8]) -> usize {
    let Some(&mark @ (b'-' | b'=' | b'*' | b'_')) = line.last() else {
        return 0;
    };
    let is_part = |b: &u8| *b == mark || matches!(b, b' ' | b'\t');
    line.iter().rev().take_while(|b| is_part(b)).count()
}

fn has_three_marks(rule: &[u8]) -> bool {
    let is_mark = |b: &&u8| !matches!(b, b' ' | b'\t');
    rule.iter().filter(is_mark).nth(2).is_some()
}

/// The length of the list marker in front, without the space after it.
fn list_marker(line: &[u8]) -> Option<usize> {
    let length = match line.first()? {
        b'-' | b'*' | b'+' => 1,
        b'0'..=b'9' => {
            let digits = line.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits > 9 || !matches!(line.get(digits), Some(b'.' | b')')) {
                return None;
            }
            digits + 1
        }
        _ => return None,
    };
    line.get(length)
        .is_none_or(u8::is_ascii_whitespace)
        .then_some(length)
}
