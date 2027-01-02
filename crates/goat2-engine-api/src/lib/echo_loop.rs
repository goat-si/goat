//! Streaming context-tag and repeated-line echo-loop breaker, plus fence-aware pre-compaction
//! echo stripping.
//!
//! Feeds streamed assistant text deltas into [EchoLoopBreaker] to detect degenerate loops where a
//! model repeatedly echoes internal context tags (such as `<goat_memory>`, `<recalled_memories>`,
//! `<goat_context>`, or `<USER_REQUEST>`) or long identical non-fenced lines. When triggered, the
//! caller terminates only that degenerate response while keeping the session open, and strips any
//! echoed blocks prior to compaction via [strip_echoed_blocks_for_compaction].
//!
//! CommonMark fenced code blocks (`` ``` `` or `~~~`, up to 3 leading spaces, matching closing
//! fence of at least the opening length) are tracked strictly so fenced code never false-triggers
//! detection and is preserved byte-for-byte during compaction stripping.

use std::collections::{HashMap, VecDeque};

use goat2_contracts::{ProviderFailure, ProviderFailureClass};

/// Typed failure code emitted when a degenerate response is stopped for an echo loop.
pub const ECHO_LOOP_BROKEN: &str = "echo_loop_broken";

/// Default number of non-fenced internal context-tag echoes in one response that trip the breaker.
pub const DEFAULT_INTERNAL_TAG_ECHO_THRESHOLD: usize = 3;

/// Default number of identical long non-fenced lines within the sliding window that trip the
/// breaker.
pub const DEFAULT_REPEATED_LINE_THRESHOLD: usize = 4;

/// Minimum trimmed character length for a non-fenced line to participate in identical-line echo
/// detection.
pub const DEFAULT_MIN_IDENTICAL_LINE_CHARS: usize = 48;

/// Maximum number of recent long non-fenced lines tracked in the sliding window.
pub const DEFAULT_LINE_WINDOW: usize = 64;

/// Maximum in-progress line bytes buffered before scanning incrementally without a newline.
const MAX_LINE_BUFFER_BYTES: usize = 8192;

/// Tail bytes retained when compacting an oversized single line without newlines so a split
/// context tag at the chunk boundary is still detected.
const OVERSIZED_LINE_TAG_TAIL_BYTES: usize = 128;

/// Prefix bytes stored alongside the full-line hash to prevent accidental hash collisions without
/// storing unbounded line text in the sliding window.
const FINGERPRINT_PREFIX_BYTES: usize = 96;

/// Built-in internal context and prompt-envelope tag names (ASCII case-insensitive) that a normal
/// assistant reply should not repeatedly echo outside fenced code blocks.
pub const DEFAULT_INTERNAL_CONTEXT_TAGS: &[&str] = &[
    "goat_memory",
    "recalled_memories",
    "goat_context",
    "goat_session_instructions",
    "goat_skill",
    "goat_capability_update",
    "runtime_info",
    "worktree_rules",
    "remote_reports",
    "read_skills",
    "repository_instructions",
    "system-reminder",
    "system_message",
    "user_request",
    "additional_metadata",
    "user_query",
    "user_input",
    "user_message",
];

/// Configuration for [EchoLoopBreaker] and [strip_echoed_blocks_for_compaction].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EchoLoopConfig {
    /// Non-fenced internal context-tag echoes required to terminate the response (clamped >= 2).
    pub internal_tag_threshold: usize,
    /// Identical long non-fenced lines within [Self::line_window] required to terminate (clamped >= 2).
    pub repeated_line_threshold: usize,
    /// Minimum trimmed Unicode scalar length of a long non-fenced line (clamped >= 16).
    pub min_identical_line_chars: usize,
    /// Sliding window capacity for long non-fenced line fingerprints (clamped >= 8).
    pub line_window: usize,
    /// Optional additional internal tag names (ASCII case-insensitive) beyond
    /// [DEFAULT_INTERNAL_CONTEXT_TAGS].
    pub extra_tags: Vec<String>,
}

