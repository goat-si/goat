//! Windows ConPTY DEC private mode `9001` (`win32-input-mode`) streaming tracker, ordered
//! input/response partitioner, and escape-sequence-safe chunk splitter.
//!
//! Preserves exact FIFO ordering of DEC `9001` (`CSI ? 9001 h` / `CSI ? 9001 l` / DECRQM
//! `CSI ? 9001 $ p` / DECRPM `CSI ? 9001 ; Ps $ y`) and `win32-input-mode` key records
//! (`CSI Vk ; Sc ; Uc ; Kd ; Cs ; Rc _`) across arbitrary chunk and frame boundaries without
//! corrupting multi-byte UTF-8 text (such as `せ` = `E3 81 9B`, `┛` = `E2 94 9B`, `갛` = `EA B0 9B`).

const MAX_CSI_PARAMS: usize = 64;
const MAX_CSI_INTERMEDIATES: usize = 4;
const MAX_ATOMIC_CSI_LEN: usize = 128;

/// Discrete DEC private mode `9001` event observed in PTY output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dec9001Event {
    /// `CSI ? ... 9001 ... h` enabled `win32-input-mode`.
    Enabled,
    /// `CSI ? ... 9001 ... l` disabled `win32-input-mode`.
    Disabled,
    /// `CSI ? 9001 $ p` (DECRQM) queried `win32-input-mode` status.
    Query,
}

/// Snapshot of tracked DEC `9001` (`win32-input-mode`) state for an attached terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Dec9001Snapshot {
    pub win32_input_mode: bool,
    pub pending_queries: u32,
    pub mode_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Ground,
    Utf8C2,
    Esc,
    Csi,
    IgnoreCsi,
}

/// Streaming VT500-compliant DEC `9001` output tracker with UTF-8 multi-byte continuation safety.
#[derive(Debug)]
pub struct Dec9001Tracker {
    state: ParserState,
    utf8_remaining: u8,
    private_prefix: Option<u8>,
    params: Vec<u8>,
    intermediates: Vec<u8>,
    win32_input_mode: bool,
    pending_queries: u32,
    mode_epoch: u64,
}

impl Default for Dec9001Tracker {
    fn default() -> Self {
        Self::new()
    }
}

impl Dec9001Tracker {
    pub fn new() -> Self {
        Self {
            state: ParserState::Ground,
            utf8_remaining: 0,
            private_prefix: None,
            params: Vec::new(),
            intermediates: Vec::new(),
            win32_input_mode: false,
            pending_queries: 0,
            mode_epoch: 0,
        }
    }

    /// Resets parser and mode state (for a fresh attach).
    pub fn reset(&mut self) {
        self.state = ParserState::Ground;
        self.utf8_remaining = 0;
        self.clear_csi_buffers();
        self.win32_input_mode = false;
        self.pending_queries = 0;
        self.mode_epoch = 0;
    }

    pub fn snapshot(&self) -> Dec9001Snapshot {
        Dec9001Snapshot {
            win32_input_mode: self.win32_input_mode,
            pending_queries: self.pending_queries,
            mode_epoch: self.mode_epoch,
        }
    }

    /// Records that a DEC `9001` DECRPM response was written back to the PTY.
    pub fn record_response_sent(&mut self) {
        self.pending_queries = self.pending_queries.saturating_sub(1);
    }

    fn clear_csi_buffers(&mut self) {
        self.private_prefix = None;
        self.params.clear();
        self.intermediates.clear();
    }

    fn enter_csi(&mut self) {
        self.clear_csi_buffers();
        self.state = ParserState::Csi;
    }

