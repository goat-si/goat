//! Streaming UTF-16LE/UTF-16BE/UTF-8 child output decoding and baseline-relative mojibake guard
//! for agent file writes and edits.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

/// Detected text encoding of a child stdout/stderr byte stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

const DETECT_MAX_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecoderState {
    Detecting,
    Locked(StreamEncoding),
}

/// Stateful streaming decoder for child process stdout/stderr that detects UTF-16LE, UTF-16BE,
/// and UTF-8 from BOM or NUL-byte interleaving and handles odd-byte, surrogate-pair, and
/// multi-byte UTF-8 boundaries across arbitrary chunk splits.
#[derive(Debug, Clone)]
pub struct StreamingOutputDecoder {
    state: DecoderState,
    probe: Vec<u8>,
    pending_byte: Option<u8>,
    pending_high_surrogate: Option<u16>,
    utf8_pending: Vec<u8>,
}

impl Default for StreamingOutputDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingOutputDecoder {
    pub fn new() -> Self {
        Self {
            state: DecoderState::Detecting,
            probe: Vec::new(),
            pending_byte: None,
            pending_high_surrogate: None,
            utf8_pending: Vec::new(),
        }
    }

    /// Returns the detected stream encoding once locked.
    pub fn detected_encoding(&self) -> Option<StreamEncoding> {
        match self.state {
            DecoderState::Detecting => None,
            DecoderState::Locked(enc) => Some(enc),
        }
    }

