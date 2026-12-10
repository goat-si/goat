//! Bounded replay buffer for one attached terminal: port of GOAT v1
//! `apps/server/src/terminal/BoundedTerminalHistory.ts` (@916b5ccc1b2) and the parser-state helpers of
//! `packages/contracts/src/terminal.ts:9-101` it uses.
//!
//! Same rules as v1: keep at most `max_lines` lines and `max_bytes` bytes (default 8 MiB), never start
//! the retained text inside a control sequence (a cut there would replay the rest of it as text), and
//! read from a cursor with `gap` when the reader's position was already dropped. Differences: the host
//! receives raw bytes from herdr-core, so positions count bytes (v1: UTF-16 units) and the UTF-8
//! boundary checks replace v1's surrogate handling; one `VecDeque` replaces v1's chunk list (v1 split
//! chunks so V8 could free evicted prefixes); v1's history files are gone because herdr-core keeps
//! terminals and their screens across restarts.

use std::collections::VecDeque;

pub const DEFAULT_HISTORY_BYTE_LIMIT: usize = 8 * 1024 * 1024;
pub const DEFAULT_HISTORY_LINE_LIMIT: usize = 5_000;

// libghostty-vt's parser states, merged where the same input takes them back to ground
// (v1 packages/contracts/src/terminal.ts:9-16).
pub const SEQUENCE_GROUND: u8 = 0;
const SEQUENCE_ESCAPE: u8 = 1;
const SEQUENCE_ESCAPE_INTERMEDIATE: u8 = 2;
const SEQUENCE_CSI: u8 = 3;
const SEQUENCE_DCS: u8 = 4;
const SEQUENCE_SOS_PM_APC: u8 = 5;
const SEQUENCE_OSC: u8 = 6;

/// One byte of the parser (v1 `nextTerminalSequenceState`, terminal.ts:18-72). v1 walks UTF-16 units and
/// re-derives UTF-8 bytes; here the bytes arrive as they are. Outside ground and OSC the parser reads
/// UTF-8 bytes one at a time, so a byte in 0x80-0x9F acts as a C1 control: most end the sequence,
/// five start another.
pub fn next_sequence_state(state: u8, byte: u8) -> u8 {
    if byte == 0x1b {
        return SEQUENCE_ESCAPE;
    }
    if state == SEQUENCE_GROUND || byte == 0x18 || byte == 0x1a {
        return SEQUENCE_GROUND;
    }
    if byte < 0x80 {
        return match state {
            SEQUENCE_ESCAPE => {
                if byte < 0x20 || byte == 0x7f {
                    state
                } else if byte < 0x30 {
                    SEQUENCE_ESCAPE_INTERMEDIATE
                } else if byte == 0x5b {
                    SEQUENCE_CSI
                } else if byte == 0x5d {
                    SEQUENCE_OSC
                } else if byte == 0x50 {
                    SEQUENCE_DCS
                } else if byte == 0x58 || byte == 0x5e || byte == 0x5f {
                    SEQUENCE_SOS_PM_APC
                } else {
                    SEQUENCE_GROUND
                }
            }
            SEQUENCE_ESCAPE_INTERMEDIATE => {
                if byte >= 0x30 && byte != 0x7f {
                    SEQUENCE_GROUND
                } else {
                    state
                }
            }
            SEQUENCE_CSI => {
                if byte >= 0x40 && byte != 0x7f {
                    SEQUENCE_GROUND
                } else {
                    state
                }
            }
            SEQUENCE_OSC => {
                if byte == 0x07 {
                    SEQUENCE_GROUND
                } else {
                    state
                }
            }
            _ => state,
        };
    }
    if state == SEQUENCE_OSC || byte >= 0xa0 {
        return state;
    }
    match byte {
        0x9d => SEQUENCE_OSC,
        0x90 => SEQUENCE_DCS,
        0x9b => SEQUENCE_CSI,
        0x98 | 0x9e | 0x9f => SEQUENCE_SOS_PM_APC,
        _ => SEQUENCE_GROUND,
    }
}

/// The parser state after `bytes`, for a terminal that entered them in `state` (v1 `terminalSequenceStateAfter`).
pub fn sequence_state_after(mut state: u8, bytes: &[u8]) -> u8 {
    // ESC enters the escape state from every state, so only what follows the last one matters.
    let mut bytes = bytes;
    if let Some(escape) = bytes.iter().rposition(|&b| b == 0x1b) {
        state = SEQUENCE_ESCAPE;
        bytes = &bytes[escape + 1..];
    }
    for &b in bytes {
        if state == SEQUENCE_GROUND {
            break;
        }
        state = next_sequence_state(state, b);
    }
    state
}

