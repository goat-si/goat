//! CommonMark fenced-code, streaming line-fingerprint, and internal context-tag scanning
//! primitives for [super::EchoLoopBreaker] and [super::strip_echoed_blocks_for_compaction].

/// Maximum bytes retained for an unfinished `<tag...>` candidate within a single line so an
/// unmatched `<` followed by megabytes of text never grows memory unboundedly.
pub(super) const MAX_TAG_TOKEN_BYTES: usize = 256;

/// Maximum prefix bytes kept for container/fence-opener classification on a single line.
pub(super) const MAX_LINE_PREFIX_BYTES: usize = 64;

/// Prefix bytes stored alongside the full-line hash to prevent accidental hash collisions without
/// storing unbounded line text in the sliding window.
const FINGERPRINT_PREFIX_BYTES: usize = 96;

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Strips CommonMark blockquote (`>`) and list-item (`- `, `* `, `+ `, `1. `, `1) `) container
/// prefixes from a line start, returning `(blockquote_depth, remainder)`.
pub(super) fn strip_container_prefixes(mut line: &str) -> (usize, &str) {
    let mut quote_depth = 0usize;
    loop {
        if let Some(after_quote) = strip_blockquote_step(line) {
            quote_depth += 1;
            line = after_quote;
            continue;
        }
        if let Some(after_list) = strip_list_marker_step(line) {
            line = after_list;
            continue;
        }
        break;
    }
    (quote_depth, line)
}

fn strip_blockquote_step(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return None;
        }
    }
    if bytes.get(spaces) != Some(&b'>') {
        return None;
    }
    let after = &line[spaces + 1..];
    Some(after.strip_prefix(' ').unwrap_or(after))
}

fn strip_list_marker_step(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return None;
        }
    }
    let rest = &line[spaces..];
    let rbytes = rest.as_bytes();
    let &first = rbytes.first()?;
    if matches!(first, b'-' | b'*' | b'+') {
        return matches!(rbytes.get(1), Some(b' ' | b'\t')).then_some(&rest[2..]);
    }
    if first.is_ascii_digit() {
        let mut digits = 0usize;
        while digits < rbytes.len() && digits < 9 && rbytes[digits].is_ascii_digit() {
            digits += 1;
        }
        if matches!(rbytes.get(digits), Some(b'.' | b')'))
            && matches!(rbytes.get(digits + 1), Some(b' ' | b'\t'))
        {
            return Some(&rest[digits + 2..]);
        }
    }
    None
}

/// Parses a CommonMark fence prefix (`0..=3` spaces after optional container prefixes, followed by
/// `>= 3` `` ` `` or `~`), returning `(blockquote_depth, fence_char, fence_len, rest)`.
pub(super) fn parse_fence_line(line: &str) -> Option<(usize, char, usize, &str)> {
    let (quote_depth, inner) = strip_container_prefixes(line);
    let bytes = inner.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return None;
        }
    }
    let after_spaces = &inner[spaces..];
    let fence_ch = after_spaces
        .chars()
        .next()
        .filter(|c| matches!(c, '`' | '~'))?;
    let count = after_spaces.chars().take_while(|c| *c == fence_ch).count();
    if count < 3 {
        return None;
    }
    let rest = &after_spaces[count * fence_ch.len_utf8()..];
    Some((quote_depth, fence_ch, count, rest))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpenFence {
    pub(super) ch: char,
    pub(super) len: usize,
    pub(super) quote_depth: usize,
}

/// CommonMark fenced code block tracker (`` ``` `` and `~~~`, including inside blockquotes/lists).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct FenceState {
    pub(super) open: Option<OpenFence>,
}

impl FenceState {
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(super) fn advance_line(&mut self, line: &str) -> bool {
        let (quote_depth, _) = strip_container_prefixes(line);
        if let Some(open) = self.open {
            if open.quote_depth > 0 && quote_depth < open.quote_depth {
                self.open = None;
                return self.try_open_fence(line);
            }
            if let Some((_, ch, count, rest)) = parse_fence_line(line)
                && ch == open.ch
                && count >= open.len
                && rest.bytes().all(|b| b == b' ' || b == b'\t')
            {
                self.open = None;
            }
            return true;
        }
        self.try_open_fence(line)
    }

    pub(super) fn try_open_fence(&mut self, line: &str) -> bool {
        let Some((quote_depth, ch, count, rest)) = parse_fence_line(line) else {
            return false;
        };
        if ch == '`' && rest.contains('`') {
            return false;
        }
        self.open = Some(OpenFence {
            ch,
            len: count,
            quote_depth,
        });
        true
    }
}

/// Streaming O(1)-memory fence-line classifier for an in-progress line of arbitrary length.
#[derive(Debug, Clone, Default)]
pub(super) struct StreamingFenceLine {
    prefix: String,
    prefix_full: bool,
    remainder_all_ws: bool,
    remainder_has_backtick: bool,
}

