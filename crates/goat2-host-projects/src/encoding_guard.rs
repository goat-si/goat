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

/// Inspect buffered stream prefix and return `(encoding, bom_bytes_to_skip)` once certain.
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
    // Wait when prefix could still complete a BOM.
    if !eof
        && ((buf.len() == 1 && matches!(buf[0], 0xFF | 0xFE | 0xEF))
            || (buf.len() == 2 && buf == [0xEF, 0xBB]))
    {
        return None;
    }
    // Hold a single byte until the second byte arrives so BOM-less UTF-16LE/BE is not misclassified.
    if !eof && buf.len() < 2 {
        return None;
    }

    let (mut le_pairs, mut be_pairs) = (0usize, 0usize);
    for pair in buf.chunks_exact(2) {
        if pair[0] != 0 && pair[1] == 0 {
            le_pairs += 1;
        } else if pair[0] == 0 && pair[1] != 0 {
            be_pairs += 1;
        }
    }
    if le_pairs > 0 && be_pairs == 0 {
        return Some((StreamEncoding::Utf16Le, 0));
    }
    if be_pairs > 0 && le_pairs == 0 {
        return Some((StreamEncoding::Utf16Be, 0));
    }
    if le_pairs != be_pairs && (eof || buf.len() >= 8) {
        let enc = if le_pairs > be_pairs {
            StreamEncoding::Utf16Le
        } else {
            StreamEncoding::Utf16Be
        };
        return Some((enc, 0));
    }

    if !eof {
        let has_nul = buf.contains(&0);
        if !has_nul {
            let valid_utf8 = std::str::from_utf8(buf).is_ok();
            if valid_utf8 && (buf.len() >= 4 || buf.contains(&b'\n') || buf.contains(&b'\r')) {
                return Some((StreamEncoding::Utf8, 0));
            }
        }
        if buf.len() < DETECT_MAX_BYTES {
            return None;
        }
    }
    Some((StreamEncoding::Utf8, 0))
}

/// Streaming line splitter layered over [`StreamingOutputDecoder`].
///
/// Decodes UTF-16LE/UTF-16BE/UTF-8 to UTF-8 first, then splits on `\r\n`, `\n`, or `\r` so an
/// odd-byte chunk split inside a UTF-16 newline (`0x0A 0x00` or `0x00 0x0A`) never misaligns
/// subsequent code units.
pub struct StreamingDecodedLineSplitter {
    decoder: StreamingOutputDecoder,
    partial: String,
    max_line_bytes: usize,
    pending_cr: bool,
    cut_current: bool,
}

impl StreamingDecodedLineSplitter {
    pub fn new(max_line_bytes: usize) -> Self {
        Self {
            decoder: StreamingOutputDecoder::new(),
            partial: String::new(),
            max_line_bytes: max_line_bytes.max(64),
            pending_cr: false,
            cut_current: false,
        }
    }

    pub fn detected_encoding(&self) -> Option<StreamEncoding> {
        self.decoder.detected_encoding()
    }

    pub fn push(&mut self, bytes: &[u8], on_line: &mut impl FnMut(&str, bool)) {
        let decoded = self.decoder.push(bytes);
        self.push_decoded(&decoded, on_line);
    }

    pub fn finish(&mut self, on_line: &mut impl FnMut(&str, bool)) {
        let decoded = self.decoder.finish();
        self.push_decoded(&decoded, on_line);
        if self.pending_cr {
            self.pending_cr = false;
            self.emit_partial(on_line);
        } else if !self.partial.is_empty() {
            self.emit_partial(on_line);
        }
    }

    pub fn partial_text(&self) -> &str {
        &self.partial
    }

    fn push_decoded(&mut self, text: &str, on_line: &mut impl FnMut(&str, bool)) {
        for ch in text.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if ch == '\n' {
                    self.emit_partial(on_line);
                    continue;
                }
                self.emit_partial(on_line);
            }
            match ch {
                '\r' => {
                    self.pending_cr = true;
                }
                '\n' => {
                    self.emit_partial(on_line);
                }
                other => {
                    if self.partial.len() + other.len_utf8() > self.max_line_bytes {
                        self.cut_current = true;
                        self.emit_partial(on_line);
                    }
                    self.partial.push(other);
                }
            }
        }
    }

    fn emit_partial(&mut self, on_line: &mut impl FnMut(&str, bool)) {
        let cut = self.cut_current;
        self.cut_current = false;
        let line = std::mem::take(&mut self.partial);
        on_line(&line, cut);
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

/// Returns true when a 2-byte sequence looks like a natural uppercase accented letter immediately
/// followed by closing punctuation/quote/dash (e.g. `“CAFÉ”`, `“GÅ”`, `“NOËL”`).
fn is_natural_accented_letter_before_punctuation(b0: u8, b1: u8) -> bool {
    let accented_letter = matches!(
        b0,
        0xC4..=0xC6 | 0xC8..=0xCF | 0xD2..=0xD6 | 0xD8..=0xDC
    );
    let closing_punct = matches!(b1, 0x85 | 0x92 | 0x94 | 0x96 | 0x97 | 0x9B | 0xB7 | 0xBB);
    accented_letter && closing_punct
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
            let suppress = seq_len == 2
                && !prev_was_match
                && !next_is_match
                && cp_bytes[idx]
                    .zip(cp_bytes[idx + 1])
                    .is_some_and(|(b0, b1)| is_natural_accented_letter_before_punctuation(b0, b1));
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
        let pass2 = scan_single_mojibake(run);
        double_mojibake += pass2.single_count;
    }
    let replacement_chars = text.chars().filter(|&ch| ch == '\u{FFFD}').count();
    EncodingCorruptionCounts {
        single_mojibake: pass1.single_count,
        double_mojibake,
        replacement_chars,
    }
}

/// Count how many non-ASCII characters recovered from newly appearing mojibake in `after`
/// correspond to characters that disappeared from `before`.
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

/// Evaluate a proposed agent file write/edit against the file's pre-edit content (`None` for a new
/// file). Pre-existing mojibake or `U+FFFD` counts in `before` form the baseline, so untouched
/// damage produces [`EncodingGuardVerdict::Clean`].
pub fn evaluate_file_edit_encoding(before: Option<&str>, after: &str) -> EncodingGuardReport {
    let baseline = before.map(measure_encoding_corruption).unwrap_or_default();
    let pass1_after = scan_single_mojibake(after);
    let mut double_after = 0usize;
    for run in &pass1_after.unmangled_runs {
        double_after += scan_single_mojibake(run).single_count;
    }
    let proposed = EncodingCorruptionCounts {
        single_mojibake: pass1_after.single_count,
        double_mojibake: double_after,
        replacement_chars: after.chars().filter(|&ch| ch == '\u{FFFD}').count(),
    };
    let added = EncodingCorruptionCounts {
        single_mojibake: proposed
            .single_mojibake
            .saturating_sub(baseline.single_mojibake),
        double_mojibake: proposed
            .double_mojibake
            .saturating_sub(baseline.double_mojibake),
        replacement_chars: proposed
            .replacement_chars
            .saturating_sub(baseline.replacement_chars),
    };
    let corrupted_prior_chars = before
        .map(|prev| count_corrupted_prior_chars(prev, after, &pass1_after))
        .unwrap_or(0);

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

/// Read the pre-edit baseline of `path` (if it already exists) and evaluate `proposed` content.
pub fn check_agent_file_write(path: &Path, proposed: &str) -> io::Result<EncodingGuardReport> {
    let before = match fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Some(text)
        }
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
