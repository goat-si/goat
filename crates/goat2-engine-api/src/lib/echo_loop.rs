//! Streaming context-tag and repeated-line echo-loop breaker, plus fence-aware pre-compaction
//! echo stripping.
//!
//! Feeds streamed assistant text deltas into [EchoLoopBreaker] to detect degenerate loops where a
//! model repeatedly echoes internal context tags (such as `<goat_memory>`, `<recalled_memories>`,
//! `<goat_context>`, or `<USER_REQUEST>`) or long identical non-fenced lines. When triggered, the
//! caller terminates only that degenerate response while keeping the session open, and strips any
//! echoed blocks prior to compaction via [strip_echoed_blocks_for_compaction] or
//! [EchoLoopBreaker::sanitize_for_compaction].
//!
//! CommonMark fenced code blocks (`` ``` `` or `~~~`, including inside blockquotes `>` and list
//! items `-`/`*`/`+`/`1.`, with 0..=3 leading spaces and matching closing fence of at least the
//! opening length) are tracked strictly in O(1) memory per line so fenced code never
//! false-triggers detection and is preserved byte-for-byte during compaction stripping.

#[path = "echo_loop_fence.rs"]
mod fence;

use std::collections::{HashMap, VecDeque};

use fence::{
    FenceState, LineFingerprint, MAX_LINE_PREFIX_BYTES, MAX_TAG_TOKEN_BYTES, PendingLongTag,
    StreamingFenceLine, StreamingLineFingerprint, clamp_char_boundary, scan_internal_tags,
    split_line_ending, split_lines_preserving_endings,
};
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

/// Streaming per-response echo-loop detector.
///
/// Create one per turn (or call [Self::reset] between turns on the same live session) and feed
/// every streamed assistant text delta through [Self::feed_delta] or
/// [Self::feed_delta_with_prefix].
#[derive(Debug, Clone)]
pub struct EchoLoopBreaker {
    config: EchoLoopConfig,
    tags: Vec<String>,
    internal_tag_threshold: usize,
    repeated_line_threshold: usize,
    min_identical_line_chars: usize,
    line_window: usize,
    fence: FenceState,
    fence_line: StreamingFenceLine,
    line_fp: StreamingLineFingerprint,
    tag_tail: String,
    deferred_fence_prefix: String,
    pending_long_tag: Option<PendingLongTag>,
    line_has_bytes: bool,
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
        let internal_tag_threshold = config.normalized_internal_tag_threshold();
        let repeated_line_threshold = config.normalized_repeated_line_threshold();
        let min_identical_line_chars = config.normalized_min_identical_line_chars();
        let line_window = config.normalized_line_window();
        Self {
            config,
            tags,
            internal_tag_threshold,
            repeated_line_threshold,
            min_identical_line_chars,
            line_window,
            fence: FenceState::default(),
            fence_line: StreamingFenceLine::default(),
            line_fp: StreamingLineFingerprint::default(),
            tag_tail: String::new(),
            deferred_fence_prefix: String::new(),
            pending_long_tag: None,
            line_has_bytes: false,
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
        self.fence_line.reset();
        self.line_fp.reset();
        self.tag_tail.clear();
        self.deferred_fence_prefix.clear();
        self.pending_long_tag = None;
        self.line_has_bytes = false;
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
        self.feed_delta_with_prefix(chunk).0
    }

    /// Feeds one streamed assistant text chunk and returns `(decision, safe_prefix_bytes)`.
    ///
    /// When `decision` is [EchoLoopDecision::TerminateResponse], `safe_prefix_bytes` is the exact
    /// UTF-8 byte boundary within `chunk` before the triggering line or tag so callers can emit
    /// any healthy leading prefix while suppressing the degenerate echo suffix.
    pub fn feed_delta_with_prefix(&mut self, chunk: &str) -> (EchoLoopDecision, usize) {
        if self.terminated.is_some() {
            return (EchoLoopDecision::AlreadyTerminated, 0);
        }
        if chunk.is_empty() {
            return (EchoLoopDecision::Continue, 0);
        }

        let mut offset = 0usize;
        if self.pending_cr {
            self.pending_cr = false;
            if chunk.starts_with('\n') {
                offset = 1;
            }
        }

        while offset < chunk.len() {
            let line_chunk_start = offset;
            let rest = &chunk[offset..];
            if let Some(rel) = rest.find(['\n', '\r']) {
                let piece = &rest[..rel];
                let delim = rest.as_bytes()[rel];
                let mut next_offset = offset + rel + 1;
                if delim == b'\r' {
                    if chunk[next_offset..].starts_with('\n') {
                        next_offset += 1;
                    } else if next_offset == chunk.len() {
                        self.pending_cr = true;
                    }
                }
                if !piece.is_empty() {
                    self.line_has_bytes = true;
                }
                self.fence_line.push(piece);
                self.line_fp.push(piece);
                if let Some((reason, rel_trigger_byte)) = self.finish_current_line(piece) {
                    let safe_end = (line_chunk_start + rel_trigger_byte).min(chunk.len());
                    self.terminated = Some(reason.clone());
                    return (EchoLoopDecision::TerminateResponse(reason), safe_end);
                }
                offset = next_offset;
            } else {
                let piece = rest;
                if !piece.is_empty() {
                    self.line_has_bytes = true;
                }
                self.fence_line.push(piece);
                self.line_fp.push(piece);
                if let Some((reason, rel_trigger_byte)) = self.scan_in_progress_piece(piece) {
                    let safe_end = (line_chunk_start + rel_trigger_byte).min(chunk.len());
                    self.terminated = Some(reason.clone());
                    return (EchoLoopDecision::TerminateResponse(reason), safe_end);
                }
                offset = chunk.len();
            }
        }

        (EchoLoopDecision::Continue, chunk.len())
    }