impl StreamingFenceLine {
    pub(super) fn reset(&mut self) {
        self.prefix.clear();
        self.prefix_full = false;
        self.remainder_all_ws = true;
        self.remainder_has_backtick = false;
    }

    pub(super) fn push(&mut self, piece: &str) {
        for ch in piece.chars() {
            if !self.prefix_full {
                if self.prefix.len() + ch.len_utf8() <= MAX_LINE_PREFIX_BYTES {
                    self.prefix.push(ch);
                    continue;
                }
                self.prefix_full = true;
            }
            if ch != ' ' && ch != '\t' {
                self.remainder_all_ws = false;
            }
            if ch == '`' {
                self.remainder_has_backtick = true;
            }
        }
    }

    pub(super) fn may_become_opening_fence(&self) -> bool {
        let (_, inner) = strip_container_prefixes(&self.prefix);
        let bytes = inner.as_bytes();
        let mut spaces = 0usize;
        while spaces < bytes.len() && bytes[spaces] == b' ' {
            spaces += 1;
            if spaces > 3 {
                return false;
            }
        }
        let after_spaces = &inner[spaces..];
        let Some(first) = after_spaces.chars().next() else {
            return !self.prefix_full;
        };
        if matches!(first, '>' | '-' | '*' | '+') || first.is_ascii_digit() {
            return !self.prefix_full && !after_spaces.contains('<');
        }
        if !matches!(first, '`' | '~') {
            return false;
        }
        let run = after_spaces.chars().take_while(|c| *c == first).count();
        if run == after_spaces.chars().count() {
            return true;
        }
        if run < 3 {
            return false;
        }
        let info = &after_spaces[run * first.len_utf8()..];
        !(first == '`' && (info.contains('`') || self.remainder_has_backtick))
    }

    pub(super) fn finish_into(&self, fence: &mut FenceState) -> bool {
        let (quote_depth, _) = strip_container_prefixes(&self.prefix);
        if let Some(open) = fence.open {
            if open.quote_depth > 0 && quote_depth < open.quote_depth {
                fence.open = None;
                return self.try_open_into(fence);
            }
            if let Some((_, ch, count, rest)) = parse_fence_line(&self.prefix)
                && ch == open.ch
                && count >= open.len
                && rest.bytes().all(|b| b == b' ' || b == b'\t')
                && self.remainder_all_ws
            {
                fence.open = None;
            }
            return true;
        }
        self.try_open_into(fence)
    }

