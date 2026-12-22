//! Reads inline Markdown for the passes that rewrite source text: where the Codex directives are, and where
//! code spans and raw HTML lie. Follows micromark, which the TypeScript originals use, so reference links,
//! raw HTML and link tails count here although the feed parser shows some of them as text.
//!
//! Linear like the feed parser: a failed search for a closer that is missing from the rest of the text is
//! remembered, labels are bounded, and each bracket is tried once. The exception is a run of directives with
//! unfinished `{.class` attributes, each of which is read to its end.

use super::autolink::{is_email, is_uri_autolink};
use super::classify::parse_entity;
use super::{BACKTICK, Content, MAX_DESTINATION_PARENS, RunsByLength};
use crate::block::{BlockParser, Dialect, Kind, RawNode};
use crate::codex_directives::syntax::{DirectiveTail, directive_tail, is_js_space};
use crate::entities::html_entity;
use crate::html::{InlineHtml, is_space};
use std::collections::HashSet;

/// Most characters a link reference label may have.
const MAX_LABEL: usize = 999;

/// The blocks of `src` in `dialect`, all closed.
pub(crate) fn parse_source(src: &str, dialect: Dialect) -> BlockParser {
    let mut parser = BlockParser::with_dialect(dialect);
    // A byte order mark is not text: it must not hide a fence on the first line.
    let mut start = if src.starts_with('\u{FEFF}') { 3 } else { 0 };
    while start < src.len() {
        let end = line_end(src, start);
        parser.feed(src, start, end, false);
        start = after_line(src, end);
    }
    parser.finalize_all();
    parser
}

/// The end of the line that contains `from`, without its line ending.
fn line_end(src: &str, from: usize) -> usize {
    src[from..]
        .find(['\n', '\r'])
        .map_or(src.len(), |at| from + at)
}

/// The start of the line after the one that ends at `end`.
fn after_line(src: &str, end: usize) -> usize {
    let rest = &src[end..];
    end + if rest.starts_with("\r\n") {
        2
    } else {
        usize::from(!rest.is_empty())
    }
}

/// The inline text of every paragraph and heading, without link reference definitions, and those definitions.
pub(crate) fn inline_texts(
    nodes: &[RawNode],
    src: &str,
    dialect: Dialect,
) -> (Vec<InlineText>, Definitions) {
    let mut definitions = Definitions::default();
    let texts = nodes
        .iter()
        .filter(|node| matches!(node.kind, Kind::Paragraph | Kind::Heading))
        .map(|node| inline_text(node, src, dialect, &mut definitions))
        .collect();
    (texts, definitions)
}

/// True for a paragraph of link reference definitions alone: an underline after it makes no heading.
pub(crate) fn is_only_definitions(paragraph: &RawNode, src: &str, dialect: Dialect) -> bool {
    let first = paragraph
        .lines
        .first()
        .map_or("", |seg| &src[seg.start..seg.end]);
    if !first.trim_start_matches([' ', '\t']).starts_with('[') {
        return false;
    }
    let text = inline_text(paragraph, src, dialect, &mut Definitions::default());
    text.start == text.content.text.len()
}

fn inline_text(
    node: &RawNode,
    src: &str,
    dialect: Dialect,
    definitions: &mut Definitions,
) -> InlineText {
    let mut content = Content::default();
    for (i, seg) in node.lines.iter().enumerate() {
        let mut from = seg.start;
        if i == 0 {
            let line = &src[seg.start..seg.end];
            from += line.len() - line.trim_start_matches([' ', '\t']).len();
        } else {
            // Line endings keep their source bytes: an attribute value may contain them.
            let end = node.lines[i - 1].end;
            content.push_src(src, end, after_line(src, end));
        }
        content.push_src(src, from, seg.end);
    }
    let atx = node.kind == Kind::Heading && !node.setext;
    let mut start = 0;
    while !atx && let Some((label, end)) = definition(&content.text, start, dialect == Dialect::Gfm)
    {
        definitions.0.insert(label);
        start = end;
    }
    InlineText { content, start }
}

pub(crate) struct InlineText {
    pub content: Content,
    /// Where the text starts, after any definitions.
    pub start: usize,
}

/// The labels of all link reference definitions, normalized.
#[derive(Debug, Default)]
pub(crate) struct Definitions(HashSet<String>);