    /// Feeds raw PTY output bytes across arbitrary chunk boundaries and returns observed DEC `9001`
    /// events in exact arrival order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Dec9001Event> {
        let mut events = Vec::new();
        for &byte in bytes {
            if let Some(ev) = self.step(byte) {
                events.push(ev);
            }
        }
        events
    }

    fn step(&mut self, byte: u8) -> Option<Dec9001Event> {
        // Consume multi-byte UTF-8 continuations in Ground so continuation byte 0x9B inside
        // CJK/Hangul/box-drawing characters never triggers raw 8-bit C1 CSI.
        if self.state == ParserState::Ground && self.utf8_remaining > 0 {
            if is_utf8_continuation(byte) {
                self.utf8_remaining -= 1;
                return None;
            }
            // Malformed continuation: recover immediately and process `byte` in Ground.
            self.utf8_remaining = 0;
        }

        if self.state == ParserState::Utf8C2 {
            if byte == 0x9B {
                self.enter_csi();
                return None;
            }
            self.state = ParserState::Ground;
            if is_utf8_continuation(byte) {
                return None;
            }
            // Malformed byte after 0xC2: fall through to Ground processing.
        }

        // VT500 universal abort / re-entry controls outside multi-byte UTF-8.
        match byte {
            0x18 | 0x1A => {
                self.clear_csi_buffers();
                self.state = ParserState::Ground;
                self.utf8_remaining = 0;
                return None;
            }
            0x1B => {
                self.clear_csi_buffers();
                self.state = ParserState::Esc;
                self.utf8_remaining = 0;
                return None;
            }
            _ => {}
        }

        match self.state {
            ParserState::Ground => {
                if byte == 0xC2 {
                    self.state = ParserState::Utf8C2;
                } else if byte == 0x9B {
                    self.enter_csi();
                } else {
                    self.utf8_remaining = utf8_trailing_bytes(byte);
                }
                None
            }
            ParserState::Utf8C2 => unreachable!("handled above"),
            ParserState::Esc => {
                if byte == b'[' {
                    self.enter_csi();
                } else if (0x20..=0x2F).contains(&byte) {
                    // Escape intermediates: remain in Esc until final byte.
                } else {
                    self.state = ParserState::Ground;
                }
                None
            }
            ParserState::Csi => self.step_csi(byte),
            ParserState::IgnoreCsi => {
                if (0x40..=0x7E).contains(&byte) {
                    self.clear_csi_buffers();
                    self.state = ParserState::Ground;
                } else if byte == 0x9B {
                    self.enter_csi();
                } else if byte >= 0x80 {
                    self.clear_csi_buffers();
                    self.state = ParserState::Ground;
                    self.utf8_remaining = utf8_trailing_bytes(byte);
                }
                None
            }
        }
    }

    fn step_csi(&mut self, byte: u8) -> Option<Dec9001Event> {
        match byte {
            0x00..=0x17 | 0x19 | 0x1C..=0x1F | 0x7F => None,
            0x3C..=0x3F => {
                if self.private_prefix.is_none()
                    && self.params.is_empty()
                    && self.intermediates.is_empty()
                {
                    self.private_prefix = Some(byte);
                } else {
                    self.clear_csi_buffers();
                    self.state = ParserState::IgnoreCsi;
                }
                None
            }
            0x30..=0x3B => {
                if !self.intermediates.is_empty() || self.params.len() >= MAX_CSI_PARAMS {
                    self.clear_csi_buffers();
                    self.state = ParserState::IgnoreCsi;
                } else {
                    self.params.push(byte);
                }
                None
            }
            0x20..=0x2F => {
                if self.intermediates.len() >= MAX_CSI_INTERMEDIATES {
                    self.clear_csi_buffers();
                    self.state = ParserState::IgnoreCsi;
                } else {
                    self.intermediates.push(byte);
                }
                None
            }
            0x40..=0x7E => {
                let event = self.dispatch_csi(byte);
                self.clear_csi_buffers();
                self.state = ParserState::Ground;
                event
            }
            0x9B => {
                self.enter_csi();
                None
            }
            _ => {
                self.clear_csi_buffers();
                self.state = ParserState::Ground;
                self.utf8_remaining = utf8_trailing_bytes(byte);
                None
            }
        }
    }

    fn dispatch_csi(&mut self, final_byte: u8) -> Option<Dec9001Event> {
        if self.private_prefix != Some(b'?') {
            return None;
        }
        match final_byte {
            b'h' | b'l' if self.intermediates.is_empty() => {
                if self.params.split(|&b| b == b';').any(|p| p == b"9001") {
                    let enabled = final_byte == b'h';
                    self.win32_input_mode = enabled;
                    self.mode_epoch = self.mode_epoch.saturating_add(1);
                    Some(if enabled {
                        Dec9001Event::Enabled
                    } else {
                        Dec9001Event::Disabled
                    })
                } else {
                    None
                }
            }
            b'p' if self.intermediates.as_slice() == b"$" && self.params.as_slice() == b"9001" => {
                self.pending_queries = self.pending_queries.saturating_add(1);
                Some(Dec9001Event::Query)
            }
            _ => None,
        }
    }
}

