//! CommonMark fenced-code, streaming line-fingerprint, and internal context-tag scanning
//! primitives for [super::EchoLoopBreaker] and [super::strip_echoed_blocks_for_compaction].

/// Maximum bytes retained for an unfinished `<tag...>` candidate within a single line before
/// transitioning a matched long opening tag into O(1) attribute-skipping state.
pub(super) const MAX_TAG_TOKEN_BYTES: usize = 256;

/// Maximum prefix bytes kept for container/fence-opener classification on a single line.
pub(super) const MAX_LINE_PREFIX_BYTES: usize = 64;

/// Prefix bytes stored alongside the full-line hash to prevent accidental hash collisions without
/// storing unbounded line text in the sliding window.
const FINGERPRINT_PREFIX_BYTES: usize = 96;

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Strips CommonMark blockquote (`>`) and list-item (`- `, `* `, `+ `, `1. `, `1) `) container
/// prefixes from a line start, returning `(blockquote_depth, list_indent_cols, remainder)`.
pub(super) fn strip_container_prefixes(mut line: &str) -> (usize, usize, &str) {
    let mut quote_depth = 0usize;
    let mut list_indent = 0usize;
    loop {
        if let Some(after_quote) = strip_blockquote_step(line) {
            quote_depth += 1;
            list_indent = 0;
            line = after_quote;
            continue;
        }
        if let Some((indent, after_list)) = strip_list_marker_step(line) {
            list_indent = list_indent.saturating_add(indent);
            line = after_list;
            continue;
        }
        break;
    }
    (quote_depth, list_indent, line)
}

/// Strips at most `max_quotes` blockquote (`>`) prefixes from `line`, returning
/// `(stripped_quotes, remainder)`.
pub(super) fn strip_exact_blockquotes(mut line: &str, max_quotes: usize) -> (usize, &str) {
    let mut depth = 0usize;
    while depth < max_quotes {
        let Some(after) = strip_blockquote_step(line) else {
            break;
        };
        depth += 1;
        line = after;
    }
    (depth, line)
}

/// Strips up to `max_spaces` leading ASCII spaces (for list-item continuation indentation).
fn strip_up_to_spaces(line: &str, max_spaces: usize) -> &str {
    let bytes = line.as_bytes();
    let mut n = 0usize;
    while n < bytes.len() && n < max_spaces && bytes[n] == b' ' {
        n += 1;
    }
    line.get(n..).unwrap_or("")
}

fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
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
    let after = line.get(spaces + 1..)?;
    Some(after.strip_prefix(' ').unwrap_or(after))
}

/// Strips a CommonMark list marker (`- `, `* `, `+ `, `1. `, `1) `) with `0..=3` leading spaces,
/// returning `(content_indent_columns, remainder)`.
fn strip_list_marker_step(line: &str) -> Option<(usize, &str)> {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return None;
        }
    }
    let rest = line.get(spaces..)?;
    let rbytes = rest.as_bytes();
    let &first = rbytes.first()?;
    if matches!(first, b'-' | b'*' | b'+') {
        if matches!(rbytes.get(1), Some(b' ' | b'\t')) {
            return rest.get(2..).map(|after| (spaces + 2, after));
        }
        return None;
    }
    if first.is_ascii_digit() {
        let mut digits = 0usize;
        while digits < rbytes.len() && digits < 9 && rbytes[digits].is_ascii_digit() {
            digits += 1;
        }
        if matches!(rbytes.get(digits), Some(b'.' | b')'))
            && matches!(rbytes.get(digits + 1), Some(b' ' | b'\t'))
        {
            return rest
                .get(digits + 2..)
                .map(|after| (spaces + digits + 2, after));
        }
    }
    None
}

/// Parses a CommonMark fence prefix (`0..=3` spaces followed by `>= 3` `` ` `` or `~`) from an
/// already container-stripped slice, returning `(fence_char, fence_len, rest)`.
fn parse_raw_fence(inner: &str) -> Option<(char, usize, &str)> {
    let bytes = inner.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return None;
        }
    }
    let after_spaces = inner.get(spaces..)?;
    let fence_ch = after_spaces
        .chars()
        .next()
        .filter(|c| matches!(c, '`' | '~'))?;
    let count = after_spaces.chars().take_while(|c| *c == fence_ch).count();
    if count < 3 {
        return None;
    }
    let rest = after_spaces.get(count * fence_ch.len_utf8()..)?;
    Some((fence_ch, count, rest))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpenFence {
    pub(super) ch: char,
    pub(super) len: usize,
    pub(super) outer_quotes: usize,
    pub(super) list_indent: usize,
    pub(super) inner_quotes: usize,
}

