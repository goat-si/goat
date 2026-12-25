// Parity-Pair: packages/goat2-client/src/quotedReply.ts
//! Quoted replies: the plain words of a quote block, and messages saved before quotes were a field of
//! their own (docs/design/devlog/2026-12-25-quote-reply-ux.md). Both files work on Unicode scalar
//! values and answer the same, held by tests/fixtures/quoted-reply.json.

use goat2_contracts::inline_marks::strip_inline_marks;
use goat2_contracts::{QUOTE_EXCERPT_MAX_CHARS, is_quote_space};
pub use goat2_contracts::{fallback_text, is_slash_command};

/// Only this much of a message is read for its excerpt.
const READ_MAX_CHARS: usize = 8_000;
/// How far back a cut looks for a space.
const WORD_LOOKBACK: usize = 40;
/// The longest link label or target.
const LINK_MAX_CHARS: usize = 2_048;
const ELLIPSIS: &str = "…";
const VISUAL_LANGS: [&str; 4] = ["live-html", "chart-json", "genui", "interactive-card"];

/// A message saved with its quote written above the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyQuote {
    /// The quoted Markdown, without its `>` marks.
    pub quoted: String,
    /// [quote_excerpt] of it.
    pub excerpt: String,
    /// What the person wrote.
    pub body: String,
}

/// The words of `markdown` for a quote block, at most [QUOTE_EXCERPT_MAX_CHARS] characters: no Markdown
/// marks, a link as its label, a table as its header cells, a code block as its first line. Never
/// empty: a message without words reads "…".
pub fn quote_excerpt(markdown: &str) -> String {
    let markdown = normal(markdown);
    let source = strip_inline_marks(&markdown);
    if let Some(legacy) = split_lines(&source, false) {
        return plain(&legacy.1);
    }
    plain(&source)
}

/// Splits a message that starts with a block quote, a blank line and then the person's words. The
/// words may be missing only when files were sent with it. None for every other message.
pub fn split_legacy_quote(text: &str, has_attachments: bool) -> Option<LegacyQuote> {
    let (quoted, body) = split_lines(&normal(text), has_attachments)?;
    Some(LegacyQuote {
        excerpt: plain(&strip_inline_marks(&quoted)),
        quoted,
        body,
    })
}

fn is_blank(text: &str) -> bool {
    text.chars().all(is_quote_space)
}

fn normal(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn split_lines(text: &str, has_attachments: bool) -> Option<(String, String)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let end = lines
        .iter()
        .position(|l| !l.starts_with('>'))
        .unwrap_or(lines.len());
    if end == 0 || lines.get(end).is_some_and(|line| !is_blank(line)) {
        return None;
    }
    let quoted: Vec<&str> = lines[..end]
        .iter()
        .map(|line| line[1..].strip_prefix(' ').unwrap_or(&line[1..]))
        .collect();
    let quoted = quoted.join("\n");
    let rest = lines[end..].iter().position(|line| !is_blank(line));
    let body = rest.map_or(String::new(), |skip| lines[end + skip..].join("\n"));
    if is_blank(&quoted) || (body.is_empty() && !has_attachments) {
        return None;
    }
    Some((quoted, body))
}

fn plain(source: &str) -> String {
    // The host refuses control characters in a quote.
    let read: String = source
        .chars()
        .take(READ_MAX_CHARS)
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    let lines: Vec<&str> = read.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        if let Some((mark, count, lang)) = fence(line) {
            let mut first = None;
            while at < lines.len() {
                let inner = lines[at];
                at += 1;
                if fence(inner).is_some_and(|(m, n, l)| m == mark && n >= count && l.is_empty()) {
                    break;
                }
                if first.is_none() && !is_blank(inner) {
                    first = Some(spaced(inner));
                }
            }
            if !VISUAL_LANGS.contains(&lang.to_lowercase().as_str()) {
                out.extend(first);
            }
            continue;
        }
        if line.contains('|') && lines.get(at).is_some_and(|next| is_table_rule(next)) {
            let cells: Vec<String> = cells(line)
                .iter()
                .map(|cell| spaced(&inline(cell)))
                .filter(|cell| !cell.is_empty())
                .collect();
            out.push(cells.join(" · "));
            at += 1;
            while lines.get(at).is_some_and(|row| row.contains('|')) {
                at += 1;
            }
            continue;
        }
        if is_rule(line) {
            continue;
        }
        out.push(spaced(&inline(block_text(line))));
    }
    out.retain(|line| !line.is_empty());
    if out.is_empty() {
        return ELLIPSIS.to_owned();
    }
    clamp(&out.join("\n"))
}

