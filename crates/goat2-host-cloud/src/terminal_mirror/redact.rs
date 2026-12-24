//! The text of a mirrored terminal that may leave the host.
//!
//! The rules for secrets are those of `goat2-secret-redaction`, with the exact values the CLI was started with registered
//! while the mirror runs ([MirrorSecrets]). This module adds what a terminal does to text: escape sequences inside a
//! secret, a secret broken across rows, one that is only half printed, and links behind other text.
//!
//! Where the end of a wrapped secret is not certain, more is hidden, never less.

use goat2_secret_redaction::{
    LiveSecretGroup, max_live_secret_len, redact_text, register_live_secret_variants, replacement,
};

use super::reducer::PromptKind;
use super::ticket::{OptionRole, PromptContent};

pub const MAX_COMMAND_CHARS: usize = 4_000;
pub const MAX_QUESTION_CHARS: usize = 2_000;
pub const MAX_LABEL_CHARS: usize = 200;
/// Rows one secret can be broken across.
const MAX_WRAP_ROWS: usize = 32;
/// A row that ends this close to the right edge was possibly broken there: frames and padding take the rest.
const WRAP_MARGIN: usize = 8;

/// The values the mirrored CLI was started with, in the forms they can be printed in (unchanged, JSON-escaped,
/// URL-encoded). Every redaction in the process hides them until this is dropped. A value shorter than
/// `MIN_LIVE_SECRET_BYTES` is not registered; only the shared rules can find it.
#[derive(Debug, Default)]
pub struct MirrorSecrets {
    _held: Vec<LiveSecretGroup>,
}

impl MirrorSecrets {
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            _held: values
                .into_iter()
                .filter_map(register_live_secret_variants)
                .collect(),
        }
    }
}

/// Text that may be shown, and whether something in it was hidden.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Redacted {
    pub text: String,
    pub touched: bool,
}

impl Redacted {
    fn of(plain: &str) -> Self {
        let text = redact_text(plain);
        Self {
            touched: text != plain || text.contains(replacement()),
            text,
        }
    }

    fn hidden() -> Self {
        Self {
            text: replacement().to_owned(),
            touched: true,
        }
    }
}

/// Terminal output without its escape sequences.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlainText {
    pub text: String,
    /// The addresses of OSC 8 links, unredacted ([redact_link]).
    pub links: Vec<String>,
}

/// Characters that take no room, so a secret with one inside looks whole to a person and broken to a rule.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
    )
}

/// Drops escape sequences, control characters and invisible characters. A cursor move to another place becomes a line
/// break, a move to the right a space. A sequence that is cut off at the end is dropped with everything after its start.
pub fn plain_text(raw: &str) -> PlainText {
    let mut out = PlainText::default();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        let introducer = match c {
            '\x1b' => chars.next(),
            '\u{90}' => Some('P'),
            '\u{98}' => Some('X'),
            '\u{9b}' => Some('['),
            '\u{9d}' => Some(']'),
            '\u{9e}' => Some('^'),
            '\u{9f}' => Some('_'),
            '\r' => {
                // A bare return starts the row again: what follows is not a continuation of it.
                if chars.peek() != Some(&'\n') {
                    out.text.push('\n');
                }
                continue;
            }
            '\n' | '\t' => {
                out.text.push(c);
                continue;
            }
            c if c.is_control() || is_invisible(c) => continue,
            c => {
                out.text.push(c);
                continue;
            }
        };
        match introducer {
            Some('[') => match chars.find(|c| matches!(c, '\x40'..='\x7e')) {
                Some('C') => out.text.push(' '),
                Some('A' | 'B' | 'E' | 'F' | 'G' | 'H' | 'd' | 'f') => out.text.push('\n'),
                _ => {}
            },
            Some(kind @ (']' | 'P' | 'X' | '^' | '_')) => {
                let mut body = String::new();
                let mut ended = false;
                while !ended && let Some(c) = chars.next() {
                    match c {
                        '\x07' | '\u{9c}' => ended = true,
                        '\x1b' => {
                            chars.next_if_eq(&'\\');
                            ended = true;
                        }
                        c => body.push(c),
                    }
                }
                // OSC 8 ; parameters ; address
                if ended
                    && kind == ']'
                    && let Some((_, link)) = body
                        .strip_prefix("8;")
                        .and_then(|rest| rest.split_once(';'))
                    && !link.is_empty()
                {
                    out.links.push(link.to_owned());
                }
            }
            // Intermediate characters, then the final one.
            Some(' '..='/') => {
                chars.find(|c| !matches!(c, ' '..='/'));
            }
            _ => {}
        }
    }
    out
}

/// Redacts a screen or a block of rows. `cols` is the terminal's width when it is known.
pub fn redact_screen(raw: &str, cols: Option<u16>) -> Redacted {
    redact_rows(&plain_text(raw).text, cols)
}

