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
        // Pre-drop front bytes before extending when incoming bytes fit within `max_bytes` so
        // `VecDeque` does not double its allocation past `max_bytes` (e.g. 16 MiB for an 8 MiB cap).
        if bytes.len() <= self.max_bytes {
            let overflow = data
                .len()
                .saturating_add(bytes.len())
                .saturating_sub(self.max_bytes);
            for _ in 0..overflow {
                self.drop_front(&mut data);
            }
        }
        data.extend(bytes);
        self.line_breaks += bytes.iter().filter(|&&b| b == b'\n').count();
        self.trim(&mut data);
        // Release oversized capacity when `max_lines` or a large single chunk trimmed the buffer
        // well below its allocated capacity.
        const SHRINK_MIN_CAP: usize = 256 * 1024;
        if data.capacity() > self.max_bytes.saturating_mul(2).max(SHRINK_MIN_CAP)
            || (data.capacity() >= SHRINK_MIN_CAP
                && data.len().saturating_mul(4) <= data.capacity())
        {
            data.shrink_to(data.len().max(64 * 1024).min(self.max_bytes));
        }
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
#[path = "history_tests.rs"]
mod tests;