/// A code fence: its mark, its length and the word after it.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let start = line.trim_start_matches(' ');
    let mark = start.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let count = start.chars().take_while(|c| *c == mark).count();
    let info = start[count..].trim_matches(is_quote_space);
    if count < 3 || line.len() - start.len() > 3 || info.contains('`') {
        return None;
    }
    Some((mark, count, info.split(' ').next().unwrap_or_default()))
}

fn is_table_rule(line: &str) -> bool {
    line.contains('|')
        && line.contains('-')
        && line
            .trim_matches(is_quote_space)
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn is_rule(line: &str) -> bool {
    let marks: Vec<char> = line.chars().filter(|c| !matches!(c, ' ' | '\t')).collect();
    marks.len() >= 3 && matches!(marks[0], '-' | '*' | '_') && marks.iter().all(|c| *c == marks[0])
}

fn cells(line: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let mut escaped = false;
    for c in line.chars() {
        if c == '|' && !escaped {
            cells.push(String::new());
        } else if let Some(cell) = cells.last_mut() {
            cell.push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    cells
}

/// The line without its quote, heading, list and task marks.
fn block_text(line: &str) -> &str {
    let mut rest = line.trim_matches(is_quote_space);
    loop {
        let next = if let Some(quoted) = rest.strip_prefix('>') {
            quoted
        } else {
            let hashes = rest.chars().take_while(|c| *c == '#').count();
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            let marker = if (1..=6).contains(&hashes) {
                hashes
            } else if rest.starts_with(['-', '*', '+']) {
                1
            } else if (1..=9).contains(&digits) && rest[digits..].starts_with(['.', ')']) {
                digits + 1
            } else {
                return rest;
            };
            if !rest[marker..].starts_with([' ', '\t']) {
                return rest;
            }
            let text = rest[marker..].trim_start_matches(is_quote_space);
            if (1..=6).contains(&hashes) {
                let open = text.trim_end_matches('#');
                if open.is_empty() || open.ends_with([' ', '\t']) {
                    open
                } else {
                    text
                }
            } else {
                ["[ ] ", "[x] ", "[X] "]
                    .iter()
                    .find_map(|task| text.strip_prefix(task))
                    .unwrap_or(text)
            }
        };
        rest = next.trim_matches(is_quote_space);
    }
}

fn spaced(line: &str) -> String {
    line.split(is_quote_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    write_inline(&chars, 0, &mut out);
    out
}

fn write_inline(text: &[char], depth: usize, out: &mut String) {
    // Marks known to close something, by index. A mark whose closer was looked for in vain is not
    // looked for again, so a line of openers stays linear.
    let mut closers = vec![false; text.len()];
    let mut missing: Vec<(char, usize)> = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let c = text[at];
        if closers[at] {
            at += 1;
            continue;
        }
        if c == '\\' && text.get(at + 1).is_some_and(char::is_ascii_punctuation) {
            out.push(text[at + 1]);
            at += 2;
            continue;
        }
        if c == '`' {
            let count = run(text, at);
            let start = at + count;
            let end = if missing.contains(&(c, count)) {
                None
            } else {
                closing_ticks(text, start, count)
            };
            if let Some(end) = end {
                out.extend(&text[start..end]);
                at = end + count;
            } else {
                missing.push((c, count));
                out.extend(&text[at..start]);
                at = start;
            }
            continue;
        }
        let image = c == '!' && text.get(at + 1) == Some(&'[');
        if (c == '[' || image) && depth < 4 {
            let open = at + usize::from(image);
            if let Some((label_end, end)) = link(text, open) {
                write_inline(&text[open + 1..label_end], depth + 1, out);
                at = end;
                continue;
            }
        }
        if c == '<'
            && let Some(end) = tag(text, at)
        {
            let inner: String = text[at + 1..end].iter().collect();
            if inner.starts_with("http://") || inner.starts_with("https://") {
                out.push_str(&inner);
            } else if inner.to_lowercase().starts_with("br") {
                out.push(' ');
            }
            at = end + 1;
            continue;
        }
        if matches!(c, '*' | '_' | '~') {
            let count = run(text, at);
            let start = at + count;
            if !missing.contains(&(c, count)) && opens(text, at, count) {
                if let Some(end) = closing_mark(text, start, c, count) {
                    closers[end..end + count].fill(true);
                    at = start;
                    continue;
                }
                missing.push((c, count));
            }
            out.extend(&text[at..start]);
            at = start;
            continue;
        }
        out.push(c);
        at += 1;
    }
}

fn run(text: &[char], at: usize) -> usize {
    text[at..].iter().take_while(|c| **c == text[at]).count()
}

fn closing_ticks(text: &[char], mut at: usize, count: usize) -> Option<usize> {
    while at < text.len() {
        if text[at] == '`' {
            let found = run(text, at);
            if found == count {
                return Some(at);
            }
            at += found;
        } else {
            at += 1;
        }
    }
    None
}

/// Whether the marks touch a word on the inside and, for the marks that also occur inside words
/// (`2*3`, `snake_case`), none on the outside.
fn opens(text: &[char], at: usize, count: usize) -> bool {
    let next = text.get(at + count).is_some_and(|c| !is_quote_space(*c));
    let before = at.checked_sub(1).map(|i| text[i]);
    next && count <= 3
        && match text[at] {
            '~' => count == 2,
            '*' if count > 1 => true,
            _ => !before.is_some_and(|c| c.is_ascii_alphanumeric()),
        }
}

fn closing_mark(text: &[char], from: usize, mark: char, count: usize) -> Option<usize> {
    let mut at = from;
    while at < text.len() {
        if text[at] != mark {
            at += if text[at] == '\\' { 2 } else { 1 };
            continue;
        }
        let found = run(text, at);
        let after = text.get(at + found);
        let inside_word = mark == '_' && after.is_some_and(|c| c.is_ascii_alphanumeric());
        if found == count && !is_quote_space(text[at - 1]) && !inside_word {
            return Some(at);
        }
        at += found;
    }
    None
}

/// `[label](target)` or `[label][ref]` at `open`: where the label and the link end.
fn link(text: &[char], open: usize) -> Option<(usize, usize)> {
    let label_end = matching(text, open, '[', ']')?;
    let target = label_end + 1;
    let end = match text.get(target)? {
        '(' => matching(text, target, '(', ')')?,
        '[' => matching(text, target, '[', ']')?,
        _ => return None,
    };
    Some((label_end, end + 1))
}

fn matching(text: &[char], from: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    let mut at = from;
    while at < text.len().min(from + LINK_MAX_CHARS) {
        if text[at] == '\\' {
            at += 1;
        } else if text[at] == open {
            depth += 1;
        } else if text[at] == close {
            depth -= 1;
            if depth == 0 {
                return Some(at);
            }
        }
        at += 1;
    }
    None
}

/// The end of an HTML tag or an address in angle brackets at `at`.
fn tag(text: &[char], at: usize) -> Option<usize> {
    let first = text.get(at + 1)?;
    let name = if *first == '/' {
        text.get(at + 2)?
    } else {
        first
    };
    if !name.is_ascii_alphabetic() {
        return None;
    }
    let limit = text.len().min(at + LINK_MAX_CHARS);
    let end = (at + 1..limit).find(|i| matches!(text[*i], '>' | '<'))?;
    (text[end] == '>').then_some(end)
}

fn clamp(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= QUOTE_EXCERPT_MAX_CHARS {
        return text.to_owned();
    }
    let limit = QUOTE_EXCERPT_MAX_CHARS - 1;
    let space = (limit - WORD_LOOKBACK..=limit)
        .rev()
        .find(|i| is_quote_space(chars[*i]));
    let mut cut = space.unwrap_or(limit);
    while cut > 0 && !may_cut(&chars, cut) {
        cut -= 1;
    }
    let head: String = chars[..cut].iter().collect();
    format!("{}{ELLIPSIS}", head.trim_end_matches(is_quote_space))
}

/// Whether nothing the reader sees as one character spans the cut before `at`.
fn may_cut(chars: &[char], at: usize) -> bool {
    let (before, next) = (chars[at - 1] as u32, chars[at] as u32);
    let flag = |c: u32| (0x1F1E6..=0x1F1FF).contains(&c);
    if before == 0x200D || extends(next) {
        return false;
    }
    if flag(before) && flag(next) {
        let flags = chars[..at]
            .iter()
            .rev()
            .take_while(|c| flag(**c as u32))
            .count();
        return flags % 2 == 0;
    }
    true
}

/// Joiners, marks, variation selectors, skin tones, emoji tags and the vowels and finals of
/// decomposed Korean: characters that belong to the one before.
fn extends(c: u32) -> bool {
    matches!(c,
        0x0300..=0x036F | 0x0591..=0x05BD | 0x064B..=0x065F | 0x093A..=0x094F | 0x0E31 | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E | 0x1160..=0x11FF | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200D | 0x20D0..=0x20FF
        | 0x3099..=0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F
        | 0xE0100..=0xE01EF)
}