/// Redacts a block that still grows, from all of its text so far: the end is held back while it may be part of a secret
/// that is not printed in full. Call it again with the longer text, and with `finished` once the block is complete.
pub fn redact_streaming(raw_so_far: &str, finished: bool, cols: Option<u16>) -> Redacted {
    let plain = plain_text(raw_so_far).text;
    let end = if finished {
        plain.len()
    } else {
        settled_len(&plain)
    };
    redact_rows(&plain[..end], cols)
}

/// A window title, a program's own status message, a notification or a summary: one short text, redacted first and cut
/// after, so a cut never leaves half a secret that no rule knows.
pub fn redact_label(raw: &str, max_chars: usize) -> Clipped {
    clip(redact_screen(raw, None), max_chars)
}

/// Redacts the address of a link. A secret that shows only once the address is decoded takes the query and the fragment
/// with it, or the whole address when it is in the rest.
pub fn redact_link(raw: &str) -> Redacted {
    let plain: String = plain_text(raw).text.split_whitespace().collect();
    let hides_more = |part: &str| {
        let decoded = percent_decoded(part);
        decoded != part && Redacted::of(&decoded).touched && !Redacted::of(part).touched
    };
    if !hides_more(&plain) {
        return Redacted::of(&plain);
    }
    let address = plain.split(['?', '#']).next().unwrap_or_default();
    if address.len() == plain.len() || hides_more(address) {
        return Redacted::hidden();
    }
    Redacted {
        text: format!("{}?{}", redact_text(address), replacement()),
        touched: true,
    }
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |at: usize| {
        bytes
            .get(at)
            .and_then(|b| char::from(*b).to_digit(16))
            .and_then(|digit| u8::try_from(digit).ok())
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            out.push(high * 16 + low);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Clipped {
    pub text: String,
    pub touched: bool,
    pub clipped: bool,
}

fn clip(redacted: Redacted, max_chars: usize) -> Clipped {
    let Redacted { mut text, touched } = redacted;
    let cut = text.char_indices().nth(max_chars).map(|(at, _)| at);
    if let Some(at) = cut {
        text.truncate(at);
        text.push('…');
    }
    Clipped {
        text,
        touched,
        clipped: cut.is_some(),
    }
}

/// Why the options that let the program go on are not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApproveHidden {
    /// Something in the command or the question was redacted.
    Redacted,
    /// Not all of it is shown.
    Clipped,
    /// It holds characters that make it look like something else.
    Disguised,
    /// Neither a command nor a question could be read.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionView {
    pub label: String,
    pub role: OptionRole,
    pub offered: bool,
}

/// A prompt in the form that may be shown, its options in the order of the content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptView {
    pub kind: PromptKind,
    pub question: String,
    pub command: Option<String>,
    pub options: Vec<OptionView>,
    pub redaction_touched_command: bool,
    /// A person must not approve what they were not shown: set, only declining is offered.
    pub approve_hidden: Option<ApproveHidden>,
}

impl PromptView {
    pub fn of(content: &PromptContent) -> Self {
        let question = redact_label(&content.question, MAX_QUESTION_CHARS);
        let command = content
            .command
            .as_ref()
            .map(|command| redact_label(command, MAX_COMMAND_CHARS));
        let redaction_touched_command = command.as_ref().is_some_and(|c| c.touched);

        let disguised =
            is_disguised(&content.question) || content.command.as_deref().is_some_and(is_disguised);
        let any =
            |test: fn(&Clipped) -> bool| test(&question) || command.as_ref().is_some_and(test);
        let subject = command.as_ref().unwrap_or(&question);
        let approve_hidden = if disguised {
            Some(ApproveHidden::Disguised)
        } else if any(|text| text.touched) {
            Some(ApproveHidden::Redacted)
        } else if !content.command_complete || any(|text| text.clipped) {
            Some(ApproveHidden::Clipped)
        } else if subject.text.trim().is_empty() {
            Some(ApproveHidden::Missing)
        } else {
            None
        };

        let options = content
            .options
            .iter()
            .map(|option| {
                let label = redact_label(&option.label, MAX_LABEL_CHARS);
                let whole = !label.touched && !label.clipped && !is_disguised(&option.label);
                let offered = match (option.role, content.kind) {
                    (OptionRole::Deny, _) => true,
                    (OptionRole::Answer, PromptKind::Question) => whole,
                    _ => whole && approve_hidden.is_none(),
                };
                OptionView {
                    label: label.text,
                    role: option.role,
                    offered,
                }
            })
            .collect();
        Self {
            kind: content.kind,
            question: question.text,
            command: command.map(|command| command.text),
            options,
            redaction_touched_command,
            approve_hidden,
        }
    }
}

