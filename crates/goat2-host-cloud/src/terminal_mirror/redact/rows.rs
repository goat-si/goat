//! Secrets that a terminal shows on more than one row.
//!
//! Nothing in a row tells for certain where its text starts, or whether it goes on in the next one. So the shared rules look
//! at each row alone and joined to the rows below it, in every reading. They always see the original text, and each finding
//! only marks characters of it as hidden. So no reading can take away what another one needs or show what another one hides.
//! The price: a secret that ends its row takes the first word of the next row with it.

use std::ops::Range;

use goat2_secret_redaction::{
    SecretMatchScope, find_first_live_secret_offset, find_first_secret_match, max_live_secret_len,
    redact_text, redact_text_with_replacement, replacement,
};

use super::Redacted;
use super::gutter::{READINGS, is_frame, is_mark, text_end};
use super::keys::wall_rows;
use super::names::{is_header, open_secret_quote};

/// Stands for a secret in the output of the shared rules, to tell where it was. A Unicode noncharacter: no text holds one,
/// because [super::plain] drops it.
const FOUND: &str = "\u{FDD1}";
/// How many rows are joined to find a secret. A rule knows one by its first characters, and the rest is followed row by row.
const MAX_FIND_ROWS: usize = 8;
/// Rows in which the name of a credential can be broken.
const MAX_NAME_ROWS: usize = 3;
/// A token that starts with `eyJ` and is not complete is one from this length on.
const MIN_OPEN_TOKEN: usize = 20;
/// How much text is searched at first for the next secret.
const MIN_SEARCH_BYTES: usize = 128;
/// A longer number before a row can be the rest of a secret, and not only a line number.
const MAX_LINE_NUMBER: usize = 4;

/// One row of the text, without its line break.
struct Row<'a> {
    text: &'a str,
    /// Where it is in the whole text.
    at: usize,
    /// Where its own text starts, for each of [READINGS], and where it ends.
    starts: [usize; READINGS.len()],
    end: usize,
    /// The column where it ends, at least and at most: programs do not agree on the width of every character.
    width: (usize, usize),
}

impl<'a> Row<'a> {
    fn of(text: &'a str, at: usize) -> Self {
        let end = text_end(text);
        Self {
            text,
            at,
            starts: READINGS.map(|start_of| start_of(&text[..end])),
            end,
            width: width(&text[..end]),
        }
    }

    fn core(&self, reading: usize) -> &'a str {
        &self.text[self.starts[reading]..self.end]
    }

    /// In the last reading, which leaves a mark that stands alone, except that of a quote or a comment.
    fn is_empty(&self) -> bool {
        self.starts[READINGS.len() - 1] == self.end
    }

    /// Whether it starts with a field of its own, as the next header does.
    fn starts_field(&self) -> bool {
        let is_name = |name: &str| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        self.starts.iter().any(|start| {
            let word = self.text[*start..self.end].split_whitespace().next();
            word.and_then(|word| word.strip_suffix(':'))
                .is_some_and(is_name)
        })
    }

    fn is_header(&self) -> bool {
        let mut starts = self.starts.iter();
        starts.any(|start| is_header(&self.text[*start..self.end]))
    }

    fn is_one_word(&self, reading: usize) -> bool {
        !self.core(reading).contains(char::is_whitespace)
    }

    /// Whether a secret can go on from this row to `next`, when a row it is on ends in column `edge`: then the first word of
    /// `next` had no room here.
    fn may_go_on(&self, next: &Row<'_>, reading: usize, edge: usize) -> bool {
        let word = next.core(reading).split_whitespace().next();
        !self.is_empty()
            && !next.is_empty()
            && self.width.1 + 1 + word.map_or(0, |word| width(word).1) >= edge
    }
}

/// Cells the text takes, at least and at most. Only ASCII, frames, CJK and Korean syllables are certain: a mark can join the
/// character before it, and so can a picture.
fn width(text: &str) -> (usize, usize) {
    text.chars().fold((0, 0), |(least, most), c| {
        let wide = matches!(
            u32::from(c),
            0x2E80..=0x3029 | 0x3030..=0x3098 | 0x309B..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFF01..=0xFF60
                | 0x20000..=0x3FFFD
        );
        match c {
            c if c.is_ascii() || is_frame(c) => (least + 1, most + 1),
            _ if wide => (least + 2, most + 2),
            _ => (least, most + 2),
        }
    })
}

