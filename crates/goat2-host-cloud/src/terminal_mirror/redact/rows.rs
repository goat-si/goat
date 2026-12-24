//! Secrets that a terminal shows on more than one row.
//!
//! Rows are joined again before the shared rules look at them, without their frames and padding. A program may use any part
//! of the terminal's width and may break a word at a hyphen, so the length of a row never rules out that a secret goes on in
//! the next one. The price: a secret that ends its row can take the first word of the next row with it.

use std::borrow::Cow;

use goat2_secret_redaction::{is_secret_name, redact_text, replacement};

use super::Redacted;

/// Stands for something hidden whose end is certain, so nothing after it is taken for the rest of it. A Unicode
/// noncharacter: no text holds one, and [super::plain] drops it if some does.
pub(super) const HIDDEN: char = '\u{FDD0}';
/// Stand for the `a` of the word "basic" while other secrets are looked for. Noncharacters too.
const MASKED: &str = "\u{FDD1}";
const MASKED_UPPER: &str = "\u{FDD2}";
/// Rows a found secret is followed one by one; after that the rest of the unbroken rows is hidden with it.
const MAX_STEPS: usize = 64;
/// Rows that are joined to find a secret. A rule knows one by its first characters. What needs more is followed to its end:
/// a token that starts with `eyJ` (its last dot counts) and a quoted value ([open_quote]).
const MAX_FIND_ROWS: usize = 8;
/// Where the search for the end of such a token stops, and everything unbroken after its start is hidden.
const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// Unbroken base64 rows from here on are a key or a file, not something to read.
const MIN_WALL_ROWS: usize = 4;
const MIN_WALL_CHARS: usize = 200;

/// Frames and padding around the text of a row.
pub(super) fn is_frame(c: char) -> bool {
    c.is_whitespace() || c == '|' || ('\u{2500}'..='\u{259F}').contains(&c)
}

/// Characters a program puts before a row: of a quote, a comment, a list or a diff.
pub(super) fn is_mark(c: char) -> bool {
    matches!(
        c,
        '>' | '#' | '+' | '-' | '*' | '/' | ';' | '%' | '!' | '~' | '$'
    ) || !(c.is_ascii() || c.is_alphanumeric() || ('\u{FDD0}'..='\u{FDEF}').contains(&c))
}

/// Where the text of a row starts, after its frame and the marks before it. A program can repeat them on every row of a word
/// that it wraps.
fn text_start(row: &str) -> usize {
    let mut text = row.trim_start_matches(is_frame);
    loop {
        let after = text.trim_start_matches(is_mark);
        let is_prefix = after.starts_with(char::is_whitespace)
            || (after.trim_end().is_empty()
                && text.trim_end().chars().all(|c| matches!(c, '>' | '#')));
        if after.len() == text.len() || !is_prefix {
            return row.len() - text.len();
        }
        text = after.trim_start_matches(is_frame);
    }
}

/// Where a mark can stand in a row, after its frame and its line numbers, and whether it has such a number.
fn mark_place(row: &str) -> (usize, bool) {
    let text = row.trim_start_matches(is_frame);
    let mut rest = text;
    loop {
        let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        if after.len() == rest.len() || !after.starts_with(is_frame) {
            break;
        }
        rest = after.trim_start_matches(is_frame);
    }
    if rest.len() < text.len() && rest.starts_with(is_mark) {
        (row.len() - rest.len(), true)
    } else {
        (row.len() - text.len(), false)
    }
}

/// Marks before one row that are compared with the rows around it, one after another.
const MAX_GUTTER_MARKS: usize = 4;