impl OpenFence {
    pub(super) fn total_quotes(self) -> usize {
        self.outer_quotes.saturating_add(self.inner_quotes)
    }
}

/// Strips `outer_quotes` blockquotes, then `list_indent` spaces (requiring `>= list_indent`
/// spaces when `inner_quotes > 0`), then `inner_quotes` blockquotes.
///
/// Returns `Ok(remainder)` when still inside the open fence's container, or `Err(outer_exited)`
/// when an enclosing blockquote exited (`outer_exited == true` when an outer quote exited,
/// `false` when only an inner quote nested inside a list exited).
fn strip_open_fence_container(line: &str, open: OpenFence) -> Result<&str, bool> {
    let (outer, after_outer) = strip_exact_blockquotes(line, open.outer_quotes);
    if outer < open.outer_quotes {
        return Err(true);
    }
    if open.inner_quotes == 0 {
        return Ok(strip_up_to_spaces(after_outer, open.list_indent));
    }
    if leading_spaces(after_outer) < open.list_indent {
        return Err(false);
    }
    let after_indent = strip_up_to_spaces(after_outer, open.list_indent);
    let (inner, after_inner) = strip_exact_blockquotes(after_indent, open.inner_quotes);
    if inner < open.inner_quotes {
        return Err(false);
    }
    Ok(after_inner)
}

/// Resolves container prefixes for a potential opening fence line, honoring both quoted list
/// continuations (`> 10. Ex\n>\n>     ~~~`) and blockquotes nested inside a list continuation
/// (`- Ex\n\n  > ~~~` / `10. Ex\n\n    > ~~~`).
fn resolve_opening_candidate(
    line: &str,
    active_list_indent: usize,
    active_list_quote_depth: usize,
) -> (usize, usize, usize, &str) {
    let (quote_depth, marker_indent, after_containers) = strip_container_prefixes(line);
    if marker_indent > 0 {
        return (quote_depth, marker_indent, 0, after_containers);
    }
    if active_list_indent > 0 {
        let (outer, after_outer) = strip_exact_blockquotes(line, active_list_quote_depth);
        if outer == active_list_quote_depth && leading_spaces(after_outer) >= active_list_indent {
            let dedented = strip_up_to_spaces(after_outer, active_list_indent);
            let (inner_quotes, inner_list, candidate) = strip_container_prefixes(dedented);
            let total_indent = active_list_indent.saturating_add(inner_list);
            if inner_quotes > 0 {
                return (outer, active_list_indent, inner_quotes, candidate);
            }
            return (outer, total_indent, 0, candidate);
        }
    }
    (quote_depth, 0, 0, after_containers)
}

/// CommonMark fenced code block tracker (`` ``` `` and `~~~`, including inside blockquotes, list
/// items, and indented list continuations).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct FenceState {
    pub(super) open: Option<OpenFence>,
    /// Active list-item continuation column indent (0 when outside a list item).
    list_indent: usize,
    /// Blockquote nesting depth at which [Self::list_indent] was established.
    list_quote_depth: usize,
}

impl FenceState {
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Updates `list_indent` and `list_quote_depth` for a non-fenced line.
    fn note_non_fence_line(&mut self, line: &str) {
        let (quote_depth, marker_indent, rest) = strip_container_prefixes(line);
        if marker_indent > 0 {
            self.list_indent = marker_indent;
            self.list_quote_depth = quote_depth;
            return;
        }
        let (stripped_quotes, after_quotes) = strip_exact_blockquotes(line, self.list_quote_depth);
        if self.list_indent > 0 && stripped_quotes < self.list_quote_depth {
            self.list_indent = 0;
            self.list_quote_depth = 0;
            return;
        }
        if rest.trim().is_empty() {
            return;
        }
        if self.list_indent > 0 && leading_spaces(after_quotes) < self.list_indent {
            self.list_indent = 0;
            self.list_quote_depth = 0;
        }
    }

    pub(super) fn advance_line(&mut self, line: &str) -> bool {
        if let Some(open) = self.open {
            match strip_open_fence_container(line, open) {
                Err(outer_exited) => {
                    // Preserve parent list continuation state when only an inner quote exited;
                    // normal non-fenced handling below expires it if indentation drops.
                    self.clear_for_blockquote_exit(outer_exited);
                }
                Ok(inner) => {
                    if let Some((ch, count, rest)) = parse_raw_fence(inner)
                        && ch == open.ch
                        && count >= open.len
                        && rest.bytes().all(|b| b == b' ' || b == b'\t')
                    {
                        self.open = None;
                    }
                    return true;
                }
            }
        }
        if self.try_open_fence(line) {
            return true;
        }
        self.note_non_fence_line(line);
        false
    }