    /// Evaluates any trailing non-newline-terminated line at the end of a response.
    pub fn finish(&mut self) -> EchoLoopDecision {
        if self.terminated.is_some() {
            return EchoLoopDecision::AlreadyTerminated;
        }
        self.pending_cr = false;
        if !self.line_has_bytes {
            return EchoLoopDecision::Continue;
        }
        if let Some((reason, _)) = self.finish_current_line("") {
            self.terminated = Some(reason.clone());
            return EchoLoopDecision::TerminateResponse(reason);
        }
        EchoLoopDecision::Continue
    }

    /// Strips echoed blocks from `text` prior to compaction using this breaker's configuration.
    ///
    /// When this breaker already terminated on [EchoLoopReason::IdenticalLineEcho], any buffered
    /// duplicate copies of long non-fenced lines that accumulated before the triggering copy are
    /// collapsed down to a single occurrence as well.
    pub fn sanitize_for_compaction(&self, text: &str) -> CompactionSanitizeResult {
        let mut config = self.config.clone();
        if matches!(
            self.terminated,
            Some(EchoLoopReason::IdenticalLineEcho { .. })
        ) {
            config.repeated_line_threshold = 2;
        }
        strip_echoed_blocks_for_compaction(text, &config)
    }

    fn scan_in_progress_piece(&mut self, piece: &str) -> Option<(EchoLoopReason, usize)> {
        if let Some(open) = self.fence.open {
            if open.total_quotes() > 0 {
                if let Some(outer_exited) = self.fence_line.exited_blockquote(open) {
                    // Leaving the enclosing blockquote immediately closes the quoted fence so the
                    // unquoted remainder of this line is scanned incrementally without losing tags.
                    self.fence.clear_for_blockquote_exit(outer_exited);
                } else {
                    if self.deferred_fence_prefix.len() + piece.len() <= MAX_LINE_PREFIX_BYTES * 2 {
                        self.deferred_fence_prefix.push_str(piece);
                    }
                    return None;
                }
            } else {
                self.tag_tail.clear();
                self.deferred_fence_prefix.clear();
                self.pending_long_tag = None;
                return None;
            }
        }
        if self
            .fence_line
            .may_become_opening_fence(self.fence.list_indent(), self.fence.list_quote_depth())
        {
            if self.deferred_fence_prefix.len() + piece.len() <= MAX_LINE_PREFIX_BYTES * 2 {
                self.deferred_fence_prefix.push_str(piece);
            }
            return None;
        }
        let mut piece_offset = 0usize;
        if let Some(long_tag) = self.pending_long_tag {
            let Some(delim_rel) = piece.find(['<', '>']) else {
                if long_tag.closing && !piece.trim().is_empty() {
                    self.pending_long_tag = None;
                }
                return None;
            };
            self.pending_long_tag = None;
            if piece.as_bytes()[delim_rel] == b'>' {
                if (!long_tag.closing || piece[..delim_rel].trim().is_empty())
                    && let Some(reason) =
                        self.record_tag_match(long_tag.tag_index, long_tag.closing)
                {
                    return Some((reason, 0));
                }
                piece_offset = delim_rel + 1;
            } else {
                piece_offset = delim_rel;
            }
        }
        let active_piece = &piece[piece_offset..];
        let deferred_len = self.deferred_fence_prefix.len();
        let prior_tail_len = self.tag_tail.len();
        if deferred_len > 0 {
            let deferred = std::mem::take(&mut self.deferred_fence_prefix);
            self.tag_tail.push_str(&deferred);
        }
        self.tag_tail.push_str(active_piece);
        let (matches, safe_end, pending_long) = scan_internal_tags(&self.tag_tail, &self.tags);
        for m in matches {
            if let Some(reason) = self.record_tag_match(m.tag_index, m.closing) {
                let prefix_in_active = m.start.saturating_sub(prior_tail_len + deferred_len);
                let safe_in_piece = clamp_char_boundary(piece, piece_offset + prefix_in_active);
                return Some((reason, safe_in_piece));
            }
        }
        if let Some(long_tag) = pending_long {
            self.pending_long_tag = Some(long_tag);
            self.tag_tail.clear();
        } else {
            self.trim_tag_tail(safe_end);
        }
        None
    }