/// Where the text of every row starts. A mark that touches it can also be its first character. It is a gutter when the row
/// above or below has the same one in the same column, or when a line number is before it. Of the readings that are left,
/// the one that hides the most counts.
fn starts(rows: &[&str]) -> Vec<usize> {
    let mut gutters = vec![0; rows.len()];
    for _ in 0..MAX_GUTTER_MARKS {
        let marks: Vec<Option<(usize, char, usize, bool)>> = rows
            .iter()
            .zip(&gutters)
            .map(|(row, from)| {
                let (place, numbered) = mark_place(&row[*from..]);
                let at = from + place;
                let c = row[at..].chars().next().filter(|c| is_mark(*c))?;
                let column = row[..at].chars().map(|c| cells(c).1).sum();
                Some((column, c, at + c.len_utf8(), numbered))
            })
            .collect();
        let same = |n: Option<usize>, column: usize, c: char| {
            n.and_then(|n| marks.get(n)?.as_ref())
                .is_some_and(|other| (other.0, other.1) == (column, c))
        };
        for (n, mark) in marks.iter().enumerate() {
            if let Some((column, c, after, numbered)) = *mark
                && (numbered || same(n.checked_sub(1), column, c) || same(Some(n + 1), column, c))
            {
                gutters[n] = after;
            }
        }
    }
    let hidden = |text: &str| visible(text) - visible(&shared_rules(text));
    rows.iter()
        .zip(gutters)
        .map(|(row, gutter)| {
            let plain = text_start(row);
            let (place, _) = mark_place(row);
            let mut readings = vec![gutter + text_start(&row[gutter..]), plain];
            if let Some(c) = row[place..].chars().next().filter(|c| is_mark(*c)) {
                readings.push(place + c.len_utf8());
            }
            readings.dedup();
            if readings.len() == 1 {
                return plain;
            }
            // The first of equal ones.
            let most = readings.iter().map(|at| hidden(&row[*at..])).max();
            readings
                .iter()
                .copied()
                .find(|at| Some(hidden(&row[*at..])) == most)
                .unwrap_or(plain)
        })
        .collect()
}

/// Whether a row separates blocks of text. A quote or a comment can go on around it.
fn is_empty(row: &str) -> bool {
    row.chars().all(|c| is_frame(c) || matches!(c, '>' | '#'))
}

/// One row, or several that were joined: the text without frame and padding, and the column where it ends, at least and at
/// most: programs do not agree on the width of every character.
struct Row<'a> {
    before: &'a str,
    core: Cow<'a, str>,
    /// The text with the mark that touches it, when there is one: it can belong to the text after all.
    marked: Option<&'a str>,
    after: &'a str,
    end: (usize, usize),
    redacted: Redacted,
    /// Something hidden at the end of this row may go on in the next. False when it came from the rows above and stopped
    /// before their edge.
    open_end: bool,
}

impl<'a> Row<'a> {
    fn of(row: &'a str, start: usize) -> Self {
        // A shell and some programs put a mark where a row goes on below.
        let end = row
            .trim_end_matches(is_frame)
            .trim_end_matches(['\\', '↩', '↵', '⏎'])
            .trim_end_matches(is_frame)
            .len()
            .max(start);
        let core = &row[start..end];
        Self {
            before: &row[..start],
            core: Cow::Borrowed(core),
            marked: row[..start]
                .chars()
                .next_back()
                .filter(|c| is_mark(*c))
                .map(|mark| &row[start - mark.len_utf8()..end]),
            after: &row[end..],
            end: row[..end]
                .chars()
                .map(cells)
                .fold((0, 0), |sum, width| (sum.0 + width.0, sum.1 + width.1)),
            redacted: Redacted::of(core),
            open_end: true,
        }
    }

    /// Rows `first` to `last` as one, showing `text`.
    fn merged(rows: &[Self], first: usize, last: usize, text: String) -> Self {
        let (from, to) = (&rows[first], &rows[last]);
        let edge = rows[last.saturating_sub(1)].end.0;
        Self {
            before: from.before,
            core: Cow::Owned(text.clone()),
            marked: None,
            after: to.after,
            end: to.end,
            redacted: Redacted {
                text,
                touched: true,
            },
            open_end: !to.is_one_word() || to.may_go_on(edge) || names_a_value(&to.core),
        }
    }

    fn text(&self, joint: Joint) -> &str {
        match self.marked {
            Some(marked) if joint == Joint::WordWithMark => marked,
            _ => &self.core,
        }
    }