impl Definitions {
    fn contain(&self, label: &str) -> bool {
        // Four bytes per character at most.
        !self.0.is_empty() && label.len() <= MAX_LABEL * 4 && self.0.contains(&normalized(label))
    }
}

/// How CommonMark compares labels: blanks collapsed, case folded.
fn normalized(label: &str) -> String {
    let words: Vec<&str> = label
        .split([' ', '\t', '\n', '\r'])
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ").to_lowercase().to_uppercase()
}

/// A Codex text directive. Offsets are bytes of the scanned text.
#[derive(Debug)]
pub(crate) struct TextDirective {
    pub name: &'static str,
    pub start: usize,
    pub tail: DirectiveTail,
    /// The label shows something other than whitespace.
    pub label_shows: bool,
    /// Inside the text of a link.
    pub in_link: bool,
}

#[derive(Debug, Default)]
pub(crate) struct InlineScan {
    pub directives: Vec<TextDirective>,
    /// Code spans that cross a line ending, and raw HTML.
    pub literal: Vec<(usize, usize)>,
    /// Something other than whitespace shows.
    shows: bool,
}

/// Scans `t[start..]`. `names`: the text directives to read.
pub(crate) fn scan(
    t: &str,
    start: usize,
    definitions: &Definitions,
    names: &[&'static str],
) -> InlineScan {
    let mut scanner = Scanner {
        t,
        b: t.as_bytes(),
        pos: start,
        start,
        definitions,
        names,
        brackets: Vec::new(),
        watermark: 0,
        after_escape: usize::MAX,
        shown: 0,
        ticks: None,
        html: InlineHtml::default(),
        no_paren: false,
        out: InlineScan::default(),
    };
    scanner.run();
    scanner.out.shows = scanner.shown + scanner.brackets.len() > 0;
    scanner.out
}

struct OpenBracket {
    image: bool,
    /// After the bracket.
    inner: usize,
    // The counts when it opened: what an image takes back, and what a link contains.
    directives: usize,
    literal: usize,
    shown: usize,
}

struct Scanner<'a> {
    t: &'a str,
    b: &'a [u8],
    pos: usize,
    start: usize,
    definitions: &'a Definitions,
    names: &'a [&'static str],
    brackets: Vec<OpenBracket>,
    /// Brackets below this index precede a link: they open none themselves.
    watermark: usize,
    /// The position after the last backslash escape.
    after_escape: usize,
    /// Characters that show and are not whitespace, counted loosely (a code span is one).
    shown: usize,
    ticks: Option<RunsByLength>,
    html: InlineHtml,
    /// No unescaped `)` is left for a link title.
    no_paren: bool,
    out: InlineScan,
}