/// Ordered slice of inbound terminal bytes partitioned between DEC `9001` DECRPM responses and
/// regular user input (`win32-input-mode` keys, typing, pastes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dec9001InputSegment<'a> {
    UserData(&'a [u8]),
    AutomaticDec9001Response(&'a [u8]),
}

/// Partitions inbound terminal bytes into strictly ordered FIFO segments separating DEC `9001`
/// DECRPM responses (`ESC [ ? 9001 ; Ps $ y`, UTF-8 C1 `0xC2 0x9B ? 9001 ; Ps $ y`, or raw 8-bit
/// C1 `0x9B ? 9001 ; Ps $ y` at a UTF-8 boundary) from regular user input.
///
/// Concatenating all emitted slices is guaranteed to equal `bytes` losslessly.
pub fn partition_dec9001_input_segments(bytes: &[u8]) -> Vec<Dec9001InputSegment<'_>> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut segments = Vec::new();
    let mut user_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(resp_len) = match_dec9001_decrpm(&bytes[i..]) {
            if user_start < i {
                segments.push(Dec9001InputSegment::UserData(&bytes[user_start..i]));
            }
            segments.push(Dec9001InputSegment::AutomaticDec9001Response(
                &bytes[i..i + resp_len],
            ));
            i += resp_len;
            user_start = i;
            continue;
        }
        // Advance across a complete UTF-8 scalar when valid so continuation bytes (including 0x9B
        // inside CJK/Hangul/box-drawing chars) are never mistaken for C1 CSI.
        i += utf8_char_step(&bytes[i..]);
    }
    if user_start < bytes.len() {
        segments.push(Dec9001InputSegment::UserData(&bytes[user_start..]));
    }
    segments
}

/// Returns the byte length of a DEC `9001` DECRPM response at the start of `slice`, if present:
/// `(<ESC>[ | 0xC2 0x9B | 0x9B) ? 9 0 0 1 ; <1..=3 digits> $ y`.
fn match_dec9001_decrpm(slice: &[u8]) -> Option<usize> {
    let prefix_len = match slice {
        [0x1B, b'[', ..] => 2,
        [0xC2, 0x9B, ..] => 2,
        [0x9B, ..] => 1,
        _ => return None,
    };
    let rest = slice.get(prefix_len..)?;
    let after_mode = rest.strip_prefix(b"?9001;")?;
    let mut digits = 0usize;
    while digits < after_mode.len() && after_mode[digits].is_ascii_digit() && digits < 3 {
        digits += 1;
    }
    if digits == 0 {
        return None;
    }
    if after_mode.get(digits..digits + 2) == Some(b"$y") {
        Some(prefix_len + b"?9001;".len() + digits + 2)
    } else {
        None
    }
}