/// Where a space is put when rows are joined: nowhere, or between a name and its value. The name can be broken itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joint {
    Word,
    SpaceBefore(usize),
}

const JOINTS: [Joint; 3] = [Joint::Word, Joint::SpaceBefore(1), Joint::SpaceBefore(2)];

/// Which of [READINGS] some joined rows are read in. The first one can have a gutter that the rows below it do not have, when the
/// terminal broke the row.
#[derive(Clone, Copy)]
struct Reading {
    first: usize,
    below: usize,
}

impl Reading {
    /// For the row that is `n` below the first one.
    fn of(self, n: usize) -> usize {
        if n == 0 { self.first } else { self.below }
    }
}

struct Screen<'a> {
    rows: Vec<Row<'a>>,
    /// For each byte of the text.
    hidden: Vec<bool>,
    /// For each row that ends in a secret: the widest row that secret is on so far. The smallest one, when there are more.
    open: Vec<Option<usize>>,
    /// The bytes of private key blocks, whose end is certain.
    keys: &'a [bool],
    /// For each row: a header is on it, so the next field starts something new.
    header: Vec<bool>,
}

fn rows(text: &str) -> Vec<Row<'_>> {
    let mut at = 0;
    text.split('\n')
        .map(|row| {
            let row = Row::of(row, at);
            at += row.text.len() + 1;
            row
        })
        .collect()
}

/// Applies the shared rules to `text`, across its rows. The answer tells for each byte whether it is hidden, together with
/// what is found already: known values and private keys.
pub(super) fn hidden(text: &str, known: &[Range<usize>], keys: &[bool]) -> Vec<bool> {
    let rows = rows(text);
    let mut screen = Screen {
        hidden: keys.to_vec(),
        open: vec![None; rows.len()],
        keys,
        header: vec![false; rows.len()],
        rows,
    };
    for found in known.iter().cloned().chain(secrets(text)) {
        screen.hidden[found].fill(true);
    }
    for first in 0..screen.rows.len() {
        screen.look_from(first);
    }
    for n in wall_rows(text) {
        let row = &screen.rows[n];
        screen.hidden[row.at..row.at + row.end].fill(true);
    }
    screen.follow();
    screen.hidden
}

/// `text` without its hidden bytes.
pub(super) fn shown(text: &str, hidden: &[bool]) -> Redacted {
    // Last, the whole text: another part of the process may have registered a value that no single row shows.
    let shown = redact_text(&with_markers(&rows(text), hidden));
    Redacted {
        touched: hidden.contains(&true) || shown.contains(replacement()) || shown != text,
        text: shown,
    }
}