impl Scanner<'_> {
    fn run(&mut self) {
        while let Some(&c) = self.b.get(self.pos) {
            match c {
                b'\\' => self.backslash(),
                BACKTICK => self.code_span(),
                b'<' => self.angle(),
                b'&' => self.entity(),
                b'!' if self.b.get(self.pos + 1) == Some(&b'[') => self.open_bracket(true),
                b'[' => self.open_bracket(false),
                b']' => self.close_bracket(),
                b':' if self.directive() => {}
                _ => self.character(),
            }
        }
    }

    fn character(&mut self) {
        let c = self.t[self.pos..].chars().next().unwrap_or(' ');
        self.shown += usize::from(!is_js_space(c));
        self.pos += c.len_utf8();
    }

    fn backslash(&mut self) {
        match self.b.get(self.pos + 1) {
            Some(c) if c.is_ascii_punctuation() => {
                self.shown += 1;
                self.pos += 2;
                self.after_escape = self.pos;
            }
            // A hard break.
            Some(b'\n' | b'\r') => self.pos += 1,
            _ => self.character(),
        }
    }

    fn code_span(&mut self) {
        // Only the scanned part: a label must not index the whole text before it.
        let b = &self.b[self.start..];
        let at = self.pos;
        let width = self.b[at..].iter().take_while(|&&c| c == BACKTICK).count();
        let close = self
            .ticks
            .get_or_insert_with(|| RunsByLength::build(b, BACKTICK))
            .closer(width, at + width - self.start)
            .map(|close| self.start + close);
        let Some(close) = close else {
            self.shown += 1;
            self.pos += width;
            return;
        };
        let code = &self.t[at + width..close];
        self.shown += usize::from(!code.chars().all(is_js_space));
        self.pos = close + width;
        if code.contains(['\n', '\r']) {
            self.out.literal.push((at, self.pos));
        }
    }

    fn angle(&mut self) {
        let at = self.pos;
        self.shown += 1;
        let inner = self.b[at + 1..]
            .iter()
            .position(|&c| c <= b' ' || matches!(c, b'<' | b'>' | 0x7f))
            .map_or(self.b.len(), |len| at + 1 + len);
        if self.b.get(inner) == Some(&b'>') {
            let target = &self.t[at + 1..inner];
            if is_uri_autolink(target) || is_email(target) {
                self.pos = inner + 1;
                return;
            }
        }
        match self.html.end(self.b, at) {
            Some(end) => {
                self.out.literal.push((at, end));
                self.pos = end;
            }
            None => self.pos += 1,
        }
    }

    fn entity(&mut self) {
        let at = self.pos;
        let name = self.b[at + 1..]
            .iter()
            .take(32)
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
        if self.b.get(at + 1 + name) == Some(&b';')
            && let Some(value) = html_entity(&self.t[at + 1..at + 1 + name])
        {
            self.shown += usize::from(!value.chars().all(is_js_space));
            self.pos += name + 2;
        } else if let Some((value, end)) = parse_entity(self.b, at) {
            self.shown += usize::from(!value.chars().all(is_js_space));
            self.pos = end;
        } else {
            self.character();
        }
    }

    /// Reads the directive at a `:`, unless another `:` precedes it.
    fn directive(&mut self) -> bool {
        let at = self.pos;
        if at > self.start && self.b[at - 1] == b':' && self.after_escape != at {
            return false;
        }
        let rest = &self.t[at + 1..];
        let Some(&name) = self.names.iter().find(|name| rest.starts_with(**name)) else {
            return false;
        };
        let Some(tail) = directive_tail(self.t, at + 1 + name.len(), false) else {
            return false;
        };
        // Labels nest at most 32 deep.
        let label_shows = tail.label.is_some_and(|(from, to)| {
            scan(&self.t[..to], from, self.definitions, self.names).shows
        });
        self.shown += usize::from(label_shows);
        self.pos = tail.end;
        self.out.directives.push(TextDirective {
            name,
            start: at,
            tail,
            label_shows,
            in_link: false,
        });
        true
    }

    fn open_bracket(&mut self, image: bool) {
        self.pos += 1 + usize::from(image);
        self.brackets.push(OpenBracket {
            image,
            inner: self.pos,
            directives: self.out.directives.len(),
            literal: self.out.literal.len(),
            shown: self.shown,
        });
    }

    fn close_bracket(&mut self) {
        let at = self.pos;
        self.pos += 1;
        let Some(open) = self.brackets.pop() else {
            self.shown += 1;
            return;
        };
        let active = open.image || self.brackets.len() >= self.watermark;
        self.watermark = self.watermark.min(self.brackets.len());
        let end = if active {
            self.link_end(open.inner, at)
        } else {
            None
        };
        let Some(end) = end else {
            self.shown += 2;
            return;
        };
        self.pos = end;
        if open.image {
            // Its alternative text is plain.
            self.out.directives.truncate(open.directives);
            self.out.literal.truncate(open.literal);
            self.shown = open.shown;
        } else {
            for directive in &mut self.out.directives[open.directives..] {
                directive.in_link = true;
            }
            // Links cannot contain links.
            self.watermark = self.brackets.len();
        }
    }

    /// End of the link or image whose text is `inner..close`, when it is one.
    fn link_end(&mut self, inner: usize, close: usize) -> Option<usize> {
        let after = close + 1;
        let defined = self.definitions.contain(&self.t[inner..close]);
        match self.b.get(after) {
            Some(b'(') => self.link_tail(after).or_else(|| defined.then_some(after)),
            Some(b'[') => {
                if let Some((label, end)) = reference_label(self.t, after)
                    && self.definitions.contain(label)
                {
                    return Some(end);
                }
                (defined && self.b.get(after + 1) == Some(&b']')).then_some(after + 2)
            }
            _ => defined.then_some(after),
        }
    }

    /// End of `(destination "title")` at `at`.
    fn link_tail(&mut self, at: usize) -> Option<usize> {
        let b = self.b;
        let mut i = skip_blank(b, at + 1);
        if b.get(i) == Some(&b')') {
            return Some(i + 1);
        }
        i = destination_end(b, i, MAX_DESTINATION_PARENS)?;
        let title = skip_blank(b, i);
        if title > i && matches!(b.get(title), Some(b'"' | b'\'' | b'(')) {
            let paren = b[title] == b'(';
            if paren && self.no_paren {
                return None;
            }
            let end = title_end(b, title);
            self.no_paren |= paren && end.is_none();
            i = skip_blank(b, end?);
        } else {
            i = title;
        }
        (b.get(i) == Some(&b')')).then_some(i + 1)
    }
}