impl Default for EchoLoopConfig {
    fn default() -> Self {
        Self {
            internal_tag_threshold: DEFAULT_INTERNAL_TAG_ECHO_THRESHOLD,
            repeated_line_threshold: DEFAULT_REPEATED_LINE_THRESHOLD,
            min_identical_line_chars: DEFAULT_MIN_IDENTICAL_LINE_CHARS,
            line_window: DEFAULT_LINE_WINDOW,
            extra_tags: Vec::new(),
        }
    }
}

impl EchoLoopConfig {
    fn normalized_internal_tag_threshold(&self) -> usize {
        self.internal_tag_threshold.max(2)
    }

    fn normalized_repeated_line_threshold(&self) -> usize {
        self.repeated_line_threshold.max(2)
    }

    fn normalized_min_identical_line_chars(&self) -> usize {
        self.min_identical_line_chars.max(16)
    }

    fn normalized_line_window(&self) -> usize {
        self.line_window.max(8)
    }

    fn normalized_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = DEFAULT_INTERNAL_CONTEXT_TAGS
            .iter()
            .map(|tag| (*tag).to_owned())
            .collect();
        for extra in &self.extra_tags {
            let clean = extra.trim().to_ascii_lowercase();
            if !clean.is_empty() && !tags.iter().any(|existing| existing == &clean) {
                tags.push(clean);
            }
        }
        tags
    }
}

/// Why [EchoLoopBreaker] decided to terminate the current response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EchoLoopReason {
    /// Model output repeatedly echoed an internal context tag outside fenced code blocks.
    InternalContextTagEcho { tag: String, count: usize },
    /// Model output repeatedly emitted the same long non-fenced line.
    IdenticalLineEcho { count: usize, line_chars: usize },
}

/// Decision returned by [EchoLoopBreaker::feed_delta] and [EchoLoopBreaker::finish].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EchoLoopDecision {
    /// Output looks healthy so far; continue streaming this response.
    Continue,
    /// Echo loop detected; terminate only this degenerate response and keep the session open.
    TerminateResponse(EchoLoopReason),
    /// This response was already terminated; suppress any trailing deltas from it.
    AlreadyTerminated,
}

impl EchoLoopDecision {
    /// Returns `true` when this call newly triggered response termination.
    pub fn should_terminate(&self) -> bool {
        matches!(self, Self::TerminateResponse(_))
    }

    /// Returns `true` when this response is terminated (now or earlier).
    pub fn is_terminated(&self) -> bool {
        !matches!(self, Self::Continue)
    }
}

/// Fixed, value-free failure reported when a response is terminated for an echo loop.
pub fn echo_loop_failure(engine: &str) -> ProviderFailure {
    ProviderFailure {
        class: ProviderFailureClass::ProviderError,
        message: format!(
            "{engine} stopped this response: the model entered an echo loop. The session is still open; send your message again or rephrase it."
        ),
        code: Some(ECHO_LOOP_BROKEN.to_owned()),
        retryable: Some(true),
        reset_at: None,
        log: None,
    }
}

/// CommonMark fenced code block tracker (`` ``` `` and `~~~`, 0..=3 leading spaces).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FenceState {
    open: Option<(char, usize)>,
}

impl FenceState {
    fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Processes one complete line (without trailing `\n` or `\r`). Returns `true` when the line
    /// is part of a fenced code block (the opening fence, an interior line, or the closing fence)
    /// and must therefore never trigger echo detection or compaction stripping.
    fn advance_line(&mut self, line: &str) -> bool {
        let Some((ch, count, rest)) = parse_fence_prefix(line) else {
            return self.is_open();
        };
        match self.open {
            Some((open_ch, open_len)) => {
                if ch == open_ch
                    && count >= open_len
                    && rest.bytes().all(|b| b == b' ' || b == b'\t')
                {
                    self.open = None;
                }
                true
            }
            None => {
                if ch == '`' && rest.contains('`') {
                    return false;
                }
                self.open = Some((ch, count));
                true
            }
        }
    }
}

/// Parses a CommonMark fence prefix (`0..=3` ASCII spaces followed by `>= 3` `` ` `` or `~`).
fn parse_fence_prefix(line: &str) -> Option<(char, usize, &str)> {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return None;
        }
    }
    let after_spaces = &line[spaces..];
    let fence_ch = after_spaces
        .chars()
        .next()
        .filter(|c| matches!(c, '`' | '~'))?;
    let count = after_spaces.chars().take_while(|c| *c == fence_ch).count();
    if count < 3 {
        return None;
    }
    let rest = &after_spaces[count * fence_ch.len_utf8()..];
    Some((fence_ch, count, rest))
}