fn is_disguised(raw: &str) -> bool {
    raw.chars()
        .any(|c| (c.is_control() && !matches!(c, '\n' | '\t')) || is_invisible(c))
}

/// One row: its text without frame and padding, and the column where that ends.
struct Row<'a> {
    before: &'a str,
    core: &'a str,
    after: &'a str,
    end: usize,
    redacted: Redacted,
}

/// Frames and padding around the text of a row.
fn is_frame(c: char) -> bool {
    c.is_whitespace() || c == '|' || ('\u{2500}'..='\u{259F}').contains(&c)
}

impl<'a> Row<'a> {
    fn of(row: &'a str) -> Self {
        let start = row.len() - row.trim_start_matches(is_frame).len();
        let end = row.trim_end_matches(is_frame).len().max(start);
        let core = &row[start..end];
        Self {
            before: &row[..start],
            core,
            after: &row[end..],
            end: row[..end].chars().map(cells).sum(),
            redacted: Redacted::of(core),
        }
    }
}

/// Cells a character takes: two for the East Asian wide ranges.
fn cells(c: char) -> usize {
    let wide = matches!(
        u32::from(c),
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD
    );
    if wide { 2 } else { 1 }
}

fn redact_rows(plain: &str, cols: Option<u16>) -> Redacted {
    let text = hide_key_blocks(plain);
    let rows: Vec<Row<'_>> = text.split('\n').map(Row::of).collect();
    let full = full_rows(&rows, cols);
    let mut out: Vec<String> = Vec::with_capacity(rows.len());
    let mut touched = false;
    let mut at = 0;
    while let Some(row) = rows.get(at) {
        if let Some((last, text)) = wrapped_secret(&rows, &full, at) {
            touched = true;
            let after = rows.get(last).map_or("", |row| row.after);
            out.push(format!("{}{text}{after}", row.before));
            at = last + 1;
        } else {
            touched |= row.redacted.touched;
            out.push(format!("{}{}{}", row.before, row.redacted.text, row.after));
            at += 1;
        }
    }
    // Last, the whole text: a registered value may hold line breaks itself.
    let whole = Redacted::of(&out.join("\n"));
    Redacted {
        touched: touched || whole.touched,
        ..whole
    }
}

/// Hides private key blocks, also inside a frame, where the shared rule does not see one. A block without its end goes on
/// to the next empty row.
fn hide_key_blocks(plain: &str) -> String {
    const BEGIN: &str = "-----BEGIN ";
    const END: &str = "-----END ";
    let mut out = String::with_capacity(plain.len());
    let mut rest = plain;
    while let Some(at) = rest.find(BEGIN) {
        let (before, block) = rest.split_at(at);
        out.push_str(before);
        if !block
            .lines()
            .next()
            .is_some_and(|row| row.contains("PRIVATE KEY"))
        {
            out.push_str(BEGIN);
            rest = &block[BEGIN.len()..];
            continue;
        }
        out.push_str(replacement());
        let empty_row = || {
            block
                .match_indices('\n')
                .map(|(at, _)| at)
                .find(|at| {
                    let row = block[at + 1..].split('\n').next().unwrap_or_default();
                    row.trim_matches(is_frame).is_empty()
                })
                .unwrap_or(block.len())
        };
        let end = match block.find(END) {
            Some(end) => {
                let name = end + END.len();
                block[name..]
                    .find("-----")
                    .map_or(block.len(), |dashes| name + dashes + 5)
            }
            None => empty_row(),
        };
        rest = &block[end..];
    }
    out.push_str(rest);
    out
}