    pub(super) fn try_open_fence(&mut self, line: &str) -> bool {
        let (outer_quotes, effective_indent, inner_quotes, candidate) =
            resolve_opening_candidate(line, self.list_indent, self.list_quote_depth);
        let Some((ch, count, rest)) = parse_raw_fence(candidate) else {
            return false;
        };
        if ch == '`' && rest.contains('`') {
            return false;
        }
        self.list_indent = effective_indent;
        self.list_quote_depth = outer_quotes;
        self.open = Some(OpenFence {
            ch,
            len: count,
            outer_quotes,
            list_indent: effective_indent,
            inner_quotes,
        });
        true
    }
}

/// Streaming O(1)-memory fence-line classifier for an in-progress line of arbitrary length.
///
/// Tracks arbitrarily long fence runs (including `> 64` backticks/tildes), list-item continuation
/// indentation, blockquote exits, and arbitrarily long trailing whitespace/info strings in O(1)
/// memory.
#[derive(Debug, Clone, Default)]
pub(super) struct StreamingFenceLine {
    prefix: String,
    prefix_full: bool,
    overflow_fence_char: Option<char>,
    overflow_fence_extra: usize,
    in_overflow_fence_run: bool,
    remainder_all_ws: bool,
    remainder_has_backtick: bool,
}

impl StreamingFenceLine {
    pub(super) fn reset(&mut self) {
        self.prefix.clear();
        self.prefix_full = false;
        self.overflow_fence_char = None;
        self.overflow_fence_extra = 0;
        self.in_overflow_fence_run = false;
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
                let tail_ch = self.prefix.chars().next_back();
                if matches!(tail_ch, Some('`' | '~')) {
                    self.overflow_fence_char = tail_ch;
                    self.in_overflow_fence_run = true;
                }
            }
            if self.in_overflow_fence_run {
                if Some(ch) == self.overflow_fence_char {
                    self.overflow_fence_extra = self.overflow_fence_extra.saturating_add(1);
                    continue;
                }
                self.in_overflow_fence_run = false;
            }
            if ch != ' ' && ch != '\t' {
                self.remainder_all_ws = false;
            }
            if ch == '`' {
                self.remainder_has_backtick = true;
            }
        }
    }

    /// Returns `Some(outer_exited)` when this unfinished line has definitely exited an enclosing
    /// blockquote of `open` (`true` for outer quote exit, `false` for inner-quote-only exit), or
    /// `None` if still inside or ambiguous.
    pub(super) fn exited_blockquote(&self, open: OpenFence) -> Option<bool> {
        if open.total_quotes() == 0 {
            return None;
        }
        let (outer, after_outer) = strip_exact_blockquotes(&self.prefix, open.outer_quotes);
        if outer < open.outer_quotes {
            let spaces = leading_spaces(after_outer);
            return (!(spaces == after_outer.len() && spaces <= 3 && !self.prefix_full))
                .then_some(true);
        }
        if open.inner_quotes == 0 {
            return None;
        }
        let indent = leading_spaces(after_outer);
        if indent < open.list_indent {
            // Still might receive enough spaces if all arrived chars are spaces.
            return (indent != after_outer.len() || self.prefix_full).then_some(false);
        }
        let after_indent = strip_up_to_spaces(after_outer, open.list_indent);
        let (inner, after_inner) = strip_exact_blockquotes(after_indent, open.inner_quotes);
        if inner >= open.inner_quotes {
            return None;
        }
        let spaces = leading_spaces(after_inner);
        (!(spaces == after_inner.len() && spaces <= 3 && !self.prefix_full)).then_some(false)
    }

    fn effective_fence_from_inner<'a>(&self, inner: &'a str) -> Option<(char, usize, &'a str)> {
        let (ch, count, rest) = parse_raw_fence(inner)?;
        let total = if rest.is_empty() && self.overflow_fence_char == Some(ch) {
            count.saturating_add(self.overflow_fence_extra)
        } else {
            count
        };
        Some((ch, total, rest))
    }

    pub(super) fn may_become_opening_fence(
        &self,
        list_indent: usize,
        list_quote_depth: usize,
    ) -> bool {
        let (_, _, _, inner) =
            resolve_opening_candidate(&self.prefix, list_indent, list_quote_depth);
        let bytes = inner.as_bytes();
        let mut spaces = 0usize;
        while spaces < bytes.len() && bytes[spaces] == b' ' {
            spaces += 1;
            if spaces > 3 {
                return false;
            }
        }
        let after_spaces = inner.get(spaces..).unwrap_or("");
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
            if self.prefix_full && first == '`' && self.remainder_has_backtick {
                return false;
            }
            return true;
        }
        if run < 3 {
            return false;
        }
        let info = after_spaces.get(run * first.len_utf8()..).unwrap_or("");
        !(first == '`' && (info.contains('`') || self.remainder_has_backtick))
    }

    pub(super) fn finish_into(&self, fence: &mut FenceState) -> bool {
        if let Some(open) = fence.open {
            match strip_open_fence_container(&self.prefix, open) {
                Err(outer_exited) => {
                    fence.clear_for_blockquote_exit(outer_exited);
                }
                Ok(inner) => {
                    if let Some((ch, count, rest)) = self.effective_fence_from_inner(inner)
                        && ch == open.ch
                        && count >= open.len
                        && rest.bytes().all(|b| b == b' ' || b == b'\t')
                        && self.remainder_all_ws
                    {
                        fence.open = None;
                    }
                    return true;
                }
            }
        }
        if self.try_open_into(fence) {
            return true;
        }
        fence.note_non_fence_line(&self.prefix);
        false
    }

    fn try_open_into(&self, fence: &mut FenceState) -> bool {
        let (outer_quotes, effective_indent, inner_quotes, candidate) =
            resolve_opening_candidate(&self.prefix, fence.list_indent, fence.list_quote_depth);
        let Some((ch, count, rest)) = self.effective_fence_from_inner(candidate) else {
            return false;
        };
        if ch == '`' && (rest.contains('`') || self.remainder_has_backtick) {
            return false;
        }
        fence.list_indent = effective_indent;
        fence.list_quote_depth = outer_quotes;
        fence.open = Some(OpenFence {
            ch,
            len: count,
            outer_quotes,
            list_indent: effective_indent,
            inner_quotes,
        });
        true
    }
}