    fn try_open_into(&self, fence: &mut FenceState) -> bool {
        let Some((quote_depth, ch, count, rest)) = parse_fence_line(&self.prefix) else {
            return false;
        };
        if ch == '`' && (rest.contains('`') || self.remainder_has_backtick) {
            return false;
        }
        fence.open = Some(OpenFence {
            ch,
            len: count,
            quote_depth,
        });
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct LineFingerprint {
    hash: u64,
    byte_len: usize,
    prefix: String,
}

impl LineFingerprint {
    pub(super) fn from_trimmed(trimmed: &str) -> Self {
        let mut end = trimmed.len().min(FINGERPRINT_PREFIX_BYTES);
        while end > 0 && !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            hash: fnv1a_64(trimmed.as_bytes()),
            byte_len: trimmed.len(),
            prefix: trimmed[..end].to_owned(),
        }
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = FNV1A_OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    hash
}

/// Streaming O(1)-memory trimmed line fingerprinter for lines of arbitrary length.
#[derive(Debug, Clone)]
pub(super) struct StreamingLineFingerprint {
    started: bool,
    hash: u64,
    byte_len: usize,
    char_len: usize,
    prefix: String,
    pending_ws: String,
    pending_ws_hash: u64,
    pending_ws_bytes: usize,
    pending_ws_chars: usize,
}

impl Default for StreamingLineFingerprint {
    fn default() -> Self {
        Self {
            started: false,
            hash: FNV1A_OFFSET_BASIS,
            byte_len: 0,
            char_len: 0,
            prefix: String::new(),
            pending_ws: String::new(),
            pending_ws_hash: FNV1A_OFFSET_BASIS,
            pending_ws_bytes: 0,
            pending_ws_chars: 0,
        }
    }
}

impl StreamingLineFingerprint {
    pub(super) fn reset(&mut self) {
        self.started = false;
        self.hash = FNV1A_OFFSET_BASIS;
        self.byte_len = 0;
        self.char_len = 0;
        self.prefix.clear();
        self.pending_ws.clear();
        self.pending_ws_hash = FNV1A_OFFSET_BASIS;
        self.pending_ws_bytes = 0;
        self.pending_ws_chars = 0;
    }

    pub(super) fn push(&mut self, piece: &str) {
        let mut buf = [0u8; 4];
        for ch in piece.chars() {
            if ch.is_whitespace() {
                if !self.started {
                    continue;
                }
                let encoded = ch.encode_utf8(&mut buf);
                if self.pending_ws.len() + encoded.len() <= FINGERPRINT_PREFIX_BYTES {
                    self.pending_ws.push(ch);
                }
                for &b in encoded.as_bytes() {
                    self.pending_ws_hash ^= u64::from(b);
                    self.pending_ws_hash = self.pending_ws_hash.wrapping_mul(FNV1A_PRIME);
                }
                self.pending_ws_bytes += encoded.len();
                self.pending_ws_chars += 1;
                continue;
            }
            if self.pending_ws_bytes > 0 {
                self.flush_pending_ws();
            }
            self.started = true;
            let encoded = ch.encode_utf8(&mut buf);
            for &b in encoded.as_bytes() {
                self.hash ^= u64::from(b);
                self.hash = self.hash.wrapping_mul(FNV1A_PRIME);
            }
            self.byte_len += encoded.len();
            self.char_len += 1;
            if self.prefix.len() + encoded.len() <= FINGERPRINT_PREFIX_BYTES {
                self.prefix.push(ch);
            }
        }
    }

    fn flush_pending_ws(&mut self) {
        if !self.pending_ws.is_empty() && self.pending_ws.len() == self.pending_ws_bytes {
            for &b in self.pending_ws.as_bytes() {
                self.hash ^= u64::from(b);
                self.hash = self.hash.wrapping_mul(FNV1A_PRIME);
            }
        } else {
            for b in self.pending_ws_hash.to_le_bytes() {
                self.hash ^= u64::from(b);
                self.hash = self.hash.wrapping_mul(FNV1A_PRIME);
            }
        }
        for ch in self.pending_ws.chars() {
            if self.prefix.len() + ch.len_utf8() <= FINGERPRINT_PREFIX_BYTES {
                self.prefix.push(ch);
            } else {
                break;
            }
        }
        self.byte_len += self.pending_ws_bytes;
        self.char_len += self.pending_ws_chars;
        self.pending_ws.clear();
        self.pending_ws_hash = FNV1A_OFFSET_BASIS;
        self.pending_ws_bytes = 0;
        self.pending_ws_chars = 0;
    }

    pub(super) fn finish(&self) -> (LineFingerprint, usize) {
        (
            LineFingerprint {
                hash: self.hash,
                byte_len: self.byte_len,
                prefix: self.prefix.clone(),
            },
            self.char_len,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TagMatch {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) closing: bool,
    pub(super) tag_index: usize,
}

/// Scans `text` in a single linear pass for complete `<tag...>` or `</tag>` tokens matching
/// `tags`, returning all matches and the byte offset safe to advance an incremental cursor to.
pub(super) fn scan_internal_tags(text: &str, tags: &[String]) -> (Vec<TagMatch>, usize) {
    let mut matches = Vec::new();
    let mut pos = 0usize;
    let mut safe_end = text.len();
    while let Some(rel) = text[pos..].find('<') {
        let start = pos + rel;
        let rest = &text[start + 1..];
        let Some(gt_rel) = rest.find('>') else {
            if text.len() - start <= MAX_TAG_TOKEN_BYTES {
                safe_end = start;
            }
            break;
        };
        let end = start + 1 + gt_rel + 1;
        if let Some((closing, tag_index)) = match_tag_inside(&rest[..gt_rel], tags) {
            matches.push(TagMatch {
                start,
                end,
                closing,
                tag_index,
            });
            pos = end;
        } else {
            pos = start + 1;
        }
    }
    (matches, safe_end)
}

fn match_tag_inside(inside: &str, tags: &[String]) -> Option<(bool, usize)> {
    let (closing, after_slash) = match inside.strip_prefix('/') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, inside),
    };
    if after_slash.is_empty() {
        return None;
    }
    let name_end = after_slash
        .find(|c: char| c.is_ascii_whitespace() || c == '/')
        .unwrap_or(after_slash.len());
    let name = &after_slash[..name_end];
    if closing && !after_slash[name_end..].trim().is_empty() {
        return None;
    }
    tags.iter()
        .enumerate()
        .find(|(_, candidate)| name.eq_ignore_ascii_case(candidate))
        .map(|(idx, _)| (closing, idx))
}

pub(super) fn clamp_char_boundary(text: &str, mut byte_idx: usize) -> usize {
    byte_idx = byte_idx.min(text.len());
    while byte_idx > 0 && !text.is_char_boundary(byte_idx) {
        byte_idx -= 1;
    }
    byte_idx
}

pub(super) fn split_lines_preserving_endings(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut start = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            lines.push(&text[start..=i]);
            start = i + 1;
        } else if bytes[i] == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                lines.push(&text[start..=i + 1]);
                i += 1;
                start = i + 1;
            } else {
                lines.push(&text[start..=i]);
                start = i + 1;
            }
        }
        i += 1;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

pub(super) fn split_line_ending(raw_line: &str) -> (&str, &str) {
    if let Some(body) = raw_line.strip_suffix("\r\n") {
        (body, "\r\n")
    } else if let Some(body) = raw_line.strip_suffix('\n') {
        (body, "\n")
    } else if let Some(body) = raw_line.strip_suffix('\r') {
        (body, "\r")
    } else {
        (raw_line, "")
    }
}