/// Splits `bytes` into lossless chunks of size `1..=max_chunk.max(1)` without bisecting complete
/// CSI escape sequences (including `win32-input-mode` `CSI ... _` and DEC `9001` sequences) or
/// valid multi-byte UTF-8 characters whenever a sequence fits within `max_chunk`.
pub fn split_input_preserving_sequences(bytes: &[u8], max_chunk: usize) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let limit = max_chunk.max(1);
    if bytes.len() <= limit {
        return vec![bytes];
    }

    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        let token_len = next_atomic_token_len(&bytes[cursor..]);
        let current_len = cursor - start;
        if current_len + token_len <= limit {
            cursor += token_len;
            continue;
        }
        if current_len > 0 {
            chunks.push(&bytes[start..cursor]);
            start = cursor;
            continue;
        }
        // Single token exceeds `limit` (e.g. adversarial/unterminated CSI or tiny `limit`):
        // emit the largest valid UTF-8 boundary <= `limit` (at least 1 byte) for guaranteed progress.
        let take = safe_prefix_len(&bytes[start..], limit);
        chunks.push(&bytes[start..start + take]);
        start += take;
        cursor = start;
    }

    if start < bytes.len() {
        chunks.push(&bytes[start..]);
    }
    chunks
}

/// Length of the next atomic input token starting at `slice[0]`:
/// - CSI sequence (`ESC [`, `0xC2 0x9B`, or raw `0x9B` + params/intermediates + final byte)
/// - 2-byte ESC sequence or trailing `ESC` / `ESC [`
/// - Valid UTF-8 scalar (1..=4 bytes)
/// - Single raw byte fallback
fn next_atomic_token_len(slice: &[u8]) -> usize {
    let csi_prefix = match slice {
        [0x1B, b'[', ..] => Some(2),
        [0xC2, 0x9B, ..] => Some(2),
        [0x9B, ..] => Some(1),
        _ => None,
    };
    if let Some(prefix) = csi_prefix {
        let max_scan = slice.len().min(MAX_ATOMIC_CSI_LEN);
        let mut idx = prefix;
        while idx < max_scan {
            let b = slice[idx];
            if (0x40..=0x7E).contains(&b) {
                return idx + 1;
            }
            if (0x20..=0x3F).contains(&b) {
                idx += 1;
            } else {
                // Non-CSI byte aborts sequence; keep prefix+valid bytes up to idx (at least prefix).
                return idx;
            }
        }
        return max_scan;
    }
    if slice.first() == Some(&0x1B) {
        return slice.len().min(2);
    }
    utf8_char_step(slice)
}

fn safe_prefix_len(slice: &[u8], limit: usize) -> usize {
    let cap = slice.len().min(limit);
    if cap == 0 {
        return 0;
    }
    let mut len = 0usize;
    while len < cap {
        let step = utf8_char_step(&slice[len..]);
        if len + step > cap {
            break;
        }
        len += step;
    }
    if len == 0 { cap } else { len }
}

fn is_utf8_continuation(byte: u8) -> bool {
    (byte & 0xC0) == 0x80
}

fn utf8_trailing_bytes(lead: u8) -> u8 {
    match lead {
        0xC0..=0xDF => 1,
        0xE0..=0xEF => 2,
        0xF0..=0xF7 => 3,
        _ => 0,
    }
}

