//! Secrets that a terminal shows on more than one row.
//!
//! Rows are joined again before the shared rules look at them, without their frames and padding. A program may use any part
//! of the terminal's width and may break a word at a hyphen, so the length of a row never rules out that a secret goes on in
//! the next one. The price: a secret that ends its row can take the first word of the next row with it.

use std::borrow::Cow;

use goat2_secret_redaction::{redact_text, replacement};

use super::Redacted;
use super::gutter::{READINGS, is_frame, is_mark, text_end, without_number};
use super::keys::{hide_base64_walls, hide_key_blocks};
use super::names::{is_name, is_token_start, names_a_value, open_secret_quote};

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
/// Joined rows that are looked at again for the next secret.
const MAX_JOINED_BYTES: usize = 2 * 1024;
/// A shorter part of a row is not looked for in the text it is joined to: it can be there by chance.
const MIN_OWN_BYTES: usize = 3;

/// What the shared rules hide in a row alone, in any reading.
fn own_secrets(row: &str) -> Vec<String> {
    let mut starts: Vec<usize> = READINGS.iter().map(|start_of| start_of(row)).collect();
    starts.dedup();
    let mut secrets = Vec::new();
    for start in starts {
        let text = &row[start.min(row.len())..];
        let shown = shared_rules(text);
        let mut parts = shown.split(replacement());
        // What stands between the parts that are still shown.
        let Some(mut rest) = parts.next().and_then(|head| text.strip_prefix(head)) else {
            continue;
        };
        for part in parts {
            let len = match rest.find(part) {
                Some(at) if !part.is_empty() => at,
                _ => rest.len(),
            };
            secrets.push(rest[..len].trim().to_owned());
            rest = rest.get(len + part.len()..).unwrap_or_default();
        }
    }
    secrets.retain(|secret| secret.len() >= MIN_OWN_BYTES && *secret != replacement());
    secrets
}

/// One row, or several that were joined: the text without frame and padding, and the column where it ends, at least and at
/// most: programs do not agree on the width of every character.
struct Row<'a> {
    before: Cow<'a, str>,
    core: Cow<'a, str>,
    /// The text with the mark before it, when there is one: it can belong to the text after all.
    marked: Option<&'a str>,
    after: &'a str,
    end: (usize, usize),
    redacted: Redacted,
    /// What is hidden in this row when it is looked at alone, in any reading. Joined to other rows, it can lose the name that
    /// a rule needs.
    own: Vec<String>,
    /// Something hidden at the end of this row may go on in the next. False when it came from the rows above and stopped
    /// before their edge.
    open_end: bool,
}

impl<'a> Row<'a> {
    fn of(row: &'a str, start: usize) -> Self {
        let end = text_end(row).max(start);
        let core = &row[start..end];
        // A row that was joined before is wider than the terminal. Only what follows the hidden part still tells its width.
        let shown = match row[..end].rfind(replacement()) {
            Some(at) if at + replacement().len() < end => &row[at + replacement().len()..end],
            _ => &row[..end],
        };
        let width = shown
            .chars()
            .map(cells)
            .fold((0, 0), |sum, width| (sum.0 + width.0, sum.1 + width.1));
        Self {
            before: Cow::Borrowed(&row[..start]),
            core: Cow::Borrowed(core),
            marked: row[..start]
                .trim_end()
                .char_indices()
                .next_back()
                .filter(|(_, c)| is_mark(*c))
                .map(|(mark, _)| &row[mark..end]),
            after: &row[end..],
            end: width,
            redacted: Redacted::of(core),
            own: own_secrets(&row[..end]),
            open_end: true,
        }
    }

    /// Rows `first` to `last` as one, showing `text`.
    fn merged(rows: &[Self], first: usize, last: usize, text: String) -> Self {
        let (from, to) = (&rows[first], &rows[last]);
        let edge = rows[last.saturating_sub(1)].end.0;
        Self {
            before: from.before.clone(),
            core: Cow::Owned(text.clone()),
            marked: None,
            after: to.after,
            end: to.end,
            redacted: Redacted::of(&text),
            own: Vec::new(),
            open_end: !to.is_one_word() || to.may_go_on(edge) || names_a_value(&to.core),
        }
    }

    /// Puts the front of a long joined text away, so that a long run of joined rows is not looked at again and again.
    fn settle(&mut self) {
        if self.core.len() <= MAX_JOINED_BYTES {
            return;
        }
        let kept = self.core.len() - MAX_JOINED_BYTES / 2;
        let space = self
            .core
            .char_indices()
            .take_while(|(at, _)| *at < kept)
            .filter(|(_, c)| c.is_whitespace())
            .last();
        if let Some((at, c)) = space {
            let rest = self.core[at + c.len_utf8()..].to_owned();
            self.before
                .to_mut()
                .push_str(&self.core[..at + c.len_utf8()]);
            self.redacted = Redacted::of(&rest);
            self.core = Cow::Owned(rest);
        }
    }