    /// Feed a chunk of raw bytes and return the decoded UTF-8 text available so far.
    pub fn push(&mut self, chunk: &[u8]) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        match self.state {
            DecoderState::Locked(enc) => self.decode_locked(enc, chunk),
            DecoderState::Detecting => {
                self.probe.extend_from_slice(chunk);
                if let Some((enc, skip)) = detect_probe(&self.probe, false) {
                    let buffered = std::mem::take(&mut self.probe);
                    self.state = DecoderState::Locked(enc);
                    self.decode_locked(enc, &buffered[skip..])
                } else {
                    String::new()
                }
            }
        }
    }

    /// Flush any buffered detection probe, trailing odd byte, unpaired surrogate, or incomplete
    /// UTF-8 sequence at EOF.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        if self.state == DecoderState::Detecting {
            let buffered = std::mem::take(&mut self.probe);
            let (enc, skip) = detect_probe(&buffered, true).unwrap_or((StreamEncoding::Utf8, 0));
            self.state = DecoderState::Locked(enc);
            out.push_str(&self.decode_locked(enc, &buffered[skip..]));
        }
        match self.state {
            DecoderState::Locked(StreamEncoding::Utf8) => {
                if !self.utf8_pending.is_empty() {
                    let leftover = std::mem::take(&mut self.utf8_pending);
                    out.push_str(&String::from_utf8_lossy(&leftover));
                }
            }
            DecoderState::Locked(StreamEncoding::Utf16Le | StreamEncoding::Utf16Be) => {
                if self.pending_high_surrogate.take().is_some() {
                    out.push('\u{FFFD}');
                }
                if self.pending_byte.take().is_some() {
                    out.push('\u{FFFD}');
                }
            }
            DecoderState::Detecting => {}
        }
        out
    }

    fn decode_locked(&mut self, enc: StreamEncoding, bytes: &[u8]) -> String {
        match enc {
            StreamEncoding::Utf8 => self.decode_utf8_chunk(bytes),
            StreamEncoding::Utf16Le => self.decode_utf16_chunk(bytes, false),
            StreamEncoding::Utf16Be => self.decode_utf16_chunk(bytes, true),
        }
    }

    fn decode_utf8_chunk(&mut self, bytes: &[u8]) -> String {
        let mut out = String::new();
        let data: &[u8];
        let mut combined;
        if self.utf8_pending.is_empty() {
            data = bytes;
        } else {
            combined = std::mem::take(&mut self.utf8_pending);
            combined.extend_from_slice(bytes);
            data = &combined;
        }
        let mut offset = 0;
        while offset < data.len() {
            match std::str::from_utf8(&data[offset..]) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_len = err.valid_up_to();
                    if valid_len > 0 {
                        let valid_slice = &data[offset..offset + valid_len];
                        if let Ok(valid) = std::str::from_utf8(valid_slice) {
                            out.push_str(valid);
                        }
                        offset += valid_len;
                    }
                    match err.error_len() {
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            offset += invalid_len;
                        }
                        None => {
                            self.utf8_pending.extend_from_slice(&data[offset..]);
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    fn decode_utf16_chunk(&mut self, bytes: &[u8], big_endian: bool) -> String {
        let mut out = String::new();
        let mut slice = bytes;
        if let Some(first) = self.pending_byte.take() {
            if let Some((&second, rest)) = slice.split_first() {
                let unit = pair_to_u16(first, second, big_endian);
                self.push_utf16_unit(unit, &mut out);
                slice = rest;
            } else {
                self.pending_byte = Some(first);
                return out;
            }
        }
        let mut iter = slice.chunks_exact(2);
        for pair in &mut iter {
            let unit = pair_to_u16(pair[0], pair[1], big_endian);
            self.push_utf16_unit(unit, &mut out);
        }
        if let Some(&rem) = iter.remainder().first() {
            self.pending_byte = Some(rem);
        }
        out
    }

    fn push_utf16_unit(&mut self, unit: u16, out: &mut String) {
        if let Some(high) = self.pending_high_surrogate.take() {
            if (0xDC00..=0xDFFF).contains(&unit) {
                let code =
                    0x10000 + (((u32::from(high) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
                out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                return;
            }
            out.push('\u{FFFD}');
        }
        if (0xD800..=0xDBFF).contains(&unit) {
            self.pending_high_surrogate = Some(unit);
        } else if (0xDC00..=0xDFFF).contains(&unit) {
            out.push('\u{FFFD}');
        } else {
            out.push(char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}'));
        }
    }
}

#[inline]
fn pair_to_u16(a: u8, b: u8, big_endian: bool) -> u16 {
    if big_endian {
        u16::from_be_bytes([a, b])
    } else {
        u16::from_le_bytes([a, b])
    }
}

#[inline]
fn is_ascii_text_byte(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\r' | 0x20..=0x7E)
}

/// Inspect buffered stream prefix and return `(encoding, bom_bytes_to_skip)` once certain.
///
/// Uses ASCII NUL-interleaving (`0x09|0x0A|0x0D|0x20..=0x7E` paired with `0x00`) so Hangul
/// code points with a zero low byte such as `가` (`U+AC00` -> `00 AC` in UTF-16LE) are never
/// misclassified as UTF-16BE on partial reads. Pure-ASCII prefixes without NULs stay in
/// `Detecting` until a non-final EOL, valid multi-byte UTF-8, or `DETECT_MAX_BYTES` arrives so
/// BOM-less UTF-16LE CJK like `你好\n` (`60 4f 7d 59 0a 00`) is chunk-boundary invariant.
fn detect_probe(buf: &[u8], eof: bool) -> Option<(StreamEncoding, usize)> {
    if buf.is_empty() {
        return eof.then_some((StreamEncoding::Utf8, 0));
    }
    if buf.starts_with(&[0xFF, 0xFE]) {
        return Some((StreamEncoding::Utf16Le, 2));
    }
    if buf.starts_with(&[0xFE, 0xFF]) {
        return Some((StreamEncoding::Utf16Be, 2));
    }
    if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Some((StreamEncoding::Utf8, 3));
    }
    if !eof
        && ((buf.len() == 1 && matches!(buf[0], 0xFF | 0xFE | 0xEF))
            || (buf.len() == 2 && buf == [0xEF, 0xBB]))
    {
        return None;
    }
    if !eof && buf.len() < 2 {
        return None;
    }

    let (mut ascii_le, mut ascii_be) = (0usize, 0usize);
    let (mut any_le, mut any_be) = (0usize, 0usize);
    for pair in buf.chunks_exact(2) {
        if pair[0] != 0 && pair[1] == 0 {
            any_le += 1;
            if is_ascii_text_byte(pair[0]) {
                ascii_le += 1;
            }
        } else if pair[0] == 0 && pair[1] != 0 {
            any_be += 1;
            if is_ascii_text_byte(pair[1]) {
                ascii_be += 1;
            }
        }
    }
    if ascii_le >= 2 && ascii_le > ascii_be {
        return Some((StreamEncoding::Utf16Le, 0));
    }
    if ascii_be >= 2 && ascii_be > ascii_le {
        return Some((StreamEncoding::Utf16Be, 0));
    }
    if eof || buf.len() >= DETECT_MAX_BYTES {
        if ascii_le != ascii_be {
            let enc = if ascii_le > ascii_be {
                StreamEncoding::Utf16Le
            } else {
                StreamEncoding::Utf16Be
            };
            return Some((enc, 0));
        }
        if any_le != any_be {
            let enc = if any_le > any_be {
                StreamEncoding::Utf16Le
            } else {
                StreamEncoding::Utf16Be
            };
            return Some((enc, 0));
        }
    }

    if !eof {
        if !buf.contains(&0)
            && let Ok(text) = std::str::from_utf8(buf)
        {
            let has_multibyte_utf8 = buf.iter().any(|&b| b >= 0x80) && buf.len() >= 4;
            let has_non_final_eol = buf
                .iter()
                .enumerate()
                .any(|(i, &b)| (b == b'\n' || b == b'\r') && i + 1 < buf.len());
            if (has_multibyte_utf8 || has_non_final_eol) && !text.is_empty() {
                return Some((StreamEncoding::Utf8, 0));
            }
        }
        if buf.len() < DETECT_MAX_BYTES {
            return None;
        }
    }
    Some((StreamEncoding::Utf8, 0))
}

/// Streaming line splitter layered over [`StreamingOutputDecoder`] and
/// [`crate::worktree::git::LineSplitter`].
///
/// Decodes UTF-16LE/UTF-16BE/UTF-8 to UTF-8 first so odd-byte chunk splits inside UTF-16 newlines
/// never misalign code units, then delegates line capping, PEM opening detection, and credential
/// prefix masking to the shared host `LineSplitter`.
pub struct StreamingDecodedLineSplitter {
    decoder: StreamingOutputDecoder,
    lines: crate::worktree::git::LineSplitter,
}

impl StreamingDecodedLineSplitter {
    pub fn new(max_line_bytes: usize) -> Self {
        Self {
            decoder: StreamingOutputDecoder::new(),
            lines: crate::worktree::git::LineSplitter::new(max_line_bytes.max(64)),
        }
    }

    pub fn detected_encoding(&self) -> Option<StreamEncoding> {
        self.decoder.detected_encoding()
    }

    pub fn partial_names_credential(&self) -> bool {
        self.lines.partial_names_credential()
    }

    pub fn push(&mut self, bytes: &[u8], on_line: &mut impl FnMut(&str, bool)) {
        let decoded = self.decoder.push(bytes);
        if !decoded.is_empty() {
            self.lines.push(decoded.as_bytes(), on_line);
        }
    }

    pub fn finish(&mut self, on_line: &mut impl FnMut(&str, bool)) {
        let decoded = self.decoder.finish();
        if !decoded.is_empty() {
            self.lines.push(decoded.as_bytes(), on_line);
        }
        self.lines.emit(on_line);
    }
}

/// Counts of encoding corruption artifacts in a text snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EncodingCorruptionCounts {
    /// UTF-8 sequences decoded as Windows-1252 and re-encoded as UTF-8 once (e.g., `Ã©`, `â€”`, `í•œ`).
    pub single_mojibake: usize,
    /// Multi-pass UTF-8 -> Windows-1252 -> UTF-8 -> Windows-1252 -> UTF-8 sequences (e.g., `ÃƒÂ©`).
    pub double_mojibake: usize,
    /// Raw Unicode replacement characters (`U+FFFD`).
    pub replacement_chars: usize,
}

impl EncodingCorruptionCounts {
    pub fn total(self) -> usize {
        self.single_mojibake + self.double_mojibake + self.replacement_chars
    }

    fn saturating_delta(self, baseline: Self) -> Self {
        Self {
            single_mojibake: self
                .single_mojibake
                .saturating_sub(baseline.single_mojibake),
            double_mojibake: self
                .double_mojibake
                .saturating_sub(baseline.double_mojibake),
            replacement_chars: self
                .replacement_chars
                .saturating_sub(baseline.replacement_chars),
        }
    }

    fn add_assign(&mut self, other: Self) {
        self.single_mojibake += other.single_mojibake;
        self.double_mojibake += other.double_mojibake;
        self.replacement_chars += other.replacement_chars;
    }
}

/// Decision emitted by the baseline-relative encoding guard on agent file writes/edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodingGuardVerdict {
    /// No new encoding corruption relative to the file's pre-edit baseline.
    Clean,
    /// Minor newly introduced mojibake detected; write may proceed with warning.
    Warn,
    /// Destructive newly introduced encoding corruption detected; write must be refused.
    Refuse,
}

/// Result of comparing a proposed file write/edit against its pre-edit baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodingGuardReport {
    pub baseline: EncodingCorruptionCounts,
    pub proposed: EncodingCorruptionCounts,
    pub added: EncodingCorruptionCounts,
    pub corrupted_prior_chars: usize,
    pub verdict: EncodingGuardVerdict,
    pub reason: Option<String>,
}

/// Error returned by [`write_agent_file_guarded`].
#[derive(Debug, thiserror::Error)]
pub enum GuardedFileWriteError {
    #[error("refused destructive encoding corruption: {reason}")]
    EncodingCorruptionRefused {
        reason: String,
        report: Box<EncodingGuardReport>,
    },
    #[error("file I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Map a Unicode scalar value back to its Windows-1252 (CP1252) byte value, if representable.
fn char_to_windows1252_byte(c: char) -> Option<u8> {
    let code = c as u32;
    if code <= 0x7F || (0xA0..=0xFF).contains(&code) {
        return Some(code as u8);
    }
    match code {
        0x20AC => Some(0x80),
        0x0081 => Some(0x81),
        0x201A => Some(0x82),
        0x0192 => Some(0x83),
        0x201E => Some(0x84),
        0x2026 => Some(0x85),
        0x2020 => Some(0x86),
        0x2021 => Some(0x87),
        0x02C6 => Some(0x88),
        0x2030 => Some(0x89),
        0x0160 => Some(0x8A),
        0x2039 => Some(0x8B),
        0x0152 => Some(0x8C),
        0x008D => Some(0x8D),
        0x017D => Some(0x8E),
        0x008F => Some(0x8F),
        0x0090 => Some(0x90),
        0x2018 => Some(0x91),
        0x2019 => Some(0x92),
        0x201C => Some(0x93),
        0x201D => Some(0x94),
        0x2022 => Some(0x95),
        0x2013 => Some(0x96),
        0x2014 => Some(0x97),
        0x02DC => Some(0x98),
        0x2122 => Some(0x99),
        0x0161 => Some(0x9A),
        0x203A => Some(0x9B),
        0x0153 => Some(0x9C),
        0x009D => Some(0x9D),
        0x017E => Some(0x9E),
        0x0178 => Some(0x9F),
        _ => None,
    }
}

/// Returns true when a 2-byte sequence looks like a natural ALL-CAPS accented word ending right
/// before closing punctuation (e.g. `“CAFÉ”`, `“GÅ”`, `“MAÇÃ”`, `“NOËL”`).
///
/// Requires an uppercase letter immediately before `b0` and no alphabetic letter immediately after
/// `b1`, so Polish `ą` -> `Ä…` (`wÄ…tek` or standalone `Ä…`) and `cafÃ”` are still caught.
fn is_natural_uppercase_word_before_punctuation(
    prev: Option<char>,
    b0: u8,
    b1: u8,
    after: Option<char>,
) -> bool {
    let accented_letter = matches!(
        b0,
        0xC3..=0xC6 | 0xC8..=0xCF | 0xD2..=0xD6 | 0xD8..=0xDC
    );
    let closing_punct = matches!(b1, 0x85 | 0x92 | 0x94 | 0x96 | 0x97 | 0x9B | 0xB7 | 0xBB);
    accented_letter
        && closing_punct
        && prev.is_some_and(char::is_uppercase)
        && after.is_none_or(|c| !c.is_alphabetic())
}

/// Attempt to decode a valid non-ASCII UTF-8 character starting at `bytes[idx]` where every element
/// is the Windows-1252 byte for the corresponding character in the source string.
fn try_decode_utf8_from_cp1252(bytes: &[Option<u8>], idx: usize) -> Option<(char, usize)> {
    let b0 = bytes.get(idx).copied().flatten()?;
    let len = match b0 {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return None,
    };
    if idx + len > bytes.len() {
        return None;
    }
    let mut seq = [0u8; 4];
    seq[0] = b0;
    for offset in 1..len {
        let cont = bytes[idx + offset]?;
        if (cont & 0xC0) != 0x80 {
            return None;
        }
        seq[offset] = cont;
    }
    let decoded = std::str::from_utf8(&seq[..len]).ok()?.chars().next()?;
    Some((decoded, len))
}

struct MojibakeScan {
    single_count: usize,
    decoded_chars: Vec<char>,
    unmangled_runs: Vec<String>,
}

fn scan_single_mojibake(text: &str) -> MojibakeScan {
    let chars: Vec<char> = text.chars().collect();
    let cp_bytes: Vec<Option<u8>> = chars
        .iter()
        .copied()
        .map(char_to_windows1252_byte)
        .collect();

    let mut single_count = 0usize;
    let mut decoded_chars = Vec::new();
    let mut unmangled_runs = Vec::new();
    let mut current_run = String::new();
    let mut prev_was_match = false;
    let mut idx = 0usize;

    while idx < chars.len() {
        if let Some((decoded, seq_len)) = try_decode_utf8_from_cp1252(&cp_bytes, idx) {
            let next_is_match = try_decode_utf8_from_cp1252(&cp_bytes, idx + seq_len).is_some();
            let prev_char = idx.checked_sub(1).and_then(|p| chars.get(p).copied());
            let after_char = chars.get(idx + seq_len).copied();
            let suppress = seq_len == 2
                && !prev_was_match
                && !next_is_match
                && cp_bytes[idx]
                    .zip(cp_bytes[idx + 1])
                    .is_some_and(|(b0, b1)| {
                        is_natural_uppercase_word_before_punctuation(prev_char, b0, b1, after_char)
                    });
            if !suppress {
                single_count += 1;
                decoded_chars.push(decoded);
                current_run.push(decoded);
                prev_was_match = true;
                idx += seq_len;
                continue;
            }
        }
        if !current_run.is_empty() {
            unmangled_runs.push(std::mem::take(&mut current_run));
        }
        prev_was_match = false;
        idx += 1;
    }
    if !current_run.is_empty() {
        unmangled_runs.push(current_run);
    }

    MojibakeScan {
        single_count,
        decoded_chars,
        unmangled_runs,
    }
}

/// Measure UTF-8-as-Windows-1252 single/double mojibake and `U+FFFD` replacement chars in `text`.
pub fn measure_encoding_corruption(text: &str) -> EncodingCorruptionCounts {
    let pass1 = scan_single_mojibake(text);
    let mut double_mojibake = 0usize;
    for run in &pass1.unmangled_runs {
        double_mojibake += scan_single_mojibake(run).single_count;
    }
    let replacement_chars = text.chars().filter(|&ch| ch == '\u{FFFD}').count();
    EncodingCorruptionCounts {
        single_mojibake: pass1.single_count,
        double_mojibake,
        replacement_chars,
    }
}

/// Count how many non-ASCII characters recovered from mojibake in `after` correspond to characters
/// that disappeared from `before`.
fn count_corrupted_prior_chars(before: &str, after: &str, pass1_after: &MojibakeScan) -> usize {
    if pass1_after.decoded_chars.is_empty() {
        return 0;
    }
    let mut before_counts: HashMap<char, usize> = HashMap::new();
    for ch in before.chars().filter(|c| !c.is_ascii()) {
        *before_counts.entry(ch).or_insert(0) += 1;
    }
    if before_counts.is_empty() {
        return 0;
    }
    let mut after_counts: HashMap<char, usize> = HashMap::new();
    for ch in after.chars().filter(|c| !c.is_ascii()) {
        *after_counts.entry(ch).or_insert(0) += 1;
    }
    let mut lost_remaining: HashMap<char, usize> = HashMap::new();
    for (ch, before_n) in before_counts {
        let after_n = after_counts.get(&ch).copied().unwrap_or(0);
        if before_n > after_n {
            lost_remaining.insert(ch, before_n - after_n);
        }
    }
    let mut matched = 0usize;
    for &recovered in &pass1_after.decoded_chars {
        if let Some(rem) = lost_remaining.get_mut(&recovered)
            && *rem > 0
        {
            *rem -= 1;
            matched += 1;
        }
    }
    matched
}

/// Split text into tokens (ASCII whitespace/punctuation singletons and contiguous content runs)
/// so intra-line edits align on unchanged anchors and repairing old damage on the left side of a
/// line or unequal-size hunk cannot cancel newly introduced corruption on the right side.
fn tokenize_for_alignment(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        let is_delim = ch.is_ascii_whitespace()
            || matches!(
                ch,
                ',' | ';'
                    | ':'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '='
                    | '/'
                    | '\\'
                    | '.'
                    | '-'
                    | '"'
                    | '\''
                    | '<'
                    | '>'
                    | '|'
            );
        if is_delim {
            if let Some(s) = start.take() {
                tokens.push(&text[s..idx]);
            }
            tokens.push(&text[idx..idx + ch.len_utf8()]);
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(s) = start {
        tokens.push(&text[s..]);
    }
    tokens
}

/// Compare two changed text spans at token granularity so repairing old damage in one token span
/// cannot mask newly introduced `U+FFFD` or mojibake in another token span of the same line/hunk.
fn measure_token_span_deltas(before: &str, after: &str) -> (EncodingCorruptionCounts, usize) {
    let b_toks = tokenize_for_alignment(before);
    let a_toks = tokenize_for_alignment(after);

    let mut after_index: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, &tok) in a_toks.iter().enumerate() {
        after_index.entry(tok).or_default().push(idx);
    }

    let mut b_pos = 0usize;
    let mut a_pos = 0usize;
    let mut added = EncodingCorruptionCounts::default();
    let mut corrupted_prior = 0usize;

    while b_pos < b_toks.len() || a_pos < a_toks.len() {
        if b_pos < b_toks.len() && a_pos < a_toks.len() && b_toks[b_pos] == a_toks[a_pos] {
            b_pos += 1;
            a_pos += 1;
            continue;
        }
        // Only clean (uncorrupted) tokens may serve as forward alignment anchors so a newly
        // introduced `U+FFFD` or mojibake token can never match an older damaged token elsewhere.
        let mut anchor = None;
        let search_limit = (b_pos + 64).min(b_toks.len());
        for (bi, &tok) in b_toks.iter().enumerate().take(search_limit).skip(b_pos) {
            if measure_encoding_corruption(tok).total() > 0 {
                continue;
            }
            if let Some(positions) = after_index.get(tok)
                && let Some(&ai) = positions
                    .iter()
                    .find(|&&ai| ai >= a_pos && ai <= a_pos + 64)
            {
                let cost = (bi - b_pos) + (ai - a_pos);
                if anchor.is_none_or(|(_, _, best_cost)| cost < best_cost) {
                    anchor = Some((bi, ai, cost));
                }
            }
        }
        let (b_end, a_end) = match anchor {
            Some((bi, ai, _)) => (bi, ai),
            None => (b_toks.len(), a_toks.len()),
        };

        let b_span = &b_toks[b_pos..b_end];
        let a_span = &a_toks[a_pos..a_end];
        let paired = b_span.len().min(a_span.len());
        for (&bt, &at) in b_span.iter().take(paired).zip(a_span.iter().take(paired)) {
            let b_counts = measure_encoding_corruption(bt);
            let a_pass1 = scan_single_mojibake(at);
            let a_counts = counts_from_scan(at, &a_pass1);
            added.add_assign(a_counts.saturating_delta(b_counts));
            corrupted_prior += count_corrupted_prior_chars(bt, at, &a_pass1);
        }
        if a_span.len() > paired {
            let extra = a_span[paired..].concat();
            let a_pass1 = scan_single_mojibake(&extra);
            added.add_assign(counts_from_scan(&extra, &a_pass1));
        }

        b_pos = b_end;
        a_pos = a_end;
    }

    (added, corrupted_prior)
}

/// Compute newly introduced corruption and corrupted prior non-ASCII chars across aligned hunks
/// and intra-hunk token spans so repairing old damage anywhere never masks newly introduced
/// `U+FFFD` or mojibake elsewhere.
fn measure_hunk_deltas(before: &str, after: &str) -> (EncodingCorruptionCounts, usize) {
    let b_lines: Vec<&str> = before.lines().collect();
    let a_lines: Vec<&str> = after.lines().collect();

    let mut b_pos = 0usize;
    let mut a_pos = 0usize;
    let mut added = EncodingCorruptionCounts::default();
    let mut corrupted_prior = 0usize;

    let mut after_index: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, &line) in a_lines.iter().enumerate() {
        after_index.entry(line).or_default().push(idx);
    }

    while b_pos < b_lines.len() || a_pos < a_lines.len() {
        if b_pos < b_lines.len() && a_pos < a_lines.len() && b_lines[b_pos] == a_lines[a_pos] {
            b_pos += 1;
            a_pos += 1;
            continue;
        }
        let mut anchor = None;
        let search_limit = (b_pos + 128).min(b_lines.len());
        for (bi, &line) in b_lines.iter().enumerate().take(search_limit).skip(b_pos) {
            if let Some(positions) = after_index.get(line)
                && let Some(&ai) = positions
                    .iter()
                    .find(|&&ai| ai >= a_pos && ai <= a_pos + 128)
            {
                let cost = (bi - b_pos) + (ai - a_pos);
                if anchor.is_none_or(|(_, _, best_cost)| cost < best_cost) {
                    anchor = Some((bi, ai, cost));
                }
            }
        }
        let (b_end, a_end) = match anchor {
            Some((bi, ai, _)) => (bi, ai),
            None => (b_lines.len(), a_lines.len()),
        };

        let b_hunk = &b_lines[b_pos..b_end];
        let a_hunk = &a_lines[a_pos..a_end];
        let paired = b_hunk.len().min(a_hunk.len());
        for (&bl, &al) in b_hunk.iter().take(paired).zip(a_hunk.iter().take(paired)) {
            let (d_counts, d_prior) = measure_token_span_deltas(bl, al);
            added.add_assign(d_counts);
            corrupted_prior += d_prior;
        }
        for &extra_line in a_hunk.iter().skip(paired) {
            let a_pass1 = scan_single_mojibake(extra_line);
            added.add_assign(counts_from_scan(extra_line, &a_pass1));
        }
        b_pos = b_end;
        a_pos = a_end;
    }

    (added, corrupted_prior)
}

fn counts_from_scan(text: &str, pass1: &MojibakeScan) -> EncodingCorruptionCounts {
    let mut double_mojibake = 0usize;
    for run in &pass1.unmangled_runs {
        double_mojibake += scan_single_mojibake(run).single_count;
    }
    EncodingCorruptionCounts {
        single_mojibake: pass1.single_count,
        double_mojibake,
        replacement_chars: text.chars().filter(|&ch| ch == '\u{FFFD}').count(),
    }
}

/// Extract valid UTF-8 text from raw bytes without synthesizing fake `U+FFFD` replacement
/// characters for invalid byte sequences (e.g., legacy non-UTF-8 files on disk).
fn extract_lossless_utf8_baseline(bytes: &[u8]) -> String {
    if let Ok(valid) = std::str::from_utf8(bytes) {
        return valid.to_owned();
    }
    let mut out = String::with_capacity(bytes.len());
    let mut offset = 0usize;
    while offset < bytes.len() {
        match std::str::from_utf8(&bytes[offset..]) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    if let Ok(valid) = std::str::from_utf8(&bytes[offset..offset + valid_len]) {
                        out.push_str(valid);
                    }
                    offset += valid_len;
                }
                offset += err.error_len().unwrap_or(bytes.len() - offset);
            }
        }
    }
    out
}

