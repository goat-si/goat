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

/// The retained bytes: in memory, or (an idle or ended terminal) one zstd frame of them.
#[derive(Debug)]
enum HistoryBuffer {
    Resident(VecDeque<u8>),
    Suspended { compressed: Vec<u8>, raw_len: usize },
}

/// A history smaller than this is never suspended: the frame and the wake cost more than they free.
pub const SUSPEND_MIN_BYTES: usize = 16 * 1024;
/// zstd's fastest level: an 8 MiB history compresses in milliseconds and terminal output (escape
/// sequences, repeated prompts and log lines) still shrinks several times.
const SUSPEND_ZSTD_LEVEL: i32 = 1;

/// A resident history's bytes copied out, so the service compresses them off its lock.
pub struct SuspendTicket {
    raw: Vec<u8>,
    revision: u64,
}

impl SuspendTicket {
    /// The bytes copied.
    pub fn len(&self) -> usize {
        self.raw.len()
    }

    /// The zstd-1 frame of the copied bytes; no frame when it would not free at least a quarter of
    /// them (binary or already compressed output), so the history stays as it is.
    pub fn compress(self) -> CompressedHistory {
        let compressed = zstd::bulk::compress(&self.raw, SUSPEND_ZSTD_LEVEL)
            .ok()
            .filter(|frame| frame.len().saturating_mul(4) <= self.raw.len().saturating_mul(3))
            .map(|mut frame| {
                frame.shrink_to_fit();
                frame
            });
        CompressedHistory {
            compressed,
            raw_len: self.raw.len(),
            revision: self.revision,
        }
    }
}

/// A [SuspendTicket] compressed: installed only if the history did not change meanwhile.
pub struct CompressedHistory {
    compressed: Option<Vec<u8>>,
    raw_len: usize,
    revision: u64,
}

/// The bytes of a suspended history, or nothing when the frame is not exactly `raw_len` bytes of
/// output. The capacity bounds the decode: a frame that would grow past `raw_len` is refused
/// before it is written out, never allocated.
fn decode_frame(compressed: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    let raw = zstd::bulk::decompress(compressed, raw_len).ok()?;
    (raw.len() == raw_len).then_some(raw)
}

#[derive(Debug)]
pub struct BoundedHistory {
    max_lines: usize,
    max_bytes: usize,
    buffer: HistoryBuffer,
    line_breaks: usize,
    end_position: u64,
    /// The parser's state at the first retained byte, which is where a replay starts.
    sequence_state: u8,
    /// Bytes still owed by a character whose first bytes were trimmed: they are trimmed too, even when
    /// they arrive in a later append (v1 cuts whole code points; a stray continuation byte is its own).
    pending_continuations: usize,
    /// Changes with every append and clear: a frame compressed from an older copy is not installed.
    revision: u64,
    /// The revision whose bytes did not compress well enough: not copied and tried again.
    incompressible_at: Option<u64>,
}