    fn is_one_word(&self) -> bool {
        !self.core.is_empty() && !self.core.contains(char::is_whitespace)
    }

    /// Whether a word that fills this row may go on below, when the row it came from ended in column `edge`: a word that is
    /// broken by width ends every row but its last there, and a hyphen or a slash can end one earlier.
    fn may_go_on(&self, edge: usize) -> bool {
        self.end.1 + 1 >= edge || self.core.ends_with(|c: char| c.is_ascii_punctuation())
    }
}

/// What is between the first two rows of a secret.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joint {
    /// The break is inside a word.
    Word,
    /// As before, and the mark that touches each row is a part of it.
    WordWithMark,
    /// The break is at the space between a name and its value.
    Space,
}

impl Joint {
    fn gap(self) -> &'static str {
        if self == Self::Space { " " } else { "" }
    }
}

/// The shared rules, and one thing they miss: a rule can take the name of a credential for a value itself (`basic api_key
/// = ...`), and then no rule knows what comes after the `=`.
pub(super) fn shared_rules(text: &str) -> String {
    let mut out = redact_text(text);
    let mut from = 0;
    while let Some(at) = out[from..].find(replacement()) {
        let after = from + at + replacement().len();
        let rest = out[after..].trim_start();
        from = after;
        let Some(value) = rest.strip_prefix('=').map(str::trim_start) else {
            continue;
        };
        let start = out.len() - value.len();
        let end = value
            .find(char::is_whitespace)
            .map_or(out.len(), |len| start + len);
        if end > start && !value.starts_with(replacement()) {
            out.replace_range(start..end, replacement());
        }
    }
    out
}

/// Whether a value follows this word: `--token`, `Bearer`, `api_key=`.
fn names_a_value(word: &str) -> bool {
    word.ends_with(['=', ':'])
        || ["bearer", "basic"]
            .iter()
            .any(|scheme| word.eq_ignore_ascii_case(scheme))
        || is_secret_name(word)
}

/// Cells a character takes, at least and at most. Only ASCII, frames, CJK and Korean syllables are certain: a mark can join
/// the character before it, and so can a picture.
fn cells(c: char) -> (usize, usize) {
    if c.is_ascii() || is_frame(c) {
        return (1, 1);
    }
    let wide = matches!(
        u32::from(c),
        0x2E80..=0x3029 | 0x3030..=0x3098 | 0x309B..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFF01..=0xFF60
            | 0x20000..=0x3FFFD
    );
    if wide { (2, 2) } else { (0, 2) }
}

/// Applies the shared rules to `plain`, across its rows.
pub(super) fn redact(plain: &str) -> Redacted {
    let mut text = hide_key_blocks(plain);
    // "basic" is also a plain word, and its rule takes any longer word after it for a credential, the name of a real one
    // included. So everything else is looked for first.
    if let Some(masked) = mask_basic(&text) {
        text = redact_pass(&masked)
            .replace(MASKED, "a")
            .replace(MASKED_UPPER, "A");
    }
    let shown = redact_pass(&text).replace(HIDDEN, replacement());
    // Last, the whole text: another part of the process may have registered a value with line breaks.
    let whole = shared_rules(&hide_base64_walls(&shown));
    Redacted {
        touched: whole != plain || whole.contains(replacement()),
        text: whole,
    }
}

/// `text` with the `a` of every word "basic" replaced; `None` when there is none.
fn mask_basic(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.to_ascii_lowercase().match_indices("basic") {
        let alone = !at
            .checked_sub(1)
            .and_then(|before| bytes.get(before))
            .is_some_and(u8::is_ascii_alphanumeric)
            && !bytes.get(at + 5).is_some_and(u8::is_ascii_alphanumeric);
        if alone {
            out.push_str(&text[copied..=at]);
            out.push_str(if bytes[at + 1] == b'a' {
                MASKED
            } else {
                MASKED_UPPER
            });
            copied = at + 2;
        }
    }
    (copied > 0).then(|| {
        out.push_str(&text[copied..]);
        out
    })
}