/// Evaluate a proposed agent file write/edit against the file's pre-edit content (`None` for a new
/// file). Pre-existing mojibake or `U+FFFD` counts in untouched lines form the baseline so old
/// damage yields [`EncodingGuardVerdict::Clean`], while repairing old damage in one hunk cannot
/// cancel out newly introduced corruption in another.
pub fn evaluate_file_edit_encoding(before: Option<&str>, after: &str) -> EncodingGuardReport {
    let baseline = before.map(measure_encoding_corruption).unwrap_or_default();
    let pass1_after = scan_single_mojibake(after);
    let proposed = counts_from_scan(after, &pass1_after);
    let (added, corrupted_prior_chars) = match before {
        Some(prev) => measure_hunk_deltas(prev, after),
        None => (proposed, 0),
    };

    let (verdict, reason) = if added.total() == 0 {
        (EncodingGuardVerdict::Clean, None)
    } else if added.double_mojibake > 0
        || added.replacement_chars > 0
        || added.single_mojibake >= 2
        || (added.single_mojibake > 0 && corrupted_prior_chars > 0)
    {
        (
            EncodingGuardVerdict::Refuse,
            Some(format!(
                "write introduces destructive encoding corruption relative to pre-edit baseline \
                 (+{} single mojibake, +{} double mojibake, +{} U+FFFD replacement chars, \
                 {} prior non-ASCII chars corrupted)",
                added.single_mojibake,
                added.double_mojibake,
                added.replacement_chars,
                corrupted_prior_chars
            )),
        )
    } else {
        (
            EncodingGuardVerdict::Warn,
            Some(format!(
                "write introduces suspected UTF-8-as-Windows-1252 mojibake relative to pre-edit \
                 baseline (+{} single mojibake)",
                added.single_mojibake
            )),
        )
    };

    EncodingGuardReport {
        baseline,
        proposed,
        added,
        corrupted_prior_chars,
        verdict,
        reason,
    }
}

