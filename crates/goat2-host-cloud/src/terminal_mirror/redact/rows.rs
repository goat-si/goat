//! Secrets that a terminal shows on more than one row.
//!
//! Rows are joined again before the shared rules look at them, without their frames and padding. A program may use any part
//! of the terminal's width and may break a word at a hyphen, so the length of a row never rules out that a secret goes on in
//! the next one. The price: a secret that ends its row can take the first word of the next row with it.

use std::borrow::Cow;

use goat2_secret_redaction::{is_secret_name, redact_text, replacement};

use super::Redacted;
use super::plain::GAP;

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

/// One row, or several that were joined: the text without frame and padding, and the column where it ends.
struct Row<'a> {
    before: &'a str,
    core: Cow<'a, str>,
    after: &'a str,
    end: usize,
    redacted: Redacted,
    /// Something hidden at the end of this row may go on in the next. False when it came from the rows above and stopped
    /// before their edge.
    open_end: bool,
}

impl<'a> Row<'a> {
    fn of(row: &'a str) -> Self {
        let start = row.len() - row.trim_start_matches(is_frame).len();
        let end = row.trim_end_matches(is_frame).len().max(start);
        let core = &row[start..end];
        Self {
            before: &row[..start],
            core: Cow::Borrowed(core),
            after: &row[end..],
            end: row[..end].chars().map(cells).sum(),
            redacted: Redacted::of(core),
            open_end: true,
        }
    }

    /// Rows `first` to `last` as one, showing `text`.
    fn merged(rows: &[Self], first: usize, last: usize, text: String) -> Self {
        let (from, to) = (&rows[first], &rows[last]);
        let edge = rows[last.saturating_sub(1)].end;
        Self {
            before: from.before,
            core: Cow::Owned(text.clone()),
            after: to.after,
            end: to.end,
            redacted: Redacted {
                text,
                touched: true,
            },
            open_end: !to.is_one_word() || to.may_go_on(edge) || names_a_value(&to.core),
        }
    }

    fn is_one_word(&self) -> bool {
        !self.core.is_empty() && !self.core.contains(char::is_whitespace)
    }