fn utf8_char_step(slice: &[u8]) -> usize {
    let Some(&first) = slice.first() else {
        return 0;
    };
    if first < 0x80 {
        return 1;
    }
    let expected = match first {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return 1,
    };
    if slice.len() >= expected && slice[1..expected].iter().all(|&b| is_utf8_continuation(b)) {
        expected
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_handles_split_chunks_compound_modes_and_decrqm_queries() {
        let mut tracker = Dec9001Tracker::new();
        assert_eq!(tracker.snapshot(), Dec9001Snapshot::default());

        // Compound DECSET split byte-by-byte across chunks.
        let mut events = Vec::new();
        for b in b"\x1b[?1004;9001;2004h" {
            events.extend(tracker.feed(&[*b]));
        }
        assert_eq!(events, vec![Dec9001Event::Enabled]);
        assert!(tracker.snapshot().win32_input_mode);
        assert_eq!(tracker.snapshot().mode_epoch, 1);

        // DECRQM query split across chunks (both 7-bit ESC[ and UTF-8 C1 U+009B).
        assert_eq!(tracker.feed(b"\x1b[?900"), vec![]);
        assert_eq!(tracker.feed(b"1$p"), vec![Dec9001Event::Query]);
        assert_eq!(tracker.snapshot().pending_queries, 1);

        let c1_query = "\u{009b}?9001$p";
        assert_eq!(tracker.feed(c1_query.as_bytes()), vec![Dec9001Event::Query]);
        assert_eq!(tracker.snapshot().pending_queries, 2);
        tracker.record_response_sent();
        assert_eq!(tracker.snapshot().pending_queries, 1);

        // Compound DECRST disables win32-input-mode.
        assert_eq!(
            tracker.feed(b"\x1b[?2004;9001l"),
            vec![Dec9001Event::Disabled]
        );
        assert!(!tracker.snapshot().win32_input_mode);
        assert_eq!(tracker.snapshot().mode_epoch, 2);
    }

    #[test]
    fn utf8_characters_containing_0x9b_continuation_never_trigger_csi_or_corrupt_input() {
        // せ = E3 81 9B, ┛ = E2 94 9B, 갛 = EA B0 9B, › = E2 80 9B
        let mut tracker = Dec9001Tracker::new();
        for text in ["せ?9001;2$y", "┛?9001h", "갛?9001l", "›?9001$p"] {
            // Feed both whole and 1-byte-at-a-time.
            assert_eq!(tracker.feed(text.as_bytes()), vec![], "whole: {text}");
            for b in text.as_bytes() {
                assert_eq!(tracker.feed(&[*b]), vec![], "split: {text}");
            }
            assert!(!tracker.snapshot().win32_input_mode);
            assert_eq!(tracker.snapshot().pending_queries, 0);

            let segs = partition_dec9001_input_segments(text.as_bytes());
            assert_eq!(
                segs,
                vec![Dec9001InputSegment::UserData(text.as_bytes())],
                "must stay pure UserData: {text}"
            );
        }

        // Valid UTF-8 C1 U+009B (C2 9B) DECRPM consumes both bytes with zero orphaned 0xC2.
        let utf8_c1 = "\u{009b}?9001;2$y";
        assert_eq!(
            partition_dec9001_input_segments(utf8_c1.as_bytes()),
            vec![Dec9001InputSegment::AutomaticDec9001Response(
                utf8_c1.as_bytes()
            )]
        );
    }

    #[test]
    fn tracker_vt500_edge_cases_ignore_overflow_abort_on_can_sub_esc_and_reject_wrong_markers() {
        let mut tracker = Dec9001Tracker::new();

        // Wrong private markers or missing `?` or extra intermediates are ignored.
        for seq in [
            b"\x1b[9001h".as_slice(),
            b"\x1b[>9001h".as_slice(),
            b"\x1b[<9001h".as_slice(),
            b"\x1b[=9001h".as_slice(),
            b"\x1b[?9001$h".as_slice(),
            b"\x1b[?9001p".as_slice(),
            b"\x1b[?9001!p".as_slice(),
        ] {
            assert_eq!(tracker.feed(seq), vec![], "should ignore {seq:?}");
        }

        // Param overflow enters IgnoreCsi until final byte (never re-parses tail as Ground).
        let mut overflow = b"\x1b[?".to_vec();
        overflow.extend(std::iter::repeat_n(b'1', 80));
        overflow.extend_from_slice(b";9001h");
        assert_eq!(tracker.feed(&overflow), vec![]);
        assert!(!tracker.snapshot().win32_input_mode);

        // CAN (0x18), SUB (0x1A), and nested ESC (0x1B) abort in-flight CSI cleanly.
        assert_eq!(tracker.feed(b"\x1b[?9001\x18h"), vec![]);
        assert_eq!(tracker.feed(b"\x1b[?9001\x1ah"), vec![]);
        assert_eq!(
            tracker.feed(b"\x1b[?999\x1b[?9001h"),
            vec![Dec9001Event::Enabled]
        );
        assert!(tracker.snapshot().win32_input_mode);
    }

    #[test]
    fn partition_preserves_exact_fifo_order_for_mixed_decrpm_and_win32_input() {
        let payload = concat!(
            "hi",
            "\x1b[?9001;1$y",
            "\x1b[65;30;97;1;0;1_",
            "\u{009b}?9001;2$y",
            "せ?9001;2$y"
        );
        let segs = partition_dec9001_input_segments(payload.as_bytes());
        assert_eq!(
            segs,
            vec![
                Dec9001InputSegment::UserData(b"hi"),
                Dec9001InputSegment::AutomaticDec9001Response(b"\x1b[?9001;1$y"),
                Dec9001InputSegment::UserData(b"\x1b[65;30;97;1;0;1_"),
                Dec9001InputSegment::AutomaticDec9001Response("\u{009b}?9001;2$y".as_bytes()),
                Dec9001InputSegment::UserData("せ?9001;2$y".as_bytes()),
            ]
        );
        let reassembled: Vec<u8> = segs
            .into_iter()
            .flat_map(|s| match s {
                Dec9001InputSegment::UserData(b)
                | Dec9001InputSegment::AutomaticDec9001Response(b) => b,
            })
            .copied()
            .collect();
        assert_eq!(reassembled, payload.as_bytes());
    }

    #[test]
    fn split_input_never_bisects_win32_csi_or_decrpm_or_utf8_and_bounds_adversarial_input() {
        let win32_key = b"\x1b[65;30;97;1;0;1_";
        let decrpm = b"\x1b[?9001;1$y";
        let mut combined = vec![b'a'; 20];
        combined.extend_from_slice(win32_key);
        combined.extend_from_slice("せ┛".as_bytes());
        combined.extend_from_slice(decrpm);

        // With limit=24, `win32_key` starts at offset 20 and would cross 24 -> must stay intact!
        let chunks = split_input_preserving_sequences(&combined, 24);
        assert_eq!(chunks[0], &vec![b'a'; 20][..]);
        assert!(chunks[1].starts_with(win32_key), "got {:?}", chunks[1]);
        assert!(chunks.iter().all(|c| !c.is_empty() && c.len() <= 24));
        assert_eq!(chunks.concat(), combined);

        // Trailing ESC or 0xC2 at max_chunk - 1 must not be orphaned.
        let mut trailing_c2 = vec![b'x'; 7];
        trailing_c2.extend_from_slice("\u{009b}?9001;1$y".as_bytes());
        let c2_chunks = split_input_preserving_sequences(&trailing_c2, 16);
        assert_eq!(c2_chunks[0], b"xxxxxxx");
        assert_eq!(c2_chunks[1], "\u{009b}?9001;1$y".as_bytes());

        // Adversarial unterminated oversized CSI + max_chunk == 0 never panics or loops.
        let mut giant = b"\x1b[?".to_vec();
        giant.extend(std::iter::repeat_n(b'9', 200));
        let bounded = split_input_preserving_sequences(&giant, 32);
        assert!(bounded.iter().all(|c| !c.is_empty() && c.len() <= 32));
        assert_eq!(bounded.concat(), giant);

        let zero_limit = split_input_preserving_sequences(b"ab", 0);
        assert_eq!(zero_limit.concat(), b"ab");
        assert!(split_input_preserving_sequences(b"", 16).is_empty());
    }
}