impl Screen<'_> {
    /// Looks for secrets that start in row `first`.
    fn look_from(&mut self, first: usize) {
        if self.rows[first].is_empty() {
            return;
        }
        let readings = (0..READINGS.len()).flat_map(|below| {
            let same = Reading {
                first: below,
                below,
            };
            [same, Reading { first: 0, below }]
        });
        // Where the rows start in the readings so far: another one with the same starts finds the same.
        let mut seen: Vec<Vec<usize>> = Vec::new();
        for reading in readings {
            let count = self.count_from(first, reading.below);
            let window = self.rows[first..first + count].iter().enumerate();
            let starts = window.map(|(n, row)| row.starts[reading.of(n)]).collect();
            if seen.contains(&starts) {
                continue;
            }
            seen.push(starts);
            for size in 1..=count {
                for joint in JOINTS {
                    if !matches!(joint, Joint::SpaceBefore(row) if row >= size) {
                        self.look_at(first, size, reading, joint);
                    }
                }
            }
        }
    }

    /// How many rows from `first` on can hold one secret. Every row between the first and the last is one word, as the middle of
    /// a secret is. Only the second one can also hold the end of a broken name.
    fn count_from(&self, first: usize, reading: usize) -> usize {
        let mut count = 1;
        let mut edge = self.rows[first].width.0;
        while count < MAX_FIND_ROWS
            && let Some(next) = self.rows.get(first + count)
            && let last = &self.rows[first + count - 1]
            && (count <= 2 || last.is_one_word(reading))
            && last.may_go_on(next, reading, edge)
        {
            edge = edge.max(next.width.0);
            count += 1;
        }
        count
    }

    /// Looks at `size` rows as one text.
    fn look_at(&mut self, first: usize, size: usize, reading: Reading, joint: Joint) {
        let mut text = String::new();
        // Where each row starts in it.
        let mut places = Vec::with_capacity(size);
        for (n, row) in self.rows[first..first + size].iter().enumerate() {
            if joint == Joint::SpaceBefore(n) {
                text.push(' ');
            }
            places.push(text.len());
            text.push_str(row.core(reading.of(n)));
        }
        // The next field after a header is not a part of it.
        let rows = &self.rows[first..first + size];
        let is_after_header = |n: usize| {
            (0..n).any(|from| rows[from].is_header() || is_header(&text[places[from]..places[n]]))
        };
        if (1..size).any(|n| rows[n].starts_field() && is_after_header(n)) {
            return;
        }
        let mut found = secrets(&text);
        found.extend(open_token(&text));
        for part in found {
            self.hide(first, &places, reading, part);
        }
        if size > MAX_NAME_ROWS {
            return;
        }
        if let Some((value, quote)) = open_secret_quote(&text) {
            self.hide(first, &places, reading, value..text.len());
            self.hide_to_quote(first + size, reading.below, quote);
        }
        if is_header(&text) && (size == 1 || !is_header(self.rows[first].core(reading.first))) {
            self.hide_header_rows(first, size, reading.below);
        }
    }

    /// Hides a part of the joined text of the rows from `first` on, which start at `places` in it.
    fn hide(&mut self, first: usize, places: &[usize], reading: Reading, part: Range<usize>) {
        let mut edge = 0;
        for (n, place) in (first..).zip(places) {
            let row = &self.rows[n];
            let start = row.starts[reading.of(n - first)];
            let core = &row.text[start..row.end];
            let from = part.start.saturating_sub(*place).min(core.len());
            let to = part.end.saturating_sub(*place).min(core.len());
            if from >= to {
                continue;
            }
            self.hidden[row.at + start + from..row.at + start + to].fill(true);
            edge = edge.max(row.width.0);
            // A rule can leave out the last sign of a value that goes on below. A quote or a bracket ends it.
            let is_open = |c: char| c.is_ascii_punctuation() && !"\"'`,;)]}>".contains(c);
            if core[to..].chars().all(is_open) && !self.ends_in_key(n) {
                self.open[n] = Some(self.open[n].map_or(edge, |other| other.min(edge)));
            }
        }
    }

    /// Hides the rest of a quoted value: up to its closing quote, or to the end of the block.
    fn hide_to_quote(&mut self, from: usize, reading: usize, quote: char) {
        for row in self.rows[from..].iter().take_while(|row| !row.is_empty()) {
            let start = row.at + row.starts[reading];
            let close = row.core(reading).find(quote);
            let end = close.map_or(row.at + row.end, |close| start + close);
            self.hidden[start..end].fill(true);
            if close.is_some() {
                break;
            }
        }
    }

    /// Hides the rows that a header goes on to, which starts in row `first` and is known after `size` rows.
    fn hide_header_rows(&mut self, first: usize, size: usize, reading: usize) {
        let mut edge = 0;
        self.header[first..first + size].fill(true);
        for n in first + 1..self.rows.len() {
            let (last, next) = (&self.rows[n - 1], &self.rows[n]);
            edge = edge.max(last.width.0);
            if n < first + size {
                continue;
            }
            if !last.may_go_on(next, reading, edge) || next.starts_field() {
                break;
            }
            self.hidden[next.at + next.starts[reading]..next.at + next.end].fill(true);
            self.header[n] = true;
        }
    }

    /// Whether row `n` ends in a private key block. Nothing goes on after one.
    fn ends_in_key(&self, n: usize) -> bool {
        let row = &self.rows[n];
        row.end > 0 && self.keys[row.at + row.end - 1]
    }

    /// Hides the first word below every row that ends in a secret, and goes on while that word is all of its row.
    fn follow(&mut self) {
        for n in 1..self.rows.len() {
            let Some(edge) = self.open[n - 1] else {
                continue;
            };
            let (last, next) = (&self.rows[n - 1], &self.rows[n]);
            if (self.header[n - 1] && next.starts_field())
                || !(0..READINGS.len()).any(|reading| last.may_go_on(next, reading, edge))
            {
                continue;
            }
            for start in next.starts {
                let text = &next.text[start..next.end];
                let ends = |c: char| c.is_whitespace() || matches!(c, '"' | '\'');
                let len = text.find(ends).unwrap_or(text.len());
                let is_gutter = text[..len].chars().all(is_mark)
                    || (len <= MAX_LINE_NUMBER && text[..len].bytes().all(|b| b.is_ascii_digit()));
                if len < text.len() && is_gutter {
                    continue;
                }
                self.hidden[next.at + start..next.at + start + len].fill(true);
                if len == text.len() && !self.ends_in_key(n) {
                    let edge = edge.max(next.width.0);
                    self.open[n] = Some(self.open[n].map_or(edge, |other| other.min(edge)));
                }
            }
        }
    }
}