fn redact_pass(text: &str) -> String {
    let rows: Vec<&str> = text.split('\n').collect();
    let mut rows: Vec<Row<'_>> = rows
        .iter()
        .zip(starts(&rows))
        .map(|(row, start)| Row::of(row, start))
        .collect();
    let mut out: Vec<String> = Vec::with_capacity(rows.len());
    let mut at = 0;
    while at < rows.len() {
        let merged = open_quote(&rows, at)
            .or_else(|| wrapped_secret(&rows, at))
            .or_else(|| hidden_end(&rows, at));
        if let Some((last, text)) = merged {
            // Looked at again as one row: the next secret can start in the last of them.
            rows[last] = Row::merged(&rows, at, last, text);
            at = last;
        } else {
            let row = &rows[at];
            out.push(format!("{}{}{}", row.before, row.redacted.text, row.after));
            at += 1;
        }
    }
    out.join("\n")
}

pub(super) const BEGIN: &str = "-----BEGIN";
pub(super) const END: &str = "-----END";
/// Characters that are looked through for the end of such a marker.
const MAX_MARKER_CHARS: usize = 80;

/// Where the marker at the start of `text` ends, when it is complete, and whether it belongs to a private key. It can be on
/// more than one row.
pub(super) fn key_marker(text: &str, marker: &str) -> (Option<usize>, bool) {
    let name = &text[marker.len()..];
    let limit = name
        .char_indices()
        .nth(MAX_MARKER_CHARS)
        .map_or(name.len(), |(at, _)| at);
    // The dashes of the next marker do not end this one.
    let end = name[..limit]
        .find("-----")
        .filter(|at| !name[*at..].starts_with(BEGIN) && !name[*at..].starts_with(END));
    let label: String = name[..end.unwrap_or(limit)]
        .chars()
        .filter(char::is_ascii_uppercase)
        .collect();
    (
        end.map(|end| marker.len() + end + 5),
        label.contains("PRIVATEKEY"),
    )
}

/// Where the last block of rows in `text` starts: after its last empty row.
pub(super) fn block_start(text: &str) -> usize {
    let mut start = 0;
    let mut at = 0;
    for row in text.split_inclusive('\n') {
        at += row.len();
        if is_empty(row) && at < text.len() {
            start = at;
        }
    }
    start
}

/// Whether a row holds nothing but key data.
fn is_key_row(row: &str) -> bool {
    let text = numbered_text(row);
    text.len() >= 8 && text.bytes().all(is_base64)
}

fn is_base64(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')
}

/// Where a private key block without its end stops: at the first empty row with no key data below it. Some formats have an
/// empty row between their headers and the data.
fn open_block_end(block: &str) -> usize {
    let mut at = 0;
    let mut empty = None;
    for row in block.split_inclusive('\n') {
        if is_empty(row) {
            empty = empty.or(Some(at));
        } else if let Some(stop) = empty.take()
            && !is_key_row(row)
        {
            // Without the line break before it.
            return stop - 1;
        }
        at += row.len();
    }
    empty.map_or(block.len(), |stop| stop - 1)
}