/// Returns `true` when an unfinished line might still turn into a CommonMark opening fence once
/// more characters arrive.
fn may_become_opening_fence(partial: &str) -> bool {
    let bytes = partial.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return false;
        }
    }
    let after_spaces = &partial[spaces..];
    if after_spaces.is_empty() {
        return true;
    }
    let Some(first) = after_spaces.chars().next() else {
        return true;
    };
    if !matches!(first, '`' | '~') {
        return false;
    }
    let run = after_spaces.chars().take_while(|c| *c == first).count();
    if run == after_spaces.chars().count() {
        return true;
    }
    run >= 3 && !(first == '`' && after_spaces[run..].contains('`'))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LineFingerprint {
    hash: u64,
    byte_len: usize,
    prefix: String,
}

impl LineFingerprint {
    fn from_trimmed(trimmed: &str) -> Self {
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
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TagMatch {
    start: usize,
    end: usize,
    closing: bool,
    tag_index: usize,
}

/// Scans `text` for complete `<tag...>` or `</tag>` tokens matching `tags`, returning all matches
/// and the byte offset safe to advance an incremental scan cursor to (stopping before any unclosed
/// `<` at the tail).
fn scan_internal_tags(text: &str, tags: &[String]) -> (Vec<TagMatch>, usize) {
    let mut matches = Vec::new();
    let mut pos = 0usize;
    let mut safe_end = text.len();
    while let Some(rel) = text[pos..].find('<') {
        let start = pos + rel;
        let rest = &text[start + 1..];
        let Some(gt_rel) = rest.find('>') else {
            safe_end = start;
            break;
        };
        let end = start + 1 + gt_rel + 1;
        let inside = &rest[..gt_rel];
        if let Some((closing, tag_index)) = match_tag_inside(inside, tags) {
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
    let trailing = &after_slash[name_end..];
    if closing && !trailing.trim().is_empty() {
        return None;
    }
    tags.iter()
        .enumerate()
        .find(|(_, candidate)| name.eq_ignore_ascii_case(candidate))
        .map(|(idx, _)| (closing, idx))
}

/// Streaming per-response echo-loop detector.
///
/// Create one per turn (or call [Self::reset] between turns on the same live session) and feed
/// every streamed assistant text delta through [Self::feed_delta].
#[derive(Debug, Clone)]
pub struct EchoLoopBreaker {
    tags: Vec<String>,
    internal_tag_threshold: usize,
    repeated_line_threshold: usize,
    min_identical_line_chars: usize,
    line_window: usize,
    fence: FenceState,
    pending_line: String,
    pending_scanned_bytes: usize,
    pending_truncated: bool,
    pending_cr: bool,
    open_tag_depths: Vec<usize>,
    tag_counts: Vec<usize>,
    recent_lines: VecDeque<LineFingerprint>,
    line_counts: HashMap<LineFingerprint, usize>,
    terminated: Option<EchoLoopReason>,
}

impl Default for EchoLoopBreaker {
    fn default() -> Self {
        Self::new(EchoLoopConfig::default())
    }
}

impl EchoLoopBreaker {
    /// Creates a new detector using `config`.
    pub fn new(config: EchoLoopConfig) -> Self {
        let tags = config.normalized_tags();
        let tag_len = tags.len();
        Self {
            tags,
            internal_tag_threshold: config.normalized_internal_tag_threshold(),
            repeated_line_threshold: config.normalized_repeated_line_threshold(),
            min_identical_line_chars: config.normalized_min_identical_line_chars(),
            line_window: config.normalized_line_window(),
            fence: FenceState::default(),
            pending_line: String::new(),
            pending_scanned_bytes: 0,
            pending_truncated: false,
            pending_cr: false,
            open_tag_depths: vec![0; tag_len],
            tag_counts: vec![0; tag_len],
            recent_lines: VecDeque::new(),
            line_counts: HashMap::new(),
            terminated: None,
        }
    }

    /// Resets per-response state so the same detector can guard the next response on a live
    /// session.
    pub fn reset(&mut self) {
        self.fence = FenceState::default();
        self.pending_line.clear();
        self.pending_scanned_bytes = 0;
        self.pending_truncated = false;
        self.pending_cr = false;
        self.open_tag_depths.fill(0);
        self.tag_counts.fill(0);
        self.recent_lines.clear();
        self.line_counts.clear();
        self.terminated = None;
    }

    /// Returns `true` when this response has already tripped the echo-loop breaker.
    pub fn is_terminated(&self) -> bool {
        self.terminated.is_some()
    }

    /// Returns the reason this response was terminated, if tripped.
    pub fn reason(&self) -> Option<&EchoLoopReason> {
        self.terminated.as_ref()
    }

    /// Returns `true` when the scanner is currently inside a CommonMark fenced code block.
    pub fn in_code_fence(&self) -> bool {
        self.fence.is_open()
    }

    /// Feeds one streamed assistant text chunk into the detector.
    pub fn feed_delta(&mut self, chunk: &str) -> EchoLoopDecision {
        if self.terminated.is_some() {
            return EchoLoopDecision::AlreadyTerminated;
        }
        if chunk.is_empty() {
            return EchoLoopDecision::Continue;
        }

        let mut rest = chunk;
        if self.pending_cr {
            self.pending_cr = false;
            if let Some(after_lf) = rest.strip_prefix('\n') {
                rest = after_lf;
            }
        }

        while !rest.is_empty() {
            if let Some(pos) = rest.find(['\n', '\r']) {
                let piece = &rest[..pos];
                let delim = rest.as_bytes()[pos];
                rest = &rest[pos + 1..];
                if delim == b'\r' {
                    if let Some(after_lf) = rest.strip_prefix('\n') {
                        rest = after_lf;
                    } else if rest.is_empty() {
                        self.pending_cr = true;
                    }
                }
                self.pending_line.push_str(piece);
                let line = std::mem::take(&mut self.pending_line);
                let scanned = std::mem::take(&mut self.pending_scanned_bytes);
                let truncated = std::mem::take(&mut self.pending_truncated);
                if let Some(reason) = self.process_complete_line(&line, scanned, truncated) {
                    self.terminated = Some(reason.clone());
                    return EchoLoopDecision::TerminateResponse(reason);
                }
            } else {
                self.pending_line.push_str(rest);
                rest = "";
                if let Some(reason) = self.scan_pending_line_incremental() {
                    self.terminated = Some(reason.clone());
                    return EchoLoopDecision::TerminateResponse(reason);
                }
            }
        }

        EchoLoopDecision::Continue
    }

    /// Evaluates any trailing non-newline-terminated line at the end of a response.
    pub fn finish(&mut self) -> EchoLoopDecision {
        if self.terminated.is_some() {
            return EchoLoopDecision::AlreadyTerminated;
        }
        self.pending_cr = false;
        if self.pending_line.is_empty() {
            return EchoLoopDecision::Continue;
        }
        let line = std::mem::take(&mut self.pending_line);
        let scanned = std::mem::take(&mut self.pending_scanned_bytes);
        let truncated = std::mem::take(&mut self.pending_truncated);
        if let Some(reason) = self.process_complete_line(&line, scanned, truncated) {
            self.terminated = Some(reason.clone());
            return EchoLoopDecision::TerminateResponse(reason);
        }
        EchoLoopDecision::Continue
    }

    fn process_complete_line(
        &mut self,
        line: &str,
        already_scanned: usize,
        truncated: bool,
    ) -> Option<EchoLoopReason> {
        if !truncated && self.fence.advance_line(line) {
            return None;
        }
        if self.fence.is_open() {
            return None;
        }

        let tail_start = already_scanned.min(line.len());
        if let Some(reason) = self.record_tags_in_slice(&line[tail_start..]) {
            return Some(reason);
        }

        if truncated {
            return None;
        }
        let trimmed = line.trim();
        let char_len = trimmed.chars().count();
        if char_len < self.min_identical_line_chars {
            return None;
        }
        let fp = LineFingerprint::from_trimmed(trimmed);
        if self.recent_lines.len() >= self.line_window
            && let Some(evicted) = self.recent_lines.pop_front()
            && let Some(count) = self.line_counts.get_mut(&evicted)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.line_counts.remove(&evicted);
            }
        }
        self.recent_lines.push_back(fp.clone());
        let entry = self.line_counts.entry(fp).or_insert(0);
        *entry = entry.saturating_add(1);
        let count = *entry;
        (count >= self.repeated_line_threshold).then_some(EchoLoopReason::IdenticalLineEcho {
            count,
            line_chars: char_len,
        })
    }

    fn scan_pending_line_incremental(&mut self) -> Option<EchoLoopReason> {
        if self.fence.is_open() {
            if self.pending_line.len() > MAX_LINE_BUFFER_BYTES {
                // Inside a fence, a line this long cannot be a closing fence unless it only had
                // fence characters and whitespace; keep memory bounded without altering fence state.
                self.pending_line.clear();
                self.pending_scanned_bytes = 0;
                self.pending_truncated = true;
            }
            return None;
        }
        if !self.pending_truncated && may_become_opening_fence(&self.pending_line) {
            return None;
        }
        let start = self.pending_scanned_bytes.min(self.pending_line.len());
        let (matches, rel_safe_end) = scan_internal_tags(&self.pending_line[start..], &self.tags);
        let mut trigger = None;
        for m in matches {
            if let Some(reason) = self.record_tag_match(m.tag_index, m.closing) {
                trigger = Some(reason);
                break;
            }
        }
        self.pending_scanned_bytes = start + rel_safe_end;
        if trigger.is_some() {
            return trigger;
        }

        if self.pending_line.len() > MAX_LINE_BUFFER_BYTES {
            let keep_from = self
                .pending_line
                .len()
                .saturating_sub(OVERSIZED_LINE_TAG_TAIL_BYTES)
                .min(self.pending_scanned_bytes);
            let mut drain_to = keep_from;
            while drain_to < self.pending_line.len()
                && !self.pending_line.is_char_boundary(drain_to)
            {
                drain_to += 1;
            }
            self.pending_line.drain(..drain_to);
            self.pending_scanned_bytes = self.pending_scanned_bytes.saturating_sub(drain_to);
            self.pending_truncated = true;
        }
        None
    }

    fn record_tags_in_slice(&mut self, slice: &str) -> Option<EchoLoopReason> {
        let (matches, _) = scan_internal_tags(slice, &self.tags);
        let mut trigger = None;
        for m in matches {
            if let Some(reason) = self.record_tag_match(m.tag_index, m.closing) {
                trigger = Some(reason);
                break;
            }
        }
        trigger
    }

    fn record_tag_match(&mut self, tag_index: usize, closing: bool) -> Option<EchoLoopReason> {
        if closing {
            if self.open_tag_depths[tag_index] > 0 {
                self.open_tag_depths[tag_index] -= 1;
                return None;
            }
        } else {
            self.open_tag_depths[tag_index] = self.open_tag_depths[tag_index].saturating_add(1);
        }
        self.tag_counts[tag_index] = self.tag_counts[tag_index].saturating_add(1);
        let count = self.tag_counts[tag_index];
        (count >= self.internal_tag_threshold).then(|| EchoLoopReason::InternalContextTagEcho {
            tag: self.tags[tag_index].clone(),
            count,
        })
    }
}

/// Output of [strip_echoed_blocks_for_compaction].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionSanitizeResult {
    /// Text ready for compaction, with echoed blocks removed and fenced code untouched.
    pub text: String,
    /// Number of echoed internal context-tag blocks (or unmatched tag lines) stripped.
    pub stripped_tag_blocks: usize,
    /// Number of excess repeated long non-fenced lines stripped.
    pub stripped_repeated_lines: usize,
    /// `true` when any echoed content was removed.
    pub modified: bool,
}

/// Strips echoed internal context-tag blocks and excess repeated long non-fenced lines from
/// assistant text prior to compaction.
///
/// Guarantees:
/// - Fenced code blocks (`` ``` `` / `~~~`, including nested fences) are preserved byte-for-byte.
/// - Idempotent: running this function twice yields identical text with `modified == false` on the
///   second call.
pub fn strip_echoed_blocks_for_compaction(
    text: &str,
    config: &EchoLoopConfig,
) -> CompactionSanitizeResult {
    let tags = config.normalized_tags();
    let repeated_threshold = config.normalized_repeated_line_threshold();
    let min_chars = config.normalized_min_identical_line_chars();

    let (after_tags, stripped_tag_blocks) = strip_tag_blocks_pass(text, &tags);
    let (cleaned, stripped_repeated_lines) =
        strip_repeated_lines_pass(&after_tags, repeated_threshold, min_chars);

    let modified = stripped_tag_blocks > 0 || stripped_repeated_lines > 0;
    let final_text = if modified { cleaned } else { text.to_owned() };

    CompactionSanitizeResult {
        text: final_text,
        stripped_tag_blocks,
        stripped_repeated_lines,
        modified,
    }
}

fn strip_tag_blocks_pass(text: &str, tags: &[String]) -> (String, usize) {
    let mut fence = FenceState::default();
    let mut open_tag: Option<usize> = None;
    let mut stripped = 0usize;
    let mut out = String::with_capacity(text.len());

    for raw_line in split_lines_preserving_endings(text) {
        let (body, ending) = split_line_ending(raw_line);
        if open_tag.is_none() && fence.advance_line(body) {
            out.push_str(raw_line);
            continue;
        }
        let mut cursor = 0usize;
        let mut kept = String::new();
        let mut line_touched = false;

        while cursor < body.len() {
            if let Some(tag_idx) = open_tag {
                let (matches, _) = scan_internal_tags(&body[cursor..], tags);
                if let Some(close) = matches
                    .into_iter()
                    .find(|m| m.closing && m.tag_index == tag_idx)
                {
                    open_tag = None;
                    cursor += close.end;
                    line_touched = true;
                } else {
                    cursor = body.len();
                    line_touched = true;
                }
                continue;
            }

            let (matches, _) = scan_internal_tags(&body[cursor..], tags);
            let Some(first) = matches.into_iter().next() else {
                kept.push_str(&body[cursor..]);
                break;
            };
            kept.push_str(&body[cursor..cursor + first.start]);
            stripped += 1;
            line_touched = true;
            cursor += first.end;
            if !first.closing {
                open_tag = Some(first.tag_index);
            }
        }

        if !line_touched {
            out.push_str(raw_line);
        } else if !kept.trim().is_empty() {
            out.push_str(kept.trim_end());
            out.push_str(ending);
        }
    }

    (out, stripped)
}

fn strip_repeated_lines_pass(
    text: &str,
    repeated_threshold: usize,
    min_chars: usize,
) -> (String, usize) {
    let lines = split_lines_preserving_endings(text);
    let mut fence = FenceState::default();
    let mut totals: HashMap<LineFingerprint, usize> = HashMap::new();
    let mut line_fps: Vec<Option<LineFingerprint>> = Vec::with_capacity(lines.len());

    for raw_line in &lines {
        let (body, _) = split_line_ending(raw_line);
        if fence.advance_line(body) {
            line_fps.push(None);
            continue;
        }
        let trimmed = body.trim();
        if trimmed.chars().count() >= min_chars {
            let fp = LineFingerprint::from_trimmed(trimmed);
            *totals.entry(fp.clone()).or_insert(0) += 1;
            line_fps.push(Some(fp));
        } else {
            line_fps.push(None);
        }
    }

    let mut seen: HashMap<LineFingerprint, usize> = HashMap::new();
    let mut stripped = 0usize;
    let mut out = String::with_capacity(text.len());
    for (raw_line, fp_opt) in lines.into_iter().zip(line_fps) {
        if let Some(fp) = fp_opt
            && totals.get(&fp).copied().unwrap_or(0) >= repeated_threshold
        {
            let count = seen.entry(fp).or_insert(0);
            *count += 1;
            if *count > 1 {
                stripped += 1;
                continue;
            }
        }
        out.push_str(raw_line);
    }

    (out, stripped)
}

fn split_lines_preserving_endings(text: &str) -> Vec<&str> {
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

fn split_line_ending(raw_line: &str) -> (&str, &str) {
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

#[cfg(test)]
#[path = "echo_loop_tests.rs"]
mod tests;
