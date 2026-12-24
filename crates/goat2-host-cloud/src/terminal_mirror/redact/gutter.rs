//! What a program puts around the text of a row: frames, quote and diff marks, bullets, line numbers.

/// Frames and padding around the text of a row.
pub(super) fn is_frame(c: char) -> bool {
    c.is_whitespace() || c == '|' || ('\u{2500}'..='\u{259F}').contains(&c)
}

/// Characters a program puts before a row: of a quote, a comment, a list or a diff.
pub(super) fn is_mark(c: char) -> bool {
    matches!(
        c,
        '>' | '<' | '#' | '+' | '-' | '*' | '/' | ';' | '%' | '!' | '~' | '$'
    ) || !(c.is_ascii() || c.is_alphanumeric() || ('\u{FDD0}'..='\u{FDEF}').contains(&c))
}

/// Where the text of a row starts, after its frame and the marks before it. A program can repeat them on every row of a word
/// that it wraps.
pub(super) fn text_start(row: &str) -> usize {
    let mut text = row.trim_start_matches(is_frame);
    loop {
        let after = text.trim_start_matches(is_mark);
        // A run of different marks is the end of a word that was broken before it.
        let mut run = text[..text.len() - after.len()].chars();
        let first = run.next();
        let is_run = run.all(|c| Some(c) == first) || text.starts_with("/*");
        let is_prefix = (is_run && after.starts_with(char::is_whitespace))
            || (after.trim_end().is_empty()
                && text.trim_end().chars().all(|c| matches!(c, '>' | '#')));
        if after.len() == text.len() || !is_prefix {
            return row.len() - text.len();
        }
        text = after.trim_start_matches(is_frame);
    }
}

/// Where the text of a row ends, before its frame and the mark that a shell and some programs put where it goes on below.
pub(super) fn text_end(row: &str) -> usize {
    row.trim_end_matches(is_frame)
        .trim_end_matches(['\\', '↩', '↵', '⏎'])
        .trim_end_matches(is_frame)
        .len()
}

/// Where a mark can stand in a row, after its frame and its line numbers.
pub(super) fn mark_place(row: &str) -> usize {
    let text = row.trim_start_matches(is_frame);
    let mut rest = text;
    loop {
        let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        if after.len() == rest.len() || !after.starts_with(is_frame) {
            break;
        }
        rest = after.trim_start_matches(is_frame);
    }
    row.len()
        - if rest.starts_with(|c: char| c.is_ascii() && is_mark(c)) {
            rest.len()
        } else {
            text.len()
        }
}

/// Line numbers that can stand before a row, as the old one and the new one in a diff.
const MAX_NUMBERS: usize = 4;

/// Where the text of a row starts when every mark before it belongs to a gutter, also one that touches the text, and its
/// line numbers.
fn marked_text_start(row: &str) -> usize {
    let mut start = 0;
    let mut numbers = 0;
    loop {
        let place = start + mark_place(&row[start..]);
        if let Some(mark) = row[place..].chars().next().filter(|c| is_mark(*c)) {
            start = place + mark.len_utf8();
            continue;
        }
        let text = start + text_start(&row[start..]);
        let rest = without_number(&row[text..]);
        if rest.len() == row.len() - text || numbers == MAX_NUMBERS {
            return text;
        }
        numbers += 1;
        start = row.len() - rest.len();
    }
}

/// The same when only the first such mark belongs to it.
pub(super) fn one_mark_start(row: &str) -> usize {
    let start = text_start(row);
    let place = start + mark_place(&row[start..]);
    match row[place..].chars().next().filter(|c| is_mark(*c)) {
        Some(mark) => {
            let after = place + mark.len_utf8();
            after + text_start(&row[after..])
        }
        None => start,
    }
}

/// The same when dashes and slashes that touch the text belong to it, as in an address or a key marker.
pub(super) fn own_mark_start(row: &str) -> usize {
    let mut start = text_start(row);
    loop {
        start += mark_place(&row[start..]);
        match row[start..].chars().next() {
            Some(mark) if is_mark(mark) && !matches!(mark, '-' | '/') => {
                start += mark.len_utf8();
                start += text_start(&row[start..]);
            }
            _ => return start,
        }
    }
}

/// The same for a flag: it starts with two dashes at most, and the others are a diff's.
pub(super) fn flag_start(row: &str) -> usize {
    let start = own_mark_start(row);
    let text = &row[start..];
    let dashes = text.len() - text.trim_start_matches('-').len();
    start + dashes.saturating_sub(2)
}

/// Where the text of a row can start, in the order they are tried.
pub(super) const READINGS: [fn(&str) -> usize; 5] = [
    marked_text_start,
    one_mark_start,
    flag_start,
    frame_end,
    text_start,
];

/// The same when no mark belongs to a gutter, only the frame.
fn frame_end(row: &str) -> usize {
    row.len() - row.trim_start_matches(is_frame).len()
}

/// The text without the line number before it. A number alone is the text.
fn without_number(text: &str) -> &str {
    let after = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = after.trim_start_matches(is_frame);
    let is_number = after.len() < text.len() && rest.len() < after.len() && !rest.is_empty();
    if is_number { rest } else { text }
}

/// The text of a row without its frame, and without the numbers and the marks a file view or a diff puts before it.
pub(super) fn numbered_text(row: &str) -> &str {
    let mut text = row[..text_end(row)].trim_start_matches(is_frame);
    loop {
        let after = text.trim_start_matches(|c: char| c.is_ascii_digit());
        let next = after.trim_start_matches(|c: char| is_frame(c) || is_mark(c) || c == ':');
        if next.len() == after.len() {
            return text;
        }
        text = next;
    }
}

/// Whether a row separates blocks of text. A quote or a comment can go on around it.
pub(super) fn is_empty(row: &str) -> bool {
    row.chars().all(|c| is_frame(c) || matches!(c, '>' | '#'))
}