    fn text(&self, joint: Joint) -> &str {
        match self.marked {
            Some(marked) if joint == Joint::WordWithMark => marked,
            _ => &self.core,
        }
    }

    /// Whether the last word is a name without its value.
    fn ends_in_name(&self) -> bool {
        let word = self.core.split_whitespace().next_back().unwrap_or_default();
        word.ends_with(['=', ':']) || (!word.contains(['=', ':', '[']) && is_name(word))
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

/// What is between the first rows of a secret. Every later break is inside its value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joint {
    /// The first break is inside a word.
    Word,
    /// As before, and the mark before each row is a part of it.
    WordWithMark,
    /// The first break is at the space between a name and its value.
    Space,
    /// The first break is inside the name, and the second one at the space after it.
    NameAndSpace,
}

impl Joint {
    /// The row, counted from the first one, that the space is before.
    fn space_before(self) -> usize {
        match self {
            Self::Word | Self::WordWithMark => 0,
            Self::Space => 1,
            Self::NameAndSpace => 2,
        }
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

/// Whether row `at` starts with the name of a credential, which can be broken itself. Nothing from the row above goes on into
/// it, unless the name does.
fn starts_with_name(rows: &[Row<'_>], at: usize) -> bool {
    let first_word = |at: usize| {
        let mut words = without_number(&rows.get(at)?.core).split_whitespace();
        // Marks alone are no word, but the rest of an address can start with them.
        words.find(|word| word.contains(|c: char| c.is_ascii_alphanumeric()))
    };
    let Some(word) = first_word(at) else {
        return false;
    };
    // Or with an address, which can hold a password. One letter before its colon is the end of a broken scheme.
    let is_new = |word: &str| {
        let is_address = word.split_once(':').is_some_and(|(scheme, rest)| {
            scheme.bytes().filter(u8::is_ascii_alphabetic).count() > 1
                && (rest.starts_with("//") || rest == "/")
        });
        is_address || is_name(word) || is_token_start(word)
    };
    let is_start = is_new(word)
        || (!without_number(&rows[at].core).contains(char::is_whitespace)
            && first_word(at + 1)
                .is_some_and(|next| !is_new(next) && is_new(&[word, next].concat())));
    let above = at
        .checked_sub(1)
        .and_then(|above| rows[above].core.split_whitespace().next_back())
        .unwrap_or_default();
    // A break after an opening quote, or at a dash between two words that are a name together.
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let end = &above[above.trim_end_matches(is_part).len()..];
    let is_broken = ['"', '\'']
        .iter()
        .any(|quote| above.ends_with(*quote) && word.contains(*quote))
        || (!end.is_empty()
            && (end.ends_with(['_', '-']) || word.starts_with(['_', '-']))
            && is_name(&[end, word].concat()));
    is_start && !is_broken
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
    // A mark that touches the text can be a diff's (`-eyJ...`), belong to it (`--token`), or both (`---token`). Nothing in a
    // row tells which, so the text is read each way, and what one of them hides stays hidden.
    for (n, start_of) in READINGS.into_iter().enumerate() {
        let differs =
            |other: &fn(&str) -> usize| text.split('\n').any(|row| start_of(row) != other(row));
        if !READINGS[n + 1..].iter().all(differs) {
            continue;
        }
        // "basic" is also a plain word, and its rule takes any longer word after it for a credential, the name of a real one
        // included. So everything else is looked for first.
        if let Some(masked) = mask_basic(&text) {
            text = redact_pass(&masked, start_of)
                .replace(MASKED, "a")
                .replace(MASKED_UPPER, "A");
        }
        text = redact_pass(&text, start_of);
    }
    let shown = text.replace(HIDDEN, replacement());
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

fn redact_pass(text: &str, start_of: fn(&str) -> usize) -> String {
    let mut rows: Vec<Row<'_>> = text
        .split('\n')
        .map(|row| Row::of(row, start_of(row)))
        .collect();
    let mut out: Vec<String> = Vec::with_capacity(rows.len());
    let mut at = 0;
    while at < rows.len() {
        let merged = open_quote(&rows, at)
            .or_else(|| wrapped_secret(&rows, at))
            .or_else(|| hidden_end(&rows, at));
        if let Some((last, text)) = merged {
            let mut own = rows[at..=last].iter().flat_map(|row| &row.own);
            let text = if own.any(|secret| text.contains(secret.as_str())) {
                replacement().to_owned()
            } else {
                text
            };
            // Looked at again as one row: the next secret can start in the last of them.
            rows[last] = Row::merged(&rows, at, last, text);
            rows[last].settle();
            at = last;
        } else {
            let row = &rows[at];
            out.push(format!("{}{}{}", row.before, row.redacted.text, row.after));
            at += 1;
        }
    }
    out.join("\n")
}

/// A quoted value that starts in row `first`: hidden up to its closing quote, or to the end of the block.
fn open_quote(rows: &[Row<'_>], first: usize) -> Option<(usize, String)> {
    let core = &rows[first].core;
    let Some((value, quote)) = open_secret_quote(core) else {
        // The name can be broken itself. Joined first, then looked at again.
        let next = rows.get(first + 1).filter(|next| {
            !core.is_empty()
                && !next.core.is_empty()
                && open_secret_quote(&next.core).is_none()
                && !starts_with_name(rows, first + 1)
        })?;
        let joined = [&**core, &*next.core].concat();
        return open_secret_quote(&joined).map(|_| (first + 1, joined));
    };
    // A new credential does not belong to the value: its quote was only taken for an open one.
    let ends_before = |at: usize| {
        rows.get(at).is_none_or(|row| row.core.is_empty()) || starts_with_name(rows, at)
    };
    if ends_before(first + 1) && core[value..] == *replacement() {
        return None;
    }
    let head = shared_rules(&core[..value]);
    let mut last = first;
    while !ends_before(last + 1) {
        last += 1;
        let core = &rows[last].core;
        if let Some(close) = core.find(quote) {
            return Some((last, format!("{head}{}{}", replacement(), &core[close..])));
        }
    }
    Some((last, format!("{head}{}", replacement())))
}

/// Something hidden reaches the end of row `first`: the first word of the next row can be the rest of it.
fn hidden_end(rows: &[Row<'_>], first: usize) -> Option<(usize, String)> {
    let row = &rows[first];
    let next = rows.get(first + 1)?;
    // The name of a credential can be hidden with a value before it. Then its `=` is all that is left of it. A quote after
    // it closes the value, so nothing goes on below.
    let end = row.redacted.text.trim_end_matches([' ', '=', ':']);
    if starts_with_name(rows, first + 1) {
        return None;
    }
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
    let (last, joined) = [Joint::Word, Joint::Space, Joint::NameAndSpace]
        .into_iter()
        .filter_map(|joint| grow(rows, first, joint))
        .max_by_key(|(last, joined)| (*last, std::cmp::Reverse(visible(joined))))
        .or_else(|| {
            let mut below = rows[first + 1..].iter().take(MAX_FIND_ROWS);
            below.find_map(|row| row.marked)?;
            grow(rows, first, Joint::WordWithMark)
        })?;
    Some((last, joined))
}

/// Whether a word that came from row `first` can go on from row `last` to the next: every row between has to be a part of
/// it. The second row may also hold the end of a broken name and the start of its value.
fn goes_on(rows: &[Row<'_>], first: usize, last: usize, joint: Joint) -> bool {
    let (Some(from), Some(to)) = (rows.get(last), rows.get(last + 1)) else {
        return false;
    };
    // The first row of the value, whose width the others are compared with.
    let anchor = first + joint.space_before();
    let edge = rows.get(anchor).map_or(0, |row| row.end.0);
    !from.core.is_empty()
        && !to.core.is_empty()
        // Right after a name, the next word can be its value whatever it looks like.
        && (from.ends_in_name() || !starts_with_name(rows, last + 1))
        && (last == first
            || ((from.is_one_word() || last == first + 1)
                && (last < anchor || from.may_go_on(edge))))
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
        if last > first && last == first + joint.space_before() {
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
            // Without the rows at its end that have no part in it: they can hold the start of something else.
            let (mut last, mut joined) = (last, joined);
            while last > first + 1 && joined.ends_with(rows[last].text(joint)) {
                let Some(shorter) = crosses(&rows[first..last], joint) else {
                    break;
                };
                (last, joined) = (last - 1, shorter);
            }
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
        joint.space_before(),
    );
    if visible(&joined) >= visible(&apart) {
        return None;
    }
    let below = shared_rules(&join(
        window[1..].iter().map(|row| row.text(joint)),
        joint.space_before().saturating_sub(1),
    ));
    (visible(&joined) < visible(&window[0].redacted.text) + visible(&below)).then_some(joined)
}

/// The text of the rows as one. The marks before the first one never belong to a secret that starts in it.
fn joined(rows: &[Row<'_>], joint: Joint) -> String {
    let texts = rows.iter().enumerate().map(|(n, row)| match n {
        0 => &*row.core,
        _ => row.text(joint),
    });
    join(texts, joint.space_before())
}

/// The rows as one text, with a space before row `space_before`, or without one when that is 0.
fn join<'a>(rows: impl Iterator<Item = &'a str>, space_before: usize) -> String {
    let mut out = String::new();
    for (n, row) in rows.enumerate() {
        if n > 0 && n == space_before {
            out.push(' ');
        }
        out.push_str(row);
    }
    out
}

/// How many characters are shown, markers and spaces left out.
pub(super) fn visible(text: &str) -> usize {
    text.replace(replacement(), "")
        .chars()
        .filter(|c| !c.is_whitespace())
        .count()
}