fn skip_blank(b: &[u8], mut i: usize) -> usize {
    while is_space(b.get(i)) {
        i += 1;
    }
    i
}

/// Skips spaces and tabs: the end of the line there, or None when something else follows.
fn rest_of_line_is_blank(b: &[u8], mut i: usize) -> Option<usize> {
    while matches!(b.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    matches!(b.get(i), None | Some(b'\n' | b'\r')).then_some(i)
}

/// End of the link destination at `at`: `<...>`, or no blanks and balanced parentheses.
fn destination_end(b: &[u8], at: usize, max_parens: usize) -> Option<usize> {
    let mut i = at;
    if b.get(i) == Some(&b'<') {
        loop {
            i += 1;
            match b.get(i)? {
                b'>' => return Some(i + 1),
                b'<' | b'\n' | b'\r' => return None,
                b'\\' if matches!(b.get(i + 1), Some(b'<' | b'>' | b'\\')) => i += 1,
                _ => {}
            }
        }
    }
    let mut depth = 0;
    loop {
        match b.get(i) {
            None => break,
            Some(b')') if depth == 0 => break,
            c if is_space(c) => break,
            Some(b')') => depth -= 1,
            Some(b'(') => {
                if depth == max_parens {
                    return None;
                }
                depth += 1;
            }
            Some(c) if c.is_ascii_control() => return None,
            Some(b'\\') if matches!(b.get(i + 1), Some(b'(' | b')' | b'\\')) => i += 1,
            Some(_) => {}
        }
        i += 1;
    }
    (depth == 0 && i > at).then_some(i)
}

/// End of the quoted or parenthesized title at `at`.
fn title_end(b: &[u8], at: usize) -> Option<usize> {
    let close = if b[at] == b'(' { b')' } else { b[at] };
    let mut i = at + 1;
    loop {
        match *b.get(i)? {
            c if c == close => return Some(i + 1),
            b'\\' if b.get(i + 1).is_some_and(|&c| c == close || c == b'\\') => i += 1,
            _ => {}
        }
        i += 1;
    }
}

/// The text and end of the `[label]` at `at`: no unescaped bracket inside, not blank, at most 999 characters.
fn reference_label(t: &str, at: usize) -> Option<(&str, usize)> {
    let b = t.as_bytes();
    let mut i = at + 1;
    loop {
        if i - at > MAX_LABEL * 4 + 2 {
            return None;
        }
        match b.get(i)? {
            b'[' => return None,
            b']' => break,
            b'\\' if matches!(b.get(i + 1), Some(b'[' | b'\\' | b']')) => i += 1,
            _ => {}
        }
        i += 1;
    }
    let label = &t[at + 1..i];
    let blank = label.bytes().all(|c| is_space(Some(&c)));
    (!blank && label.encode_utf16().count() <= MAX_LABEL).then_some((label, i + 1))
}

/// The link reference definition at the start of a line at `at`: its normalized label and the start of the next line.
/// `footnotes`: `[^a]: b` is a footnote.
fn definition(t: &str, at: usize, footnotes: bool) -> Option<(String, usize)> {
    let b = t.as_bytes();
    let mut i = at;
    while matches!(b.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let (label, end) = reference_label(t, i)?;
    if footnotes && label.starts_with('^') {
        return None;
    }
    if b.get(end) != Some(&b':') {
        return None;
    }
    let end = destination_end(b, skip_blank(b, end + 1), usize::MAX)?;
    let title = skip_blank(b, end);
    let titled = (title > end && matches!(b.get(title), Some(b'"' | b'\'' | b'(')))
        .then(|| title_end(b, title))
        .flatten()
        .and_then(|end| rest_of_line_is_blank(b, end));
    let end = titled.or_else(|| rest_of_line_is_blank(b, end))?;
    Some((normalized(label), after_line(t, end)))
}