/// Read the pre-edit baseline of `path` (if it already exists) without synthesizing `U+FFFD` for
/// non-UTF-8 bytes, and evaluate `proposed` content.
pub fn check_agent_file_write(path: &Path, proposed: &str) -> io::Result<EncodingGuardReport> {
    let before = match fs::read(path) {
        Ok(bytes) => Some(extract_lossless_utf8_baseline(&bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    Ok(evaluate_file_edit_encoding(before.as_deref(), proposed))
}

/// Guarded agent file write: refuses destructive encoding corruption without modifying disk,
/// logs/returns warnings on minor mojibake, and writes UTF-8 cleanly otherwise.
pub fn write_agent_file_guarded(
    path: &Path,
    proposed: &str,
) -> Result<EncodingGuardReport, GuardedFileWriteError> {
    let report = check_agent_file_write(path, proposed)?;
    if report.verdict == EncodingGuardVerdict::Refuse {
        let reason = report
            .reason
            .clone()
            .unwrap_or_else(|| "destructive encoding corruption detected".to_owned());
        return Err(GuardedFileWriteError::EncodingCorruptionRefused {
            reason,
            report: Box::new(report),
        });
    }
    if report.verdict == EncodingGuardVerdict::Warn
        && let Some(reason) = &report.reason
    {
        tracing::warn!(path = %path.display(), %reason, "encoding guard warning on agent file write");
    }
    fs::write(path, proposed)?;
    Ok(report)
}

#[cfg(test)]
#[path = "encoding_guard_tests.rs"]
mod tests;