    fn finish_current_line(&mut self, last_piece: &str) -> Option<(EchoLoopReason, usize)> {
        let in_fence = self.fence_line.finish_into(&mut self.fence);
        let (fp, char_len) = self.line_fp.finish();
        let deferred = std::mem::take(&mut self.deferred_fence_prefix);
        let prior_tail = std::mem::take(&mut self.tag_tail);
        let pending_long = self.pending_long_tag.take();
        self.fence_line.reset();
        self.line_fp.reset();
        self.line_has_bytes = false;

        if in_fence {
            return None;
        }

        let mut piece_offset = 0usize;
        if let Some(long_tag) = pending_long
            && let Some(delim_rel) = last_piece.find(['<', '>'])
        {
            if last_piece.as_bytes()[delim_rel] == b'>' {
                if (!long_tag.closing || last_piece[..delim_rel].trim().is_empty())
                    && let Some(reason) =
                        self.record_tag_match(long_tag.tag_index, long_tag.closing)
                {
                    return Some((reason, 0));
                }
                piece_offset = delim_rel + 1;
            } else {
                piece_offset = delim_rel;
            }
        } else if pending_long.is_some() {
            piece_offset = last_piece.len();
        }

        let active_piece = &last_piece[piece_offset..];
        let prefix_offset = prior_tail.len() + deferred.len();
        let mut combined = String::with_capacity(prefix_offset + active_piece.len());
        combined.push_str(&prior_tail);
        combined.push_str(&deferred);
        combined.push_str(active_piece);
        let (matches, _, _) = scan_internal_tags(&combined, &self.tags);
        for m in matches {
            if let Some(reason) = self.record_tag_match(m.tag_index, m.closing) {
                let safe_in_piece = clamp_char_boundary(
                    last_piece,
                    piece_offset + m.start.saturating_sub(prefix_offset),
                );
                return Some((reason, safe_in_piece));
            }
        }

        if char_len < self.min_identical_line_chars {
            return None;
        }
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
        (count >= self.repeated_line_threshold).then_some((
            EchoLoopReason::IdenticalLineEcho {
                count,
                line_chars: char_len,
            },
            0,
        ))
    }

    fn trim_tag_tail(&mut self, safe_end: usize) {
        let mut drain_to = safe_end.min(self.tag_tail.len());
        if self.tag_tail.len() - drain_to > MAX_TAG_TOKEN_BYTES {
            drain_to = self.tag_tail.len() - MAX_TAG_TOKEN_BYTES;
        }
        while drain_to < self.tag_tail.len() && !self.tag_tail.is_char_boundary(drain_to) {
            drain_to += 1;
        }
        if drain_to > 0 {
            self.tag_tail.drain(..drain_to);
        }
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
/// - Fenced code blocks (`` ``` `` / `~~~`, including quoted, list, and nested fences) are
///   preserved byte-for-byte, even when an earlier internal tag block was left unclosed.
/// - Linear O(n) scan time per line.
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

/// Batch helper that applies [strip_echoed_blocks_for_compaction] across every message prepared
/// for compaction, returning sanitized texts and aggregate counts.
pub fn sanitize_messages_for_compaction<'a>(
    messages: impl IntoIterator<Item = &'a str>,
    config: &EchoLoopConfig,
) -> (Vec<String>, usize, usize) {
    let mut out = Vec::new();
    let mut total_tags = 0usize;
    let mut total_lines = 0usize;
    for msg in messages {
        let res = strip_echoed_blocks_for_compaction(msg, config);
        total_tags += res.stripped_tag_blocks;
        total_lines += res.stripped_repeated_lines;
        out.push(res.text);
    }
    (out, total_tags, total_lines)
}

fn strip_tag_blocks_pass(text: &str, tags: &[String]) -> (String, usize) {
    let mut fence = FenceState::default();
    let mut open_tag: Option<usize> = None;
    let mut stripped = 0usize;
    let mut out = String::with_capacity(text.len());

    for raw_line in split_lines_preserving_endings(text) {
        let (body, ending) = split_line_ending(raw_line);
        if fence.is_open() {
            if fence.advance_line(body) {
                out.push_str(raw_line);
                continue;
            }
        } else if fence.advance_line(body) {
            // A CommonMark fence opener always preserves its fenced block even if an earlier echoed
            // internal tag was left unclosed before the code block.
            open_tag = None;
            out.push_str(raw_line);
            continue;
        }

        let (matches, _, _) = scan_internal_tags(body, tags);
        if matches.is_empty() {
            if open_tag.is_none() {
                out.push_str(raw_line);
            }
            continue;
        }

        let mut cursor = 0usize;
        let mut kept = String::new();
        for m in matches {
            if let Some(active) = open_tag {
                if m.closing && m.tag_index == active {
                    open_tag = None;
                    cursor = m.end;
                }
                continue;
            }
            if m.start > cursor {
                kept.push_str(&body[cursor..m.start]);
            }
            stripped += 1;
            cursor = m.end;
            if !m.closing {
                open_tag = Some(m.tag_index);
            }
        }
        if open_tag.is_none() && cursor < body.len() {
            kept.push_str(&body[cursor..]);
        }

        if !kept.trim().is_empty() {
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

#[cfg(test)]
#[path = "echo_loop_tests.rs"]
mod tests;