    /// Whether a word that fills this row may go on below, when the row it came from ended in column `edge`: a word that is
    /// broken by width ends every row but its last there, and a hyphen or a slash can end one earlier.
    fn may_go_on(&self, edge: usize) -> bool {
        self.end + 1 >= edge || self.core.ends_with(|c: char| c.is_ascii_punctuation())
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

/// Cells a character takes: two for the East Asian wide ranges.
fn cells(c: char) -> usize {
    let wide = matches!(
        u32::from(c),
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD
    );
    if wide { 2 } else { 1 }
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
    let mut rows: Vec<Row<'_>> = text.split('\n').map(Row::of).collect();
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

/// Hides private key blocks, also inside a frame, where the shared rule does not see one. A block without its end goes on
/// to the next empty row; one whose first rows have scrolled away starts after the last empty row before its end.
fn hide_key_blocks(plain: &str) -> String {
    const BEGIN: &str = "-----BEGIN ";
    const END: &str = "-----END ";
    let is_private = |marker: &str| {
        marker
            .lines()
            .next()
            .is_some_and(|row| row.contains("PRIVATE KEY"))
    };
    let is_empty = |row: &str| row.trim_matches(is_frame).is_empty();
    let after_marker = |text: &str, at: usize, marker: &str| {
        let name = at + marker.len();
        text[name..]
            .find("-----")
            .map_or(text.len(), |dashes| name + dashes + 5)
    };
    let mut out = String::with_capacity(plain.len());
    let mut rest = plain;
    loop {
        let begin = rest.find(BEGIN);
        let end = rest.find(END);
        match (begin, end) {
            (begin, Some(end)) if begin.is_none_or(|begin| end < begin) => {
                if is_private(&rest[end..]) {
                    let mut start = 0;
                    let mut row_at = 0;
                    for row in rest[..end].split_inclusive('\n') {
                        row_at += row.len();
                        if is_empty(row) && row_at < end {
                            start = row_at;
                        }
                    }
                    out.push_str(&rest[..start]);
                    out.push(HIDDEN);
                } else {
                    out.push_str(&rest[..after_marker(rest, end, END)]);
                }
                rest = &rest[after_marker(rest, end, END)..];
            }
            (Some(begin), _) => {
                out.push_str(&rest[..begin]);
                let block = &rest[begin..];
                let private = is_private(block);
                let stop = match block.find(END) {
                    Some(end) => after_marker(block, end, END),
                    None if private => block
                        .match_indices('\n')
                        .map(|(at, _)| at)
                        .find(|at| is_empty(block[at + 1..].split('\n').next().unwrap_or_default()))
                        .unwrap_or(block.len()),
                    None => block.len(),
                };
                // Something else that is cut short ends where the next block starts.
                let stop = match block[BEGIN.len()..].find(BEGIN) {
                    Some(next) if !private => stop.min(BEGIN.len() + next),
                    _ => stop,
                };
                if private {
                    out.push(HIDDEN);
                } else {
                    out.push_str(&block[..stop]);
                }
                rest = &block[stop..];
            }
            _ => {
                out.push_str(rest);
                return out;
            }
        }
    }
}

/// The text of a row without its frame, and without the number a file view puts before it.
fn numbered_text(row: &str) -> &str {
    let core = row.trim_matches(is_frame);
    let after = core.trim_start_matches(|c: char| c.is_ascii_digit());
    let text = after.trim_start_matches(|c: char| is_frame(c) || matches!(c, ':' | '→'));
    if after.len() < core.len() && text.len() < after.len() {
        text
    } else {
        core
    }
}

/// Decides for each move of the cursor to the right whether it is a space, or lies inside a secret and is nothing.
pub(super) fn resolve_gaps(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split(GAP);
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let last = out.rsplit(char::is_whitespace).next().unwrap_or_default();
        let next = part.split(char::is_whitespace).next().unwrap_or_default();
        let hidden = |text: &str| visible(text) - visible(&shared_rules(text));
        let crosses = !last.is_empty()
            && !next.is_empty()
            && hidden(&[last, next].concat()) > hidden(last) + hidden(next);
        if !crosses {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

/// The middle of a key that is longer than the screen has neither of its markers.
fn hide_base64_walls(text: &str) -> String {
    let is_wall_row = |row: &str| {
        let core = numbered_text(row);
        !core.is_empty()
            && core
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    };
    let is_wall = |rows: &[&str]| {
        let chars = || rows.iter().flat_map(|row| numbered_text(row).bytes());
        rows.len() >= MIN_WALL_ROWS
            && chars().count() >= MIN_WALL_CHARS.max(rows.len() * 20)
            && chars().any(|b| b.is_ascii_uppercase())
            && chars().any(|b| b.is_ascii_lowercase())
            && chars().any(|b| b.is_ascii_digit())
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
    let (last, joined) = ["", " "]
        .into_iter()
        .filter_map(|gap| grow(rows, first, gap))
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
fn goes_on(rows: &[Row<'_>], first: usize, last: usize, gap: &str) -> bool {
    let (Some(from), Some(to)) = (rows.get(last), rows.get(last + 1)) else {
        return false;
    };
    let anchor = if gap.is_empty() { first } else { first + 1 };
    let edge = rows.get(anchor).map_or(0, |row| row.end);
    !from.core.is_empty()
        && !to.core.is_empty()
        && (last == first || ((from.is_one_word() || last == first + 1) && from.may_go_on(edge)))
}

/// The last row to join in order to find a secret that starts in row `first`. `None`: a token starts there that is too long to
/// be looked through.
fn find_end(rows: &[Row<'_>], first: usize, gap: &str) -> Option<usize> {
    let mut near = first;
    while near < first + MAX_FIND_ROWS && goes_on(rows, first, near, gap) {
        near += 1;
    }
    // Joined, because the break can be inside these three characters.
    if !join(rows[first..].iter().take(2).map(|row| &*row.core), gap).contains("eyJ") {
        return Some(near);
    }
    // The rule needs the two dots of such a token, and some characters after the second one. The token is the last word of
    // the row it starts in and the first word of every row below.
    let mut run = String::new();
    let mut last = first;
    loop {
        let core = &rows[last].core;
        let more = goes_on(rows, first, last, gap);
        let tail = core.rsplit_once(char::is_whitespace).map(|(_, tail)| tail);
        let head = core.split(char::is_whitespace).next();
        if last == first + 1 && !gap.is_empty() {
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

fn grow(rows: &[Row<'_>], first: usize, gap: &str) -> Option<(usize, String)> {
    let Some(find_end) = find_end(rows, first, gap) else {
        let start = join(rows[first..=first + 1].iter().map(|row| &*row.core), gap);
        let head = shared_rules(&start[..start.find("eyJ")?]);
        let last = (first + 1..)
            .find(|last| !goes_on(rows, first, *last, gap))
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
        if let Some(joined) = crosses(&rows[first..=last], gap) {
            break (last, joined);
        }
        if last == find_end {
            return None;
        }
        size *= 2;
    };
    for _ in 0..MAX_STEPS {
        if !goes_on(rows, first, last, gap) {
            return Some((last, found));
        }
        let joined = shared_rules(&join(
            rows[first..=last + 1].iter().map(|row| &*row.core),
            gap,
        ));
        // Goes on only while the next row is swallowed too.
        if visible(&joined) >= visible(&found) + visible(&rows[last + 1].redacted.text) {
            return Some((last, found));
        }
        last += 1;
        found = joined;
    }
    while goes_on(rows, first, last, gap) {
        last += 1;
    }
    Some((last, found))
}

/// The redacted rows as one text, when that hides more than each row alone and the first row has a part in it.
fn crosses(window: &[Row<'_>], gap: &str) -> Option<String> {
    let joined = shared_rules(&join(window.iter().map(|row| &*row.core), gap));
    let apart = join(window.iter().map(|row| row.redacted.text.as_str()), gap);
    if visible(&joined) >= visible(&apart) {
        return None;
    }
    let below = shared_rules(&join(window[1..].iter().map(|row| &*row.core), ""));
    (joined != [window[0].redacted.text.as_str(), below.as_str()].join(gap)).then_some(joined)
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