fn is_continuation(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

/// The length a UTF-8 lead byte announces (1 for ASCII and for bytes that cannot lead).
fn utf8_len(lead: u8) -> usize {
    match lead {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRead {
    pub data: Vec<u8>,
    /// Where the next read continues.
    pub position: u64,
    /// The first position still held.
    pub retained_start: u64,
    /// Output between the requested position and `data` was dropped.
    pub gap: bool,
    /// `position` is the end of the output so far.
    pub eof: bool,
}

#[derive(Debug)]
pub struct BoundedHistory {
    max_lines: usize,
    max_bytes: usize,
    data: VecDeque<u8>,
    line_breaks: usize,
    end_position: u64,
    /// The parser's state at the first retained byte, which is where a replay starts.
    sequence_state: u8,
    /// Bytes still owed by a character whose first bytes were trimmed: they are trimmed too, even when
    /// they arrive in a later append (v1 cuts whole code points; a stray continuation byte is its own).
    pending_continuations: usize,
}

impl BoundedHistory {
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            max_lines,
            max_bytes,
            data: VecDeque::new(),
            line_breaks: 0,
            end_position: 0,
            sequence_state: SEQUENCE_GROUND,
            pending_continuations: 0,
        }
    }

    pub fn position(&self) -> u64 {
        self.end_position
    }

    pub fn retained_start(&self) -> u64 {
        self.end_position - self.data.len() as u64
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn append(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let end = self.end_position + bytes.len() as u64;
        if self.max_bytes == 0 || self.max_lines == 0 {
            self.clear();
            self.end_position = end;
            if self.max_bytes > 0 && bytes.last() == Some(&b'\n') {
                self.data.push_back(b'\n');
                self.line_breaks = 1;
            }
            return;
        }
        self.end_position = end;
        self.data.extend(bytes);
        self.line_breaks += bytes.iter().filter(|&&b| b == b'\n').count();
        self.trim();
    }

    fn drop_front(&mut self) {
        let Some(byte) = self.data.pop_front() else {
            return;
        };
        if byte == b'\n' {
            self.line_breaks -= 1;
        }
        self.sequence_state = next_sequence_state(self.sequence_state, byte);
        self.pending_continuations = if is_continuation(byte) {
            self.pending_continuations.saturating_sub(1)
        } else {
            utf8_len(byte) - 1
        };
    }

    fn drop_partial_character(&mut self) {
        while self.pending_continuations > 0 {
            match self.data.front() {
                Some(&b) if is_continuation(b) => self.drop_front(),
                Some(_) => self.pending_continuations = 0,
                None => break,
            }
        }
    }

    fn trim(&mut self) {
        let trailing_newline = self.data.back() == Some(&b'\n');
        let lines = self.line_breaks + usize::from(!trailing_newline);
        let mut lines_to_drop = lines.saturating_sub(self.max_lines);
        while lines_to_drop > 0 {
            let byte = self.data[0];
            self.drop_front();
            if byte == b'\n' {
                lines_to_drop -= 1;
            }
        }
        if self.data.len() > self.max_bytes {
            let cut = self.data.len() - self.max_bytes;
            for _ in 0..cut {
                self.drop_front();
            }
        }
        // Start at a character boundary, as v1 cuts at code points.
        self.drop_partial_character();
        // A cut inside a control sequence would replay the rest of it as text.
        while self.sequence_state != SEQUENCE_GROUND && !self.data.is_empty() {
            self.drop_front();
        }
        self.drop_partial_character();
    }

    pub fn clear(&mut self) {
        self.data.clear();
        self.line_breaks = 0;
        self.end_position = 0;
        self.sequence_state = SEQUENCE_GROUND;
        self.pending_continuations = 0;
    }

    /// The retained bytes.
    pub fn value(&self) -> Vec<u8> {
        self.data.iter().copied().collect()
    }

    /// Up to `max_bytes` from `position` (the retained start when `None`), ending at a character
    /// boundary; an unfinished character at the very end waits for its other bytes unless `finished`.
    pub fn read(&self, position: Option<u64>, max_bytes: usize, finished: bool) -> HistoryRead {
        let retained = self.retained_start();
        let mut gap = match position {
            None => retained > 0,
            Some(p) => p < retained,
        };
        let mut next = position
            .unwrap_or(retained)
            .max(retained)
            .min(self.end_position);
        let index = |p: u64| (p - retained) as usize;
        let len = self.data.len();
        // Never start inside a character (a stray continuation byte is a character of its own).
        let mut start = index(next);
        if let Some(lead) = self.character_covering(start) {
            start = (lead + utf8_len(self.data[lead])).min(len);
            next = retained + start as u64;
            gap = true;
        }
        let mut end = start.saturating_add(max_bytes).min(len);
        if end < len {
            if let Some(lead) = self.character_covering(end) {
                end = lead.max(start);
            }
        } else if !finished {
            // Hold back a trailing character whose remaining bytes have not arrived yet.
            if let Some(lead) = self.character_covering(end) {
                end = lead.max(start);
            }
        }
        debug_assert!(next == retained + start as u64);
        let data: Vec<u8> = self.data.range(start..end).copied().collect();
        let position = retained + end as u64;
        HistoryRead {
            data,
            position,
            retained_start: retained,
            gap,
            eof: position == self.end_position,
        }
    }

    /// The start of the character that `index` falls inside of (not at its first byte), if any.
    /// `index == len` asks about an unfinished character at the end.
    fn character_covering(&self, index: usize) -> Option<usize> {
        let at_end = index >= self.data.len();
        if !at_end && !is_continuation(self.data[index]) {
            return None;
        }
        let mut lead = index;
        while lead > 0 && index - lead < 4 {
            lead -= 1;
            let byte = self.data[lead];
            if !is_continuation(byte) {
                return (lead + utf8_len(byte) > index).then_some(lead);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a one-shot trim of the whole output keeps (v1 BoundedTerminalHistory.test.ts retainedHistory).
    fn retained(text: &[u8], max_lines: usize, max_bytes: usize) -> Vec<u8> {
        let terminated = text.last() == Some(&b'\n');
        let mut lines: Vec<&[u8]> = text.split(|&b| b == b'\n').collect();
        if terminated {
            lines.pop();
        }
        let tail = lines[lines.len().saturating_sub(max_lines)..].join(&b'\n');
        let tail_len = tail.len() + usize::from(terminated);
        let mut start = (text.len() - tail_len).max(text.len().saturating_sub(max_bytes));
        if max_lines == 0 || max_bytes == 0 {
            return text[start..].to_vec();
        }
        // Skip the rest of a character whose first bytes fell before the cut.
        let skip_partial = |mut s: usize| {
            let mut lead = s;
            while lead > 0 && s - lead < 3 && is_continuation(text[lead - 1]) {
                lead -= 1;
            }
            if lead > 0 && !is_continuation(text[lead - 1]) {
                let end = (lead - 1 + utf8_len(text[lead - 1])).min(text.len());
                while s < end && is_continuation(text[s]) {
                    s += 1;
                }
            }
            s
        };
        start = skip_partial(start);
        let mut state = sequence_state_after(SEQUENCE_GROUND, &text[..start]);
        if state != SEQUENCE_GROUND {
            while state != SEQUENCE_GROUND && start < text.len() {
                state = next_sequence_state(state, text[start]);
                start += 1;
            }
            start = skip_partial(start);
        }
        text[start..].to_vec()
    }

    #[test]
    fn preserves_line_and_byte_limits_across_arbitrary_chunks_unicode_ansi_and_clear() {
        let mut seed: u32 = 0x2026_0904;
        let fragments: [&[u8]; 18] = [
            b"",
            b"a",
            b"\n",
            b"\n\n",
            b"\r",
            b"\r\n",
            "café".as_bytes(),
            "名".as_bytes(),
            "🚀".as_bytes(),
            b"\x1b[31m",
            b"\x1b[0m",
            b"\x1b]8;;url\x07",
            b"\x1b]0;",
            b"\x1bP",
            b"\x07",
            b"\x1b\\",
            &[0xf0, 0x9f],
            &[0x9a, 0x80],
        ];
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            fragments[(seed % fragments.len() as u32) as usize]
        };
        for max_bytes in [0, 3, 8, 64, usize::MAX] {
            for max_lines in [0, 1, 3, 5, 5_000] {
                let mut full = b"before\ninitial\n".to_vec();
                let mut history = BoundedHistory::new(max_lines, max_bytes);
                history.append(&full);
                assert_eq!(history.value(), retained(&full, max_lines, max_bytes));
                for step in 0..300 {
                    if step % 73 == 0 {
                        history.clear();
                        full.clear();
                        assert!(history.value().is_empty());
                    }
                    let mut chunk = next().to_vec();
                    chunk.extend_from_slice(next());
                    history.append(&chunk);
                    full.extend_from_slice(&chunk);
                    assert_eq!(
                        history.value(),
                        retained(&full, max_lines, max_bytes),
                        "max_lines {max_lines} max_bytes {max_bytes} step {step} chunk {chunk:?} tail {:?}",
                        &full[full.len().saturating_sub(24)..]
                    );
                    assert!(history.len() <= max_bytes.max(1));
                }
            }
        }
    }

    #[test]
    fn does_not_retain_the_tail_of_a_control_sequence_whose_introducer_was_trimmed() {
        for (text, max_bytes, kept) in [
            ("prefix\x1b[31mOK", 6, "OK"),
            ("prefix\x1b]0;HIDDEN\x07OK", 10, "OK"),
            ("prefix\x1b]0;🙂HIDDEN\x07OK", 9, "OK"),
            // libghostty leaves every string but OSC at the emoji's second byte, so HELLO was visible.
            ("prefix\x1bP🙂HELLO\x1b\\OK", 9, "HELLO\x1b\\OK"),
        ] {
            let mut history = BoundedHistory::new(5_000, max_bytes);
            history.append(text.as_bytes());
            assert_eq!(
                String::from_utf8(history.value()).unwrap(),
                kept,
                "{text:?}"
            );
        }
    }

    #[test]
    fn bounds_long_partial_lines_and_joins_characters_split_across_appends() {
        let max_bytes = 65_539;
        let mut history = BoundedHistory::new(5_000, max_bytes);
        let mut full = Vec::new();
        let rocket = "🚀".as_bytes();
        let writes: Vec<Vec<u8>> = vec![
            [
                &b"a".repeat(16_383)[..],
                "😀".as_bytes(),
                &b"b".repeat(70_000),
            ]
            .concat(),
            [&b"\r"[..], &b"c".repeat(70_000), &rocket[..2]].concat(),
            [&rocket[2..], &b"d".repeat(100)].concat(),
            ["\u{feff}".as_bytes(), "名".repeat(30_000).as_bytes()].concat(),
        ];
        for write in writes {
            history.append(&write);
            full.extend_from_slice(&write);
            assert_eq!(history.value(), retained(&full, 5_000, max_bytes));
            assert!(history.len() <= max_bytes);
        }
        assert!(std::str::from_utf8(&history.value()).is_ok());
    }

    #[test]
    fn reads_follow_a_cursor_report_gaps_and_wait_for_split_characters() {
        let mut history = BoundedHistory::new(3, 1_000);
        history.append(b"one\ntwo\n");
        let first = history.read(None, 64 * 1024, false);
        assert_eq!(
            (first.data.as_slice(), first.gap, first.eof),
            (&b"one\ntwo\n"[..], false, true)
        );
        history.append(b"three\nfour\n");
        let after = history.read(Some(first.position), 64 * 1024, false);
        assert_eq!(
            (after.data.as_slice(), after.gap),
            (&b"three\nfour\n"[..], false)
        );
        // "one\n" was dropped by the 3-line limit: an old cursor sees the gap.
        let stale = history.read(Some(0), 64 * 1024, false);
        assert_eq!(
            (stale.data.as_slice(), stale.gap, stale.retained_start),
            (&b"two\nthree\nfour\n"[..], true, 4)
        );
        // Half a character waits for the rest unless the terminal finished.
        let p = history.position();
        history.append(&"名".as_bytes()[..2]);
        let held = history.read(Some(p), 64, false);
        assert_eq!((held.data.len(), held.position, held.eof), (0, p, false));
        assert_eq!(history.read(Some(p), 64, true).data.len(), 2);
        history.append(&"名".as_bytes()[2..]);
        assert_eq!(history.read(Some(p), 64, false).data, "名".as_bytes());
        // A small limit never splits a character, and a cursor inside one moves past it.
        let mut wide = BoundedHistory::new(10, 1_000);
        wide.append("名名".as_bytes());
        let part = wide.read(None, 4, false);
        assert_eq!((part.data.as_slice(), part.position), ("名".as_bytes(), 3));
        let inside = wide.read(Some(1), 64, false);
        assert_eq!(
            (inside.data.as_slice(), inside.gap),
            ("名".as_bytes(), true)
        );
        // An unlimited read never overflows, and stray continuation bytes are output of their own.
        let mut plain = BoundedHistory::new(10, 1_000);
        plain.append(b"abc");
        assert_eq!(plain.read(Some(1), usize::MAX, true).data, b"bc");
        let mut stray = BoundedHistory::new(10, 1_000);
        stray.append(&[0x80, b'A', 0x80, 0x80]);
        let all = stray.read(None, usize::MAX, false);
        assert_eq!(
            (all.data.as_slice(), all.gap),
            (&[0x80, b'A', 0x80, 0x80][..], false)
        );
        assert_eq!(stray.read(Some(2), 1, false).data, [0x80]);
    }
}