impl FenceState {
    pub(super) fn list_indent(&self) -> usize {
        self.list_indent
    }

    pub(super) fn list_quote_depth(&self) -> usize {
        self.list_quote_depth
    }

    pub(super) fn clear_for_blockquote_exit(&mut self, outer_exited: bool) {
        self.open = None;
        if outer_exited {
            self.list_indent = 0;
            self.list_quote_depth = 0;
        }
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

/// Unclosed tag state returned by [scan_internal_tags] when an opening `<tag ...` exceeded
/// [MAX_TAG_TOKEN_BYTES] before `>` arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PendingLongTag {
    pub(super) closing: bool,
    pub(super) tag_index: usize,
}

/// Scans `text` in a single strict O(n) pass for complete `<tag...>` or `</tag>` tokens matching
/// `tags`, returning `(matches, safe_end, pending_long_tag)`.
///
/// When an unclosed `<` exceeds [MAX_TAG_TOKEN_BYTES] without `>`, if its already-arrived tag
/// name matches one of `tags`, `pending_long_tag` captures that match in O(1) memory so a `>`
/// arriving in a later delta still records the tag without unbounded attribute buffering.
pub(super) fn scan_internal_tags(
    text: &str,
    tags: &[String],
) -> (Vec<TagMatch>, usize, Option<PendingLongTag>) {
    let mut matches = Vec::new();
    let mut pos = 0usize;
    let mut safe_end = text.len();
    let mut pending_long = None;
    while let Some(rel) = text[pos..].find('<') {
        let start = pos + rel;
        let rest = &text[start + 1..];
        let Some(delim_rel) = rest.find(['<', '>']) else {
            if text.len() - start <= MAX_TAG_TOKEN_BYTES {
                safe_end = start;
            } else if let Some((closing, tag_index)) = match_unclosed_tag_prefix(rest, tags) {
                pending_long = Some(PendingLongTag { closing, tag_index });
            }
            break;
        };
        if rest.as_bytes()[delim_rel] == b'<' {
            pos = start + 1 + delim_rel;
            continue;
        }
        let end = start + 1 + delim_rel + 1;
        if let Some((closing, tag_index)) = match_tag_inside(&rest[..delim_rel], tags) {
            matches.push(TagMatch {
                start,
                end,
                closing,
                tag_index,
            });
        }
        pos = end;
    }
    (matches, safe_end, pending_long)
}

/// Matches a tag name whose delimiter (`whitespace` or `/`) has already arrived inside an unclosed
/// `<tag ...` longer than [MAX_TAG_TOKEN_BYTES].
fn match_unclosed_tag_prefix(inside: &str, tags: &[String]) -> Option<(bool, usize)> {
    let (closing, after_slash) = match inside.strip_prefix('/') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, inside),
    };
    let name_end = after_slash.find(|c: char| c.is_ascii_whitespace() || c == '/')?;
    let name = &after_slash[..name_end];
    if closing && !after_slash[name_end..].trim().is_empty() {
        return None;
    }
    tags.iter()
        .enumerate()
        .find(|(_, candidate)| name.eq_ignore_ascii_case(candidate))
        .map(|(idx, _)| (closing, idx))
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