/// Hides private key blocks, also inside a frame, where the shared rule does not see one. A block without its end goes on
/// to [open_block_end]; one whose first rows have scrolled away starts after the last empty row before its end.
fn hide_key_blocks(plain: &str) -> String {
    let find = |marker: &str, from: usize| plain[from..].find(marker).map(|at| from + at);
    let mut out = String::with_capacity(plain.len());
    let mut at = 0;
    let mut next_begin = find(BEGIN, 0);
    let mut end = find(END, 0);
    while let Some(begin) = next_begin.or(end) {
        if let Some(end_at) = end
            && end_at <= begin
        {
            let (marker, private) = key_marker(&plain[end_at..], END);
            let after = end_at + marker.unwrap_or(END.len());
            if private {
                out.push_str(&plain[at..at + block_start(&plain[at..end_at])]);
                out.push(HIDDEN);
            } else {
                out.push_str(&plain[at..after]);
            }
            at = after;
            end = find(END, at);
            if next_begin.is_some_and(|begin| begin < at) {
                next_begin = find(BEGIN, at);
            }
            continue;
        }
        out.push_str(&plain[at..begin]);
        let (marker, private) = key_marker(&plain[begin..], BEGIN);
        if private {
            out.push(HIDDEN);
            at = match end {
                Some(end) => end + key_marker(&plain[end..], END).0.unwrap_or(END.len()),
                None => begin + open_block_end(&plain[begin..]),
            };
            end = find(END, at);
        } else {
            // Only the marker: the end of the block can be cut off, and the next END can belong to a key.
            at = begin + marker.unwrap_or(BEGIN.len());
            out.push_str(&plain[begin..at]);
            if end.is_some_and(|end| end < at) {
                end = find(END, at);
            }
        }
        next_begin = find(BEGIN, at);
    }
    out.push_str(&plain[at..]);
    out
}

/// The text of a row without its frame, and without the numbers and the marks a file view or a diff puts before it.
pub(super) fn numbered_text(row: &str) -> &str {
    let mut text = row.trim_matches(is_frame);
    loop {
        let after = text.trim_start_matches(|c: char| c.is_ascii_digit());
        let next = after.trim_start_matches(|c: char| is_frame(c) || is_mark(c) || c == ':');
        if next.len() == after.len() {
            return text;
        }
        text = next;
    }
}