/// The text with a marker for every hidden part. One that goes on in the next row is shown once, on one row.
fn with_markers(rows: &[Row<'_>], is_hidden: &[bool]) -> String {
    let mut out = String::with_capacity(is_hidden.len());
    // What follows a hidden part at the end of a row, until it is known whether that goes on.
    let mut pending: Option<&str> = None;
    for (n, row) in rows.iter().enumerate() {
        let next = row.at + row.text.len();
        if pending.is_some()
            && row.end == 0
            && is_hidden[row.at - 1]
            && is_hidden.get(next) == Some(&true)
        {
            // An empty row inside a private key block or a known value.
            continue;
        }
        let hidden = &is_hidden[row.at..row.at + row.end];
        let run = |at: usize| {
            hidden[at..]
                .iter()
                .take_while(|other| **other == hidden[at])
                .count()
        };
        let start = hidden
            .iter()
            .position(|hidden| *hidden)
            .filter(|start| pending.is_some() && row.starts.iter().any(|own| start <= own));
        let mut at = 0;
        if let Some(start) = start {
            at = start + run(start);
        } else {
            out.push_str(pending.unwrap_or_default());
            if n > 0 {
                out.push('\n');
            }
        }
        while at < row.end {
            let len = run(at);
            out.push_str(if hidden[at] {
                replacement()
            } else {
                &row.text[at..at + len]
            });
            at += len;
        }
        let after = &row.text[row.end..];
        pending = hidden.last().is_some_and(|hidden| *hidden).then_some(after);
        if pending.is_none() {
            out.push_str(after);
        }
    }
    out.push_str(pending.unwrap_or_default());
    out
}

/// What the shared rules hide in `text`.
fn secrets(text: &str) -> Vec<Range<usize>> {
    let mut found = found_in(text, text);
    // "basic" is also a plain word, and its rule takes any longer word after it for a credential, the name of a real one
    // included. So everything else is looked for without it too.
    let lower = text.to_ascii_lowercase();
    let mut masked = None;
    if lower.contains("basic") {
        let mut without = text.to_owned();
        for (at, _) in lower.match_indices("basic") {
            without.replace_range(at..=at, "_");
        }
        found.extend(found_in(&without, text));
        masked = Some(without);
    }
    if find_first_live_secret_offset(text.as_bytes()).is_some() {
        found.extend(secrets_beside_live(text));
        for text in [Some(text), masked.as_deref()].into_iter().flatten() {
            found.extend(found_in(&without_live(text), text));
        }
    }
    found
}

/// `text` with letters of the live values in it in the other case, so that the shared rules do not see those values, only what
/// they are a part of: most rules know a name in any case.
fn without_live(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut from = 0;
    while let Some(at) = find_first_live_secret_offset(&bytes[from..]) {
        let start = from + at;
        let end = bytes.len().min(start + max_live_secret_len());
        let value = bytes[start..end].to_vec();
        let is_live = |bytes: &[u8]| find_first_live_secret_offset(bytes) == Some(0);
        for n in start..end {
            if bytes[n].is_ascii_alphabetic() {
                bytes[n] ^= 0x20;
                if !is_live(&bytes[start..end]) {
                    break;
                }
            }
        }
        if is_live(&bytes[start..end]) {
            // It has no letters, so it is no name either.
            bytes[start..end].copy_from_slice(&value);
        }
        from = start + 1;
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())
}

/// What the shared rules find in `text` when they do not look for the live values of this process. Those come first and can be a
/// part of a name: a database's password is often `postgres`. It takes one secret after the other and can miss one that overlaps
/// another. [without_live] finds those, but not a token whose first letters are such a value, because they count in their case.
fn secrets_beside_live(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    let mut size = MIN_SEARCH_BYTES;
    while from < text.len() {
        // Every search goes through all of its text for each rule, so it gets no more than it needs.
        let to = text.ceil_char_boundary(from + size);
        match find_first_secret_match(&text[from..to], SecretMatchScope::AllText) {
            Some(secret) if from + secret.end < to || to == text.len() => {
                found.push(from + secret.start..from + secret.end);
                from = text.ceil_char_boundary(from + secret.end.max(1));
                size = MIN_SEARCH_BYTES;
            }
            _ if to == text.len() => break,
            _ => size *= 2,
        }
    }
    found
}

/// Where the shared rules put their markers in `text`, which is as long as `original`. What is not certain counts as hidden.
fn found_in(text: &str, original: &str) -> Vec<Range<usize>> {
    let out = redact_text_with_replacement(text, FOUND);
    if out == text {
        return Vec::new();
    }
    // Some rules put quotes or a space around a marker.
    let is_edge = |c: char| c.is_whitespace() || matches!(c, '"' | '\'');
    let mut kept: Vec<&str> = out.split(FOUND).collect();
    let last = kept.len() - 1;
    for (n, part) in kept.iter_mut().enumerate() {
        if n > 0 {
            *part = part.trim_start_matches(is_edge);
        }
        if n < last {
            *part = part.trim_end_matches(is_edge);
        }
    }
    let (head, tail) = (kept[0], kept[last]);
    let end = text.len().saturating_sub(tail.len());
    if last == 0 || !text.starts_with(head) || !text.ends_with(tail) || head.len() > end {
        return std::iter::once(0..text.len()).collect();
    }
    let all = || std::iter::once(head.len()..end).collect();
    // The first place and the last place where each kept part can be. Its real place is between them.
    let middle = &kept[1..last];
    let mut firsts = Vec::with_capacity(middle.len());
    let mut from = head.len();
    for part in middle {
        let Some(at) = text[from..end].find(part) else {
            return all();
        };
        firsts.push(from + at);
        from += at + part.len();
    }
    let mut hidden = Vec::with_capacity(kept.len());
    let (mut to, mut hidden_to) = (end, end);
    for (part, first) in middle.iter().zip(firsts).rev() {
        let Some(at) = text[head.len()..to].rfind(part) else {
            return all();
        };
        to = head.len() + at;
        if to == first && !part.is_empty() {
            hidden.push(to + part.len()..hidden_to);
            hidden_to = to;
        }
    }
    hidden.push(head.len()..hidden_to);
    hidden
        .into_iter()
        .map(|part| {
            let value = &original[part.clone()];
            let start = part.end - value.trim_start_matches(is_edge).len();
            start..(part.start + value.trim_end_matches(is_edge).len()).max(start)
        })
        .filter(|part| !part.is_empty())
        .collect()
}

/// A token that starts with `eyJ` and goes on to the end of the text: its rule needs the last part, which can be any number of
/// rows away.
fn open_token(text: &str) -> Option<Range<usize>> {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let word = text.trim_end_matches(is_part).len();
    let (start, _) = text[word..]
        .match_indices("eyJ")
        .find(|(at, _)| !text[..word + at].ends_with(|c: char| c.is_ascii_alphanumeric()))?;
    (text.len() - word - start >= MIN_OPEN_TOKEN).then_some(word + start..text.len())
}

/// How many characters are shown, markers and spaces left out.
pub(super) fn visible(text: &str) -> usize {
    text.replace(replacement(), "")
        .chars()
        .filter(|c| !c.is_whitespace())
        .count()
}