impl BoundedHistory {
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            max_lines,
            max_bytes,
            buffer: HistoryBuffer::Resident(VecDeque::new()),
            line_breaks: 0,
            end_position: 0,
            sequence_state: SEQUENCE_GROUND,
            pending_continuations: 0,
            revision: 0,
            incompressible_at: None,
        }
    }

    pub fn position(&self) -> u64 {
        self.end_position
    }

    pub fn retained_start(&self) -> u64 {
        self.end_position - self.len() as u64
    }

    pub fn len(&self) -> usize {
        match &self.buffer {
            HistoryBuffer::Resident(data) => data.len(),
            HistoryBuffer::Suspended { raw_len, .. } => *raw_len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The history is held as one compressed frame until the next append or read.
    pub fn is_suspended(&self) -> bool {
        matches!(self.buffer, HistoryBuffer::Suspended { .. })
    }

    /// Heap bytes the retained output holds now: the buffer's capacity, or the frame's.
    pub fn resident_bytes(&self) -> usize {
        match &self.buffer {
            HistoryBuffer::Resident(data) => data.capacity(),
            HistoryBuffer::Suspended { compressed, .. } => compressed.capacity(),
        }
    }

    /// Compresses the retained bytes into one zstd-1 frame and frees the buffer. Skipped (false)
    /// below [SUSPEND_MIN_BYTES], when already suspended, and when the frame would not free at
    /// least a quarter of the bytes. Every later append or read wakes it ([Self::ensure_resident]).
    pub fn suspend(&mut self) -> bool {
        match self.snapshot_for_suspend() {
            Some(ticket) => {
                let frame = ticket.compress();
                self.install_suspended(frame)
            }
            None => false,
        }
    }

    /// The bytes to compress for [Self::suspend], copied so the caller can compress them without
    /// holding this history; `None` when a suspend would be skipped.
    pub fn snapshot_for_suspend(&self) -> Option<SuspendTicket> {
        if !self.suspendable() {
            return None;
        }
        let HistoryBuffer::Resident(data) = &self.buffer else {
            return None;
        };
        let (front, back) = data.as_slices();
        let mut raw = Vec::with_capacity(data.len());
        raw.extend_from_slice(front);
        raw.extend_from_slice(back);
        Some(SuspendTicket {
            raw,
            revision: self.revision,
        })
    }

    /// A [Self::suspend] now would compress: resident, at least [SUSPEND_MIN_BYTES], and not
    /// already found incompressible as it is.
    pub fn suspendable(&self) -> bool {
        !self.is_suspended()
            && self.len() >= SUSPEND_MIN_BYTES
            && self.incompressible_at != Some(self.revision)
    }

    /// Replaces the buffer with `frame` if nothing changed since its ticket was taken; true when
    /// the history is suspended now.
    pub fn install_suspended(&mut self, frame: CompressedHistory) -> bool {
        if frame.revision != self.revision || frame.raw_len != self.len() || self.is_suspended() {
            return false;
        }
        match frame.compressed {
            Some(compressed) => {
                // Dropping the old buffer here returns its memory at once.
                self.buffer = HistoryBuffer::Suspended {
                    compressed,
                    raw_len: frame.raw_len,
                };
                true
            }
            None => {
                self.incompressible_at = Some(frame.revision);
                false
            }
        }
    }

    /// Decompresses a suspended history back into its buffer; true when it was suspended. A frame
    /// that does not decode to exactly its own length (corrupt, or one that would expand past it)
    /// fails closed: the retained output is dropped, positions stay, and readers see a gap.
    pub fn ensure_resident(&mut self) -> bool {
        let HistoryBuffer::Suspended {
            compressed,
            raw_len,
        } = &self.buffer
        else {
            return false;
        };
        let data = match decode_frame(compressed, *raw_len) {
            Some(raw) => VecDeque::from(raw),
            None => {
                tracing::warn!(
                    raw_len = *raw_len,
                    "terminal history frame did not decode; its retained output is dropped"
                );
                self.line_breaks = 0;
                self.sequence_state = SEQUENCE_GROUND;
                self.pending_continuations = 0;
                self.revision = self.revision.wrapping_add(1);
                VecDeque::new()
            }
        };
        self.buffer = HistoryBuffer::Resident(data);
        true
    }

    /// The resident buffer (empty while suspended: callers wake the history first).
    fn data(&self) -> &VecDeque<u8> {
        static EMPTY: VecDeque<u8> = VecDeque::new();
        match &self.buffer {
            HistoryBuffer::Resident(data) => data,
            HistoryBuffer::Suspended { .. } => &EMPTY,
        }
    }

    /// The buffer, woken and taken out so the trimming below can update the other fields as it goes;
    /// the caller puts it back.
    fn take_resident(&mut self) -> VecDeque<u8> {
        self.ensure_resident();
        match std::mem::replace(&mut self.buffer, HistoryBuffer::Resident(VecDeque::new())) {
            HistoryBuffer::Resident(data) => data,
            // ensure_resident leaves no suspended buffer behind.
            HistoryBuffer::Suspended { .. } => VecDeque::new(),
        }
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
                self.buffer = HistoryBuffer::Resident(VecDeque::from([b'\n']));
                self.line_breaks = 1;
            }
            return;
        }
        let mut data = self.take_resident();
        self.end_position = end;
        data.extend(bytes);
        self.line_breaks += bytes.iter().filter(|&&b| b == b'\n').count();
        self.trim(&mut data);
        self.buffer = HistoryBuffer::Resident(data);
        self.revision = self.revision.wrapping_add(1);
    }

    fn drop_front(&mut self, data: &mut VecDeque<u8>) {
        let Some(byte) = data.pop_front() else {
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

    fn drop_partial_character(&mut self, data: &mut VecDeque<u8>) {
        while self.pending_continuations > 0 {
            match data.front() {
                Some(&b) if is_continuation(b) => self.drop_front(data),
                Some(_) => self.pending_continuations = 0,
                None => break,
            }
        }
    }

    fn trim(&mut self, data: &mut VecDeque<u8>) {
        let trailing_newline = data.back() == Some(&b'\n');
        let lines = self.line_breaks + usize::from(!trailing_newline);
        let mut lines_to_drop = lines.saturating_sub(self.max_lines);
        while lines_to_drop > 0 {
            let byte = data[0];
            self.drop_front(data);
            if byte == b'\n' {
                lines_to_drop -= 1;
            }
        }
        if data.len() > self.max_bytes {
            let cut = data.len() - self.max_bytes;
            for _ in 0..cut {
                self.drop_front(data);
            }
        }
        // Start at a character boundary, as v1 cuts at code points.
        self.drop_partial_character(data);
        // A cut inside a control sequence would replay the rest of it as text.
        while self.sequence_state != SEQUENCE_GROUND && !data.is_empty() {
            self.drop_front(data);
        }
        self.drop_partial_character(data);
    }

    pub fn clear(&mut self) {
        self.buffer = HistoryBuffer::Resident(VecDeque::new());
        self.line_breaks = 0;
        self.end_position = 0;
        self.sequence_state = SEQUENCE_GROUND;
        self.pending_continuations = 0;
        self.revision = self.revision.wrapping_add(1);
        self.incompressible_at = None;
    }

    /// The retained bytes (wakes a suspended history).
    pub fn value(&mut self) -> Vec<u8> {
        self.ensure_resident();
        self.data().iter().copied().collect()
    }

    /// Up to `max_bytes` from `position` (the retained start when `None`), ending at a character
    /// boundary; an unfinished character at the very end waits for its other bytes unless `finished`.
    /// Wakes a suspended history.
    pub fn read(&mut self, position: Option<u64>, max_bytes: usize, finished: bool) -> HistoryRead {
        self.ensure_resident();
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
        let data = self.data();
        let len = data.len();
        // Never start inside a character (a stray continuation byte is a character of its own).
        let mut start = index(next);
        if let Some(lead) = self.character_covering(start) {
            start = (lead + utf8_len(data[lead])).min(len);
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
        let out: Vec<u8> = data.range(start..end).copied().collect();
        let position = retained + end as u64;
        HistoryRead {
            data: out,
            position,
            retained_start: retained,
            gap,
            eof: position == self.end_position,
        }
    }

    /// The start of the character that `index` falls inside of (not at its first byte), if any.
    /// `index == len` asks about an unfinished character at the end.
    fn character_covering(&self, index: usize) -> Option<usize> {
        let data = self.data();
        let at_end = index >= data.len();
        if !at_end && !is_continuation(data[index]) {
            return None;
        }
        let mut lead = index;
        while lead > 0 && index - lead < 4 {
            lead -= 1;
            let byte = data[lead];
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

    /// A long colored log, as a dev server or a build prints it: timestamps, levels, paths, numbers.
    fn synthetic_ansi_log(target: usize) -> Vec<u8> {
        use std::io::Write as _;
        let levels = [
            ("\x1b[32m", "INFO "),
            ("\x1b[33m", "WARN "),
            ("\x1b[36m", "DEBUG"),
        ];
        let mut out = Vec::with_capacity(target + 256);
        let mut i: u64 = 0;
        while out.len() < target {
            let (color, level) = levels[(i % 7 % 3) as usize];
            write!(
                out,
                "\x1b[2m2026-12-11T09:{:02}:{:02}.{:03}Z\x1b[0m {color}{level}\x1b[0m worker-{} GET /api/v1/threads/thr_{}/events?after={} -> \x1b[1m200\x1b[0m {}ms ✓\r\n",
                (i / 60_000) % 60,
                (i / 1_000) % 60,
                i % 1_000,
                i % 8,
                1_000 + i % 97,
                i * 17,
                3 + i % 41
            )
            .unwrap();
            i += 1;
        }
        out
    }

    /// Everything a reader can observe, compared between a history and its resident twin.
    fn assert_same(suspended: &mut BoundedHistory, resident: &mut BoundedHistory, at: &str) {
        assert_eq!(suspended.position(), resident.position(), "{at}");
        assert_eq!(
            suspended.retained_start(),
            resident.retained_start(),
            "{at}"
        );
        assert_eq!(suspended.len(), resident.len(), "{at}");
        let end = resident.position();
        let start = resident.retained_start();
        let probes = [
            None,
            Some(0),
            Some(start.saturating_sub(1)),
            Some(start),
            Some(start + 1),
            Some(start + (end - start) / 2),
            Some(start + (end - start) / 3 + 1),
            Some(end.saturating_sub(1)),
            Some(end),
        ];
        for probe in probes {
            for (max, finished) in [(usize::MAX, false), (7, false), (4_093, true)] {
                let expected = resident.read(probe, max, finished);
                // Suspend again before every read: each one must wake the history on its own.
                suspended.suspend();
                assert_eq!(
                    suspended.read(probe, max, finished),
                    expected,
                    "{at} probe {probe:?} max {max} finished {finished}"
                );
            }
        }
        suspended.suspend();
        assert_eq!(suspended.value(), resident.value(), "{at}");
        assert_eq!(suspended.line_breaks, resident.line_breaks, "{at}");
        assert_eq!(suspended.sequence_state, resident.sequence_state, "{at}");
        assert_eq!(
            suspended.pending_continuations, resident.pending_continuations,
            "{at}"
        );
    }

    #[test]
    fn an_8_mib_ansi_log_suspends_at_least_8x_and_reads_back_exactly() {
        let log = synthetic_ansi_log(DEFAULT_HISTORY_BYTE_LIMIT + 64 * 1024);
        let mut suspended = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
        let mut resident = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
        // Odd chunk sizes split escape sequences and the multi-byte check marks across appends.
        for chunk in log.chunks(4_093) {
            suspended.append(chunk);
            resident.append(chunk);
        }
        assert!(
            resident.retained_start() > 0,
            "the byte limit trimmed the front"
        );
        let raw_len = suspended.len();
        assert!(raw_len > DEFAULT_HISTORY_BYTE_LIMIT - 4_096, "{raw_len}");

        let started = std::time::Instant::now();
        assert!(suspended.suspend());
        let compress = started.elapsed();
        assert!(suspended.is_suspended());
        assert!(
            !suspended.suspend(),
            "an already suspended history is left alone"
        );
        let frame = suspended.resident_bytes();
        let ratio = raw_len as f64 / frame as f64;
        eprintln!("history suspend: {raw_len} B -> {frame} B ({ratio:.1}x) in {compress:?}");
        assert!(frame < 1024 * 1024, "{frame} B resident after suspend");
        assert!(frame.saturating_mul(8) <= raw_len, "{ratio:.1}x < 8x");
        assert_eq!(suspended.len(), raw_len);
        assert_eq!(suspended.retained_start(), resident.retained_start());

        let started = std::time::Instant::now();
        assert!(suspended.ensure_resident());
        let decode = started.elapsed();
        let first = suspended.read(None, usize::MAX, false);
        let wake = started.elapsed();
        eprintln!("history wake: decode {decode:?}, decode + full 8 MiB read {wake:?}");
        assert!(!suspended.is_suspended());
        assert_eq!(first, resident.read(None, usize::MAX, false));
        assert!(first.gap, "the trimmed front still reads as a gap");

        assert_same(&mut suspended, &mut resident, "8 MiB log");
        // New output wakes it and lands after the exact bytes it had.
        suspended.suspend();
        let tail = "\x1b[31mERROR\x1b[0m 名前 🚀\r\n".as_bytes();
        suspended.append(&tail[..tail.len() - 3]);
        resident.append(&tail[..tail.len() - 3]);
        assert!(!suspended.is_suspended());
        suspended.suspend();
        suspended.append(&tail[tail.len() - 3..]);
        resident.append(&tail[tail.len() - 3..]);
        assert_same(&mut suspended, &mut resident, "after append");
    }

    #[test]
    fn suspend_and_wake_keep_every_observable_across_random_chunks_unicode_ansi_and_clear() {
        let mut seed: u32 = 0x2026_1211;
        let fragments: [&[u8]; 16] = [
            b"a",
            b"\n",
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
            b"plain text line\n",
        ];
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed
        };
        let base = synthetic_ansi_log(40 * 1024);
        for (max_lines, max_bytes) in [
            (5_000, 48 * 1024),
            (usize::MAX, 40 * 1024),
            (300, 64 * 1024),
        ] {
            let mut suspended = BoundedHistory::new(max_lines, max_bytes);
            let mut resident = BoundedHistory::new(max_lines, max_bytes);
            suspended.append(&base);
            resident.append(&base);
            let mut suspensions = 0;
            for step in 0..400 {
                if step == 211 {
                    suspended.clear();
                    resident.clear();
                    suspended.append(&base);
                    resident.append(&base);
                }
                let mut chunk = Vec::new();
                for _ in 0..(next() % 6) {
                    chunk.extend_from_slice(fragments[(next() % 16) as usize]);
                }
                // A cut at any byte, so characters and sequences split across appends.
                let cut = (next() as usize) % (chunk.len() + 1);
                for part in [&chunk[..cut], &chunk[cut..]] {
                    if next() % 3 == 0 && suspended.suspend() {
                        suspensions += 1;
                    }
                    suspended.append(part);
                    resident.append(part);
                }
                if step % 50 == 0 {
                    assert_same(
                        &mut suspended,
                        &mut resident,
                        &format!("lines {max_lines} bytes {max_bytes} step {step}"),
                    );
                } else {
                    assert_eq!(suspended.value(), resident.value(), "step {step}");
                }
            }
            assert!(suspensions > 50, "{suspensions} suspensions");
        }
    }

    #[test]
    fn a_small_or_incompressible_history_stays_resident() {
        let mut small = BoundedHistory::new(5_000, DEFAULT_HISTORY_BYTE_LIMIT);
        small.append(&b"x".repeat(SUSPEND_MIN_BYTES - 1));
        assert!(!small.suspend());
        assert!(!small.is_suspended());

        // Pseudo-random bytes do not shrink by a quarter: the buffer is kept, and not retried
        // until it changes.
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let noise: Vec<u8> = (0..64 * 1024)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 24) as u8
            })
            .collect();
        let mut binary = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
        binary.append(&noise);
        let before = binary.value();
        assert!(!binary.suspend());
        assert!(!binary.is_suspended());
        assert!(binary.snapshot_for_suspend().is_none(), "not copied again");
        assert_eq!(binary.value(), before);
        binary.append(&b"a".repeat(1 << 20));
        assert!(
            binary.snapshot_for_suspend().is_some(),
            "new output tries again"
        );
    }

    #[test]
    fn a_frame_compressed_before_new_output_is_not_installed() {
        let mut history = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
        history.append(&synthetic_ansi_log(64 * 1024));
        let ticket = history.snapshot_for_suspend().unwrap();
        history.append(b"late output\n");
        assert!(!history.install_suspended(ticket.compress()));
        assert!(!history.is_suspended());
        assert!(history.value().ends_with(b"late output\n"));
    }

    #[test]
    fn a_corrupt_or_oversized_frame_fails_closed_without_panicking() {
        /// Rewrites a suspended frame, given the history's raw length.
        type Corrupt = fn(&mut Vec<u8>, usize);
        let original = synthetic_ansi_log(256 * 1024);
        let corruptions: [(&str, Corrupt); 4] = [
            ("flipped bytes", |frame, _| {
                let mid = frame.len() / 2;
                for byte in &mut frame[mid..mid + 16] {
                    *byte ^= 0xa5;
                }
            }),
            ("truncated", |frame, _| frame.truncate(frame.len() / 3)),
            ("expands past raw_len", |frame, raw_len| {
                *frame = zstd::bulk::compress(&vec![b'z'; raw_len * 64], 1).unwrap();
            }),
            ("shorter than raw_len", |frame, raw_len| {
                *frame = zstd::bulk::compress(&vec![b'z'; raw_len / 2], 1).unwrap();
            }),
        ];
        for (what, corrupt) in corruptions {
            let mut history = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
            history.append(&original);
            let end = history.position();
            assert!(history.suspend(), "{what}");
            if let HistoryBuffer::Suspended {
                compressed,
                raw_len,
            } = &mut history.buffer
            {
                corrupt(compressed, *raw_len);
            }
            let read = history.read(Some(0), usize::MAX, false);
            assert_eq!(
                (
                    read.data.len(),
                    read.gap,
                    read.position,
                    read.retained_start
                ),
                (0, true, end, end),
                "{what}"
            );
            assert!(!history.is_suspended(), "{what}");
            // The terminal keeps working from where it was.
            history.append(b"after\n");
            let next = history.read(Some(end), usize::MAX, false);
            assert_eq!(
                (next.data.as_slice(), next.gap),
                (&b"after\n"[..], false),
                "{what}"
            );
        }
    }
}