/// The middle of a key that is longer than the screen has neither of its markers.
fn hide_base64_walls(text: &str) -> String {
    let is_wall_row = |row: &str| {
        let core = numbered_text(row);
        !core.is_empty() && core.bytes().all(is_base64)
    };
    let is_wall = |rows: &[&str]| {
        let count = |is: fn(&u8) -> bool| {
            rows.iter()
                .flat_map(|row| numbered_text(row).as_bytes())
                .filter(|b| is(b))
                .count()
        };
        let all = count(|_| true);
        // Base64 has about 40% of each case and 16% digits. A list of names has fewer capitals and digits.
        rows.len() >= MIN_WALL_ROWS
            && all >= MIN_WALL_CHARS.max(rows.len() * 20)
            && count(u8::is_ascii_uppercase) * 5 >= all
            && count(u8::is_ascii_lowercase) * 5 >= all
            && count(u8::is_ascii_digit) * 20 >= all
    };
    let rows: Vec<&str> = text.split('\n').collect();
    rows.chunk_by(|a, b| is_wall_row(a) == is_wall_row(b))
        .map(|rows| {
            if rows.first().is_some_and(|row| is_wall_row(row)) && is_wall(rows) {
                replacement().to_owned()
            } else {
                rows.join("\n")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where the quoted value of a credential starts that does not end in `row` (`name="...`, `"name": "...`), and its quote.
pub(super) fn open_secret_quote(row: &str) -> Option<(usize, char)> {
    ['"', '\''].into_iter().find_map(|quote| {
        let at = row.rfind(quote)?;
        let before = row[..at].trim_end_matches('\\').trim_end();
        // The end of a value that is hidden already.
        if before
            .strip_suffix(replacement())
            .is_some_and(|value| value.ends_with(quote))
        {
            return None;
        }
        // Its name can be hidden with a value before it.
        if before
            .trim_end_matches(['=', ':', ' '])
            .ends_with(replacement())
        {
            return Some((at + 1, quote));
        }
        let name = before
            .strip_suffix(['=', ':'])?
            .trim_end()
            .trim_end_matches(['"', '\'', '\\'])
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
            .next()?;
        is_secret_name(name).then_some((at + 1, quote))
    })
}

/// A quoted value that starts in row `first`: hidden up to its closing quote, or to the end of the block.
fn open_quote(rows: &[Row<'_>], first: usize) -> Option<(usize, String)> {
    let core = &rows[first].core;
    let Some((value, quote)) = open_secret_quote(core) else {
        // The name can be broken itself. Joined first, then looked at again.
        let next = rows.get(first + 1).filter(|next| {
            !core.is_empty() && !next.core.is_empty() && open_secret_quote(&next.core).is_none()
        })?;
        let joined = [&**core, &*next.core].concat();
        return open_secret_quote(&joined).map(|_| (first + 1, joined));
    };
    if rows.get(first + 1).is_none_or(|row| row.core.is_empty()) && core[value..] == *replacement()
    {
        return None;
    }
    let head = shared_rules(&core[..value]);
    let mut last = first;
    for (at, row) in rows.iter().enumerate().skip(first + 1) {
        if row.core.is_empty() {
            break;
        }
        last = at;
        if let Some(close) = row.core.find(quote) {
            let tail = &row.core[close..];
            return Some((last, format!("{head}{}{tail}", replacement())));
        }
    }
    Some((last, format!("{head}{}", replacement())))
}

/// Something hidden reaches the end of row `first`: the first word of the next row can be the rest of it.
fn hidden_end(rows: &[Row<'_>], first: usize) -> Option<(usize, String)> {
    let row = &rows[first];
    let next = rows.get(first + 1)?;
    // The name of a credential can be hidden with a value before it. Then its `=` is all that is left of it.
    let end = row
        .redacted
        .text
        .trim_end_matches([' ', '=', ':', '"', '\'']);
    if !row.open_end || next.core.is_empty() || !end.ends_with(replacement()) {
        return None;
    }
    let rest = next
        .core
        .split_once(char::is_whitespace)
        .map_or("", |(_, rest)| rest.trim_start());
    let gap = if rest.is_empty() { "" } else { " " };
    Some((first + 1, format!("{end}{gap}{rest}")))
}

/// A secret that starts in row `first` and goes on below: the last row it reaches and the text to show for all of them.
/// The first break is inside a word, or at the space between a name and its value; later ones are inside the value.
fn wrapped_secret(rows: &[Row<'_>], first: usize) -> Option<(usize, String)> {
    let has_mark = rows.get(first + 1).is_some_and(|row| row.marked.is_some());
    let (last, joined) = [Joint::Word, Joint::Space, Joint::WordWithMark]
        .into_iter()
        .filter(|joint| has_mark || *joint != Joint::WordWithMark)
        .filter_map(|joint| grow(rows, first, joint))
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

/// Whether a word that came from row `first` can go on from row `last` to the next: every row between has to be a part of
/// it. The second row may also hold the end of a broken name and the start of its value.
fn goes_on(rows: &[Row<'_>], first: usize, last: usize, joint: Joint) -> bool {
    let (Some(from), Some(to)) = (rows.get(last), rows.get(last + 1)) else {
        return false;
    };
    let anchor = if joint == Joint::Space {
        first + 1
    } else {
        first
    };
    let edge = rows.get(anchor).map_or(0, |row| row.end.0);
    !from.core.is_empty()
        && !to.core.is_empty()
        && (last == first || ((from.is_one_word() || last == first + 1) && from.may_go_on(edge)))
}

/// The last row to join in order to find a secret that starts in row `first`. `None`: a token starts there that is too long to
/// be looked through.
fn find_end(rows: &[Row<'_>], first: usize, joint: Joint) -> Option<usize> {
    let mut near = first;
    while near < first + MAX_FIND_ROWS && goes_on(rows, first, near, joint) {
        near += 1;
    }
    // Joined, because the break can be inside these three characters.
    if !joined(&rows[first..rows.len().min(first + 2)], joint).contains("eyJ") {
        return Some(near);
    }
    // The rule needs the two dots of such a token, and some characters after the second one. The token is the last word of
    // the row it starts in and the first word of every row below.
    let mut run = String::new();
    let mut last = first;
    loop {
        let core = rows[last].text(joint);
        let more = goes_on(rows, first, last, joint);
        let tail = core.rsplit_once(char::is_whitespace).map(|(_, tail)| tail);
        let head = core.split(char::is_whitespace).next();
        if last == first + 1 && joint == Joint::Space {
            run.clear();
        }
        run.push_str(
            head.filter(|_| last > first || tail.is_none())
                .unwrap_or_default(),
        );
        let is_complete = |run: &str| {
            run.find("eyJ")
                .is_some_and(|start| run[start..].matches('.').nth(1).is_some())
        };
        let mut found = is_complete(&run);
        if let Some(tail) = tail.filter(|_| !found) {
            run.clear();
            run.push_str(tail);
            found = is_complete(&run);
        }
        if found {
            return Some(near.max(last + usize::from(more)));
        }
        if !more {
            return Some(near);
        }
        if run.len() > MAX_TOKEN_BYTES {
            return None;
        }
        last += 1;
    }
}

fn grow(rows: &[Row<'_>], first: usize, joint: Joint) -> Option<(usize, String)> {
    let Some(find_end) = find_end(rows, first, joint) else {
        let start = joined(&rows[first..=first + 1], joint);
        let head = shared_rules(&start[..start.find("eyJ")?]);
        let last = (first + 1..)
            .find(|last| !goes_on(rows, first, *last, joint))
            .unwrap_or(first + 1);
        return Some((last, format!("{head}{}", replacement())));
    };
    // Windows of 2, 3, 5, 9 ... rows, then all of them: a rule may need a part that comes late.
    let mut size = 1;
    let (mut last, mut found) = loop {
        let last = find_end.min(first + size);
        if last == first {
            return None;
        }
        if let Some(joined) = crosses(&rows[first..=last], joint) {
            break (last, joined);
        }
        if last == find_end {
            return None;
        }
        size *= 2;
    };
    for _ in 0..MAX_STEPS {
        if !goes_on(rows, first, last, joint) {
            return Some((last, found));
        }
        let joined = shared_rules(&joined(&rows[first..=last + 1], joint));
        // Goes on only while the next row is swallowed too.
        if visible(&joined) >= visible(&found) + visible(&rows[last + 1].redacted.text) {
            return Some((last, found));
        }
        last += 1;
        found = joined;
    }
    while goes_on(rows, first, last, joint) {
        last += 1;
    }
    Some((last, found))
}

/// The redacted rows as one text, when that hides more than each row alone and also more than the rows below the first one
/// do without it: a row that has no part in a secret must not take away the edge that shows where it starts.
fn crosses(window: &[Row<'_>], joint: Joint) -> Option<String> {
    let joined = shared_rules(&joined(window, joint));
    let apart = join(
        window.iter().map(|row| row.redacted.text.as_str()),
        joint.gap(),
    );
    if visible(&joined) >= visible(&apart) {
        return None;
    }
    let below = shared_rules(&join(window[1..].iter().map(|row| row.text(joint)), ""));
    (visible(&joined) < visible(&window[0].redacted.text) + visible(&below)).then_some(joined)
}

/// The text of the rows as one. The marks before the first one never belong to a secret that starts in it.
fn joined(rows: &[Row<'_>], joint: Joint) -> String {
    let texts = rows.iter().enumerate().map(|(n, row)| match n {
        0 => &*row.core,
        _ => row.text(joint),
    });
    join(texts, joint.gap())
}

/// The rows as one text, with `gap` at the first break only.
fn join<'a>(mut rows: impl Iterator<Item = &'a str>, gap: &str) -> String {
    let mut out = rows.next().unwrap_or_default().to_owned();
    out.push_str(gap);
    out.extend(rows);
    out
}

/// How many characters are shown, markers and spaces left out.
pub(super) fn visible(text: &str) -> usize {
    text.replace(replacement(), "")
        .chars()
        .filter(|c| !c.is_whitespace())
        .count()
}

/// Whether what the row hides on its own is also hidden in `joined`: joined to its neighbour, a secret can lose the edge
/// a rule needs. Without a clear answer it is not.
fn still_hidden(row: &Row<'_>, joined: &str) -> bool {
    if !row.redacted.touched || row.core == row.redacted.text {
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
