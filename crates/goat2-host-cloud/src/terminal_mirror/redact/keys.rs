//! Private key blocks: whole, cut at either end, broken by the terminal, or only their data.

use std::ops::Range;

use super::gutter::{
    is_empty, numbered_text, one_mark_start, own_mark_start, text_end, text_start,
};

pub(super) const BEGIN: &str = "-----BEGIN";

pub(super) const END: &str = "-----END";

/// Characters that are looked through for the end of such a marker.
const MAX_MARKER_CHARS: usize = 80;

/// Unbroken base64 rows from here on are a key or a file, not something to read.
const MIN_WALL_ROWS: usize = 4;

const MIN_WALL_CHARS: usize = 200;

/// A text with every such marker on one row, since a terminal can break it anywhere, and where each byte of it was.
pub(super) struct Joined {
    pub(super) text: String,
    places: Vec<usize>,
}

impl Joined {
    pub(super) fn of(original: &str) -> Self {
        let mut text = String::with_capacity(original.len());
        let mut places = Vec::with_capacity(original.len());
        // Where the last row in `text` starts, and the next one in the original.
        let mut above = 0;
        let mut at = 0;
        for (n, row) in original.split('\n').enumerate() {
            let mut taken = 0..0;
            if n > 0 {
                let end = above + text_end(&text[above..]);
                let broken = [BEGIN, END].into_iter().find_map(|marker| {
                    (1..marker.len()).rev().find_map(|len| {
                        let (head, tail) = marker.split_at(len);
                        let start = [text_start(row), one_mark_start(row), own_mark_start(row)]
                            .into_iter()
                            .find(|start| row[*start..].starts_with(tail))?;
                        text[above..end].ends_with(head).then_some((tail, start))
                    })
                });
                if let Some((tail, start)) = broken {
                    taken = start..start + tail.len();
                    text.insert_str(end, tail);
                    places.splice(end..end, at + taken.start..at + taken.end);
                }
                text.push('\n');
                places.push(at - 1);
                above = text.len();
            }
            text.push_str(&row[..taken.start]);
            text.push_str(&row[taken.end..]);
            places.extend((at..at + taken.start).chain(at + taken.end..at + row.len()));
            at += row.len() + 1;
        }
        Self { text, places }
    }

    /// Where the original text ends when this one ends at `end`.
    pub(super) fn original_end(&self, end: usize) -> usize {
        end.checked_sub(1).map_or(0, |last| self.places[last] + 1)
    }

    /// Which of the first `len` bytes of the original text belong to a private key block, when this one ends at `end`.
    pub(super) fn key_bytes(&self, end: usize, len: usize) -> Vec<bool> {
        let mut bytes = vec![false; len];
        for block in key_blocks(&self.text[..end]) {
            for place in &self.places[block] {
                if let Some(byte) = bytes.get_mut(*place) {
                    *byte = true;
                }
            }
        }
        bytes
    }
}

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

/// Also the backslash of a line break that is written as `\\n`, as in JSON.
fn is_base64(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'\\')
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

/// Where private key blocks are, also inside a frame, where the shared rule does not see one. A block without its end goes on
/// to [open_block_end]; one whose first rows have scrolled away starts after the last empty row before its end.
fn key_blocks(plain: &str) -> Vec<Range<usize>> {
    let find = |marker: &str, from: usize| plain[from..].find(marker).map(|at| from + at);
    let mut blocks = Vec::new();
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
                blocks.push(at + block_start(&plain[at..end_at])..after);
            }
            at = after;
            end = find(END, at);
            if next_begin.is_some_and(|begin| begin < at) {
                next_begin = find(BEGIN, at);
            }
            continue;
        }
        let (marker, private) = key_marker(&plain[begin..], BEGIN);
        if private {
            at = match end {
                Some(end) => end + key_marker(&plain[end..], END).0.unwrap_or(END.len()),
                None => begin + open_block_end(&plain[begin..]),
            };
            blocks.push(begin..at);
            end = find(END, at);
        } else {
            // Only the marker: the end of the block can be cut off, and the next END can belong to a key.
            at = begin + marker.unwrap_or(BEGIN.len());
            if end.is_some_and(|end| end < at) {
                end = find(END, at);
            }
        }
        next_begin = find(BEGIN, at);
    }
    blocks
}

/// The rows that are nothing but base64: the middle of a key that is longer than the screen has neither of its markers.
pub(super) fn wall_rows(text: &str) -> Vec<usize> {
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
    let mut walls = Vec::new();
    let mut at = 0;
    for rows in rows.chunk_by(|a, b| is_wall_row(a) == is_wall_row(b)) {
        if rows.first().is_some_and(|row| is_wall_row(row)) && is_wall(rows) {
            walls.extend(at..at + rows.len());
        }
        at += rows.len();
    }
    walls
}