/// Which rows may have been broken in the middle of a word: those that reach the right edge, or the end of the widest row
/// around them (a program may use less than the terminal's width).
fn full_rows(rows: &[Row<'_>], cols: Option<u16>) -> Vec<bool> {
    let mut full = Vec::with_capacity(rows.len());
    for block in rows.split_inclusive(|row| row.core.is_empty()) {
        let widest = block
            .iter()
            .filter(|row| !row.core.is_empty())
            .map(|row| row.end)
            .max()
            .unwrap_or(0);
        full.extend(block.iter().map(|row| {
            row.end == widest || cols.is_some_and(|cols| row.end + WRAP_MARGIN >= usize::from(cols))
        }));
    }
    full
}

/// A secret that starts in row `first` and goes on below: the last row it reaches and the text to show for all of them.
/// The first break is inside a word, or at the space between a name and its value; later ones are inside the value.
fn wrapped_secret(rows: &[Row<'_>], full: &[bool], first: usize) -> Option<(usize, String)> {
    let (last, joined) = ["", " "]
        .into_iter()
        .filter_map(|gap| grow(rows, full, first, gap))
        .max_by_key(|(last, joined)| (*last, std::cmp::Reverse(visible(joined))))?;
    let safe = rows[first..=last]
        .iter()
        .all(|row| still_hidden(row, &joined));
    let text = if safe {
        joined
    } else {
        replacement().to_owned()
    };
    Some((last, text))
}

fn grow(rows: &[Row<'_>], full: &[bool], first: usize, gap: &str) -> Option<(usize, String)> {
    let mut found: Option<(usize, String)> = None;
    let end = rows.len().min(first + MAX_WRAP_ROWS);
    for last in first + 1..end {
        let inside_word = last > first + 1 || gap.is_empty();
        if rows[last - 1].core.is_empty()
            || rows[last].core.is_empty()
            || (inside_word && !full[last - 1])
        {
            break;
        }
        let window = &rows[first..=last];
        let joined = redact_text(&join_rows(window.iter().map(|row| row.core), gap));
        if let Some((_, before)) = &found {
            // Goes on only while this row is swallowed too.
            if visible(&joined) >= visible(before) + visible(&rows[last].redacted.text) {
                break;
            }
            found = Some((last, joined));
            continue;
        }
        let apart = join_rows(window.iter().map(|row| row.redacted.text.as_str()), gap);
        if visible(&joined) >= visible(&apart) {
            continue;
        }
        // Hidden without the first row as well: then the secret starts below it, and a later start finds it.
        let below = redact_text(&join_rows(window[1..].iter().map(|row| row.core), ""));
        if joined == [rows[first].redacted.text.as_str(), below.as_str()].join(gap) {
            break;
        }
        found = Some((last, joined));
    }
    found
}

/// The rows as one text, with `gap` at the first break only.
fn join_rows<'a>(mut rows: impl Iterator<Item = &'a str>, gap: &str) -> String {
    let mut out = rows.next().unwrap_or_default().to_owned();
    out.push_str(gap);
    out.extend(rows);
    out
}

/// How many characters are shown, markers and spaces left out.
fn visible(text: &str) -> usize {
    text.replace(replacement(), "")
        .chars()
        .filter(|c| !c.is_whitespace())
        .count()
}

/// Whether what the row hides on its own is also hidden in `joined`: joined to its neighbour, a secret can lose the edge
/// a rule needs. Without a clear answer it is not.
fn still_hidden(row: &Row<'_>, joined: &str) -> bool {
    if !row.redacted.touched {
        return true;
    }
    let mut parts = row.redacted.text.split(replacement());
    let (Some(head), Some(tail), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    row.core
        .strip_prefix(head)
        .and_then(|rest| rest.strip_suffix(tail))
        .map(str::trim)
        .is_some_and(|secret| {
            // Empty: the row holds a name without its value, so there was nothing to hide.
            secret.is_empty() || secret == replacement() || !joined.contains(secret)
        })
}

/// How much of a growing text can be shown: complete rows, without a last word that may be the start of a secret or the
/// name before one, without an open private key block, and never closer to the end than the longest registered value.
fn settled_len(plain: &str) -> usize {
    let row_start = |at: usize| plain[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let mut end = row_start(plain.len());

    let longest = max_live_secret_len();
    if longest > 0 {
        let mut limit = plain.len().saturating_sub(longest);
        while !plain.is_char_boundary(limit) {
            limit -= 1;
        }
        end = end.min(row_start(limit));
    }
    if let Some(begin) = plain.rfind("-----BEGIN ")
        && !plain[begin..].contains("-----END ")
    {
        end = end.min(begin);
    }
    while end > 0 {
        let start = row_start(end - 1);
        let row = &plain[start..end];
        let core = row.trim_matches(is_frame);
        let Some(word) = core.split_whitespace().next_back() else {
            break;
        };
        if opens_quote(core) {
            return start;
        }
        if !may_be_secret(word) {
            break;
        }
        if core != word {
            return start + row.rfind(word).unwrap_or(0);
        }
        end = start;
    }
    end
}

/// An assignment whose quoted value does not end in this row.
fn opens_quote(row: &str) -> bool {
    ['"', '\''].into_iter().any(|quote| {
        row.rfind(&format!("={quote}"))
            .is_some_and(|at| !row[at + 2..].contains(quote))
    })
}

/// Whether a word looks like more than prose: a key, a part of one, or a name that a value follows.
fn may_be_secret(word: &str) -> bool {
    let word = word.trim_end_matches(['.', ',', ';', '!', '?', ')']);
    word.chars().count() >= 20
        || ["bearer", "basic"]
            .iter()
            .any(|scheme| word.eq_ignore_ascii_case(scheme))
        || word
            .chars()
            .any(|c| c.is_ascii_digit() || (c.is_ascii_punctuation() && c != '\''))
        || word.chars().skip(1).any(|c| c.is_ascii_uppercase())
}
