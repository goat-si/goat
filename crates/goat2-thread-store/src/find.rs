//! Single-thread in-thread find (`Cmd+F`) scanner over persisted `goat.jsonl` lines.
//!
//! Mirrors `apps/web/src/timeline/projectThread.ts` message projection and
//! `packages/shared/src/threadFindText.ts` / `threadSearchOccurrences.ts` matching so the host
//! returns compact match coordinates in projected display order without streaming older JSONL
//! pages over WebSocket.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::{
    DeliveryOutcome, InputSource, LogEvent, LogLine, NotificationSource, NotifyKind, RunId,
    ThreadFindMatchCoord, ThreadId, ThreadKind, TurnItemBody,
};

/// Default byte budget for serialized `HostFrame::ThreadFindMatches.matches` JSON (256 KiB),
/// well below `HOST_FRAME_MAX_BYTES` (8 MiB) so long or escaped IDs never overflow a frame.
pub const FIND_MATCHES_MAX_BYTES: usize = 256 * 1024;

/// Result of scanning one or more thread logs for `find_in_thread`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadFindScan {
    pub matches: Vec<ThreadFindMatchCoord>,
    pub total: u32,
    pub truncated: bool,
    pub scanned_through_seq: u64,
}

/// Mutable sink shared across `ThreadFindAccumulator::collect_matches` calls.
pub struct FindCollectSink {
    pub matches: Vec<ThreadFindMatchCoord>,
    pub bytes_used: usize,
    pub total: u32,
    pub truncated: bool,
}

impl FindCollectSink {
    pub fn new() -> Self {
        Self {
            matches: Vec::new(),
            bytes_used: 0,
            total: 0,
            truncated: false,
        }
    }
}

impl Default for FindCollectSink {
    fn default() -> Self {
        Self::new()
    }
}

/// Case-fold and NFC-normalize a string identically to global FTS5 search and
/// `apps/web/src/timeline/threadSearchOccurrences.ts`:
/// - Unicode NFC normalization (aligns macOS APFS NFD Hangul with NFC queries)
/// - final sigma `ς` -> `σ`
/// - curly single quotes `‘` / `’` -> `'`
/// - lowercase each character, folding dotted capital `İ` (`i\u{0307}`) -> `i`
pub fn fold_find_case(text: &str) -> String {
    use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

    fn fold_chars(chars: impl Iterator<Item = char>, cap: usize) -> String {
        let mut out = String::with_capacity(cap);
        for ch in chars {
            match ch {
                'ς' => out.push('σ'),
                '‘' | '’' => out.push('\''),
                'İ' => out.push('i'),
                _ => {
                    let mut lower = ch.to_lowercase();
                    if let Some(first) = lower.next() {
                        if lower.next().is_none() {
                            match first {
                                'ς' => out.push('σ'),
                                '‘' | '’' => out.push('\''),
                                other => out.push(other),
                            }
                        } else {
                            // Multi-char lowercase expansion: keep original char so offsets match TS
                            // `foldThreadSearchCase`, except `i\u{0307}` handled above.
                            out.push(ch);
                        }
                    }
                }
            }
        }
        out
    }

    if is_nfc_quick(text.chars()) == IsNormalized::Yes {
        fold_chars(text.chars(), text.len())
    } else {
        fold_chars(text.nfc(), text.len())
    }
}

/// Non-overlapping case-folded occurrence count of `folded_query` in `text`.
pub fn count_folded_occurrences(text: &str, folded_query: &str) -> u32 {
    if text.is_empty() || folded_query.is_empty() {
        return 0;
    }
    let folded_text = fold_find_case(text);
    let mut count = 0u32;
    let mut cursor = 0usize;
    while cursor <= folded_text.len().saturating_sub(folded_query.len()) {
        let Some(pos) = folded_text[cursor..].find(folded_query) else {
            break;
        };
        count = count.saturating_add(1);
        cursor += pos + folded_query.len();
    }
    count
}

fn is_attachment_only_bootstrap_prompt(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed == "Inspect the attached files."
        || trimmed == "Inspect the attached image."
        || trimmed == "Inspect the attached images."
        || trimmed == "See attached."
}

fn is_bot_no_reply_placeholder(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed == "NO_REPLY" || trimmed == "No response."
}

fn normalize_bot_bubble_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_ws = false;
    for ch in text.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn is_child_completion_wake(from: &InputSource, text: &str) -> bool {
    match from {
        InputSource::Child { .. } => {
            let trimmed = text.trim_start();
            trimmed.starts_with("[child thread ")
                || trimmed.starts_with("[Child thread ")
                || trimmed.starts_with("[subagent ")
        }
        _ => false,
    }
}

fn is_pr_watch_wake(text: &str) -> bool {
    text.trim_start().starts_with("[pull_request_watch")
}

/// Extract rendered plain-text segments from markdown, approximating
/// `packages/shared/src/threadFindText.ts`:
/// - splits on block boundaries (blank lines, headings, list items, blockquotes, code fences)
/// - strips inline markdown links `[label](href)` to `label` (dropping composer context & citation hrefs)
/// - strips emphasis markers (`**`, `__`, `~~`, `` ` ``) while keeping visible text
pub fn extract_markdown_segments(markdown: &str, user_message: bool) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut in_fence = false;
    let mut fence_marker: Option<char> = None;

    let flush = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.trim().is_empty() {
            out.push(std::mem::take(buf));
        } else {
            buf.clear();
        }
    };

    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim_start();
        if !in_fence && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
            flush(&mut current, &mut segments);
            in_fence = true;
            fence_marker = trimmed.chars().next();
            continue;
        }
        if in_fence {
            if let Some(m) = fence_marker {
                let close = if m == '`' { "```" } else { "~~~" };
                if trimmed.starts_with(close) {
                    flush(&mut current, &mut segments);
                    in_fence = false;
                    fence_marker = None;
                    continue;
                }
            }
            if !current.is_empty() {
                current.push('\n');
            }
            current.push_str(raw_line);
            continue;
        }

        if trimmed.is_empty() {
            flush(&mut current, &mut segments);
            continue;
        }

        // Heading / blockquote / list item starts a new block segment.
        let (is_block_start, content) = strip_block_prefix(trimmed);
        if is_block_start {
            flush(&mut current, &mut segments);
        } else if !current.is_empty() {
            current.push(' ');
        }

        strip_inline_markdown(content, user_message, &mut current, &mut segments);
    }

    flush(&mut current, &mut segments);
    segments
}

fn strip_block_prefix(trimmed: &str) -> (bool, &str) {
    // ATX headings (# ... ###### )
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
        return (true, trimmed[hashes + 1..].trim_start());
    }
    // Blockquote
    if let Some(rest) = trimmed.strip_prefix("> ") {
        return (true, rest);
    }
    if trimmed == ">" {
        return (true, "");
    }
    // Unordered list
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        return (true, rest);
    }
    // Ordered list: digits followed by ". " or ") "
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 9 {
        let rest = &trimmed[digits..];
        if let Some(after) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return (true, after);
        }
    }
    (false, trimmed)
}

fn strip_inline_markdown(
    input: &str,
    user_message: bool,
    current: &mut String,
    segments: &mut Vec<String>,
) {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut in_code = false;

    while i < bytes.len() {
        let b = bytes[i];
        // Escaped punctuation: \* \[ etc.
        if !in_code && b == b'\\' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_punctuation() {
            current.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }
        // Inline code toggle
        if b == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if !in_code {
            // Markdown image/link: ![alt](href) or [label](href)
            let is_image = b == b'!' && bytes.get(i + 1) == Some(&b'[');
            if b == b'[' || is_image {
                let label_start = if is_image { i + 2 } else { i + 1 };
                if let Some((label, href, end_idx)) = parse_markdown_link(input, label_start) {
                    let is_composer_ctx = user_message
                        && (href.starts_with("#goat-context")
                            || href.starts_with("goat-context://"));
                    let is_citation = href.starts_with("#goat-citation");
                    if is_composer_ctx || is_citation {
                        if !current.trim().is_empty() {
                            segments.push(std::mem::take(current));
                        } else {
                            current.clear();
                        }
                    } else if !is_image {
                        strip_inline_markdown(label, user_message, current, segments);
                    }
                    i = end_idx;
                    continue;
                }
            }
            // Emphasis / strikethrough markers
            if (b == b'*' || b == b'~') && bytes.get(i + 1) == Some(&b) {
                i += 2;
                continue;
            }
            if b == b'_' && bytes.get(i + 1) == Some(&b'_') {
                // Only strip double underscore when not inside an identifier.
                let prev_alnum = i > 0 && bytes[i - 1].is_ascii_alphanumeric();
                let next_alnum = bytes.get(i + 2).is_some_and(|c| c.is_ascii_alphanumeric());
                if !(prev_alnum && next_alnum) {
                    i += 2;
                    continue;
                }
            }
            if b == b'*' {
                i += 1;
                continue;
            }
        }

        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        current.push(ch);
        i += ch.len_utf8();
    }
}

fn parse_markdown_link(input: &str, label_start: usize) -> Option<(&str, &str, usize)> {
    let bytes = input.as_bytes();
    let mut i = label_start;
    let mut depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    if depth != 0 || bytes.get(i + 1) != Some(&b'(') {
        return None;
    }
    let label = &input[label_start..i];
    let href_start = i + 2;
    let mut j = href_start;
    let mut paren_depth = 1usize;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 2,
            b'(' => {
                paren_depth += 1;
                j += 1;
            }
            b')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    let href = &input[href_start..j];
                    return Some((label, href, j + 1));
                }
                j += 1;
            }
            _ => j += 1,
        }
    }
    None
}

fn searchable_message_segments(is_user: bool, text: &str, streaming: bool) -> Vec<String> {
    if is_user {
        if is_attachment_only_bootstrap_prompt(text) {
            return Vec::new();
        }
        return extract_markdown_segments(text, true);
    }
    let body = if text.is_empty() && !streaming {
        "(empty response)"
    } else {
        text
    };
    extract_markdown_segments(body, false)
}

fn searchable_plan_segments(markdown: &str) -> Vec<String> {
    let mut title: Option<String> = None;
    let mut body = String::with_capacity(markdown.len());
    for line in markdown.lines() {
        let trimmed = line.trim();
        if title.is_none()
            && let Some(rest) = trimmed.strip_prefix("# ")
            && !rest.trim().is_empty()
        {
            title = Some(rest.trim().to_owned());
            continue;
        }
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(line);
    }
    let mut segments = vec![title.unwrap_or_else(|| "Proposed plan".to_owned())];
    segments.extend(extract_markdown_segments(&body, false));
    segments
}

#[derive(Clone)]
struct AcceptedInput {
    text: String,
    from: InputSource,
    client_request_id: Option<String>,
}

enum ProjectedKind {
    User,
    Assistant,
    Plan,
}

struct ProjectedEntry {
    kind: ProjectedKind,
    entry_id: String,
    run_id: Option<RunId>,
    seq: u64,
    text: String,
    streaming: bool,
}

/// Accumulates projected timeline entries from a single thread's persisted `LogLine` stream in
/// projected display order (mirroring `projectThread.ts`), then extracts byte-budgeted match
/// coordinates.
pub struct ThreadFindAccumulator {
    bot_thread: Option<bool>,
    accepted: HashMap<String, AcceptedInput>,
    shown: HashSet<String>,
    echoed: HashSet<String>,
    folded_answers: HashSet<String>,
    post_result_runs: HashSet<RunId>,
    bot_notified_by_run: HashMap<RunId, HashSet<String>>,
    entries: Vec<ProjectedEntry>,
    pub scanned_through_seq: u64,
}

impl Default for ThreadFindAccumulator {
    fn default() -> Self {
        Self::new()
    }
}

impl ThreadFindAccumulator {
    pub fn new() -> Self {
        Self {
            bot_thread: None,
            accepted: HashMap::new(),
            shown: HashSet::new(),
            echoed: HashSet::new(),
            folded_answers: HashSet::new(),
            post_result_runs: HashSet::new(),
            bot_notified_by_run: HashMap::new(),
            entries: Vec::new(),
            scanned_through_seq: 0,
        }
    }

    fn is_bot(&self) -> bool {
        self.bot_thread.unwrap_or(false)
    }

    fn show_input(&mut self, input_id: &str, run_id: RunId, seq: u64) {
        let Some(accepted) = self.accepted.get(input_id).cloned() else {
            return;
        };
        if !self.shown.insert(input_id.to_owned()) {
            return;
        }
        if self.echoed.contains(input_id) {
            return;
        }
        if matches!(accepted.from, InputSource::System) && !is_pr_watch_wake(&accepted.text) {
            return;
        }
        if is_child_completion_wake(&accepted.from, &accepted.text) {
            return;
        }
        let entry_id = accepted
            .client_request_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(|id| format!("req:{id}"))
            .unwrap_or_else(|| input_id.to_owned());
        self.entries.push(ProjectedEntry {
            kind: ProjectedKind::User,
            entry_id,
            run_id: Some(run_id),
            seq,
            text: accepted.text,
            streaming: false,
        });
    }

    pub fn observe(&mut self, line: &LogLine) {
        self.scanned_through_seq = self.scanned_through_seq.max(line.seq);
        match &line.event {
            LogEvent::ThreadCreated(created)
                if self.bot_thread.is_none() && created.kind == ThreadKind::Bot =>
            {
                self.bot_thread = Some(true);
            }
            LogEvent::Checkpoint(cp)
                if self.bot_thread.is_none() && cp.card.kind == ThreadKind::Bot =>
            {
                self.bot_thread = Some(true);
            }
            LogEvent::InputAccepted(ev) => {
                self.accepted.insert(
                    ev.input_id.as_str().to_owned(),
                    AcceptedInput {
                        text: ev.text.clone(),
                        from: ev.from.clone(),
                        client_request_id: if ev.client_request_id.is_empty() {
                            None
                        } else {
                            Some(ev.client_request_id.clone())
                        },
                    },
                );
            }
            LogEvent::InputChanged(ev) => {
                let key = ev.input_id.as_str();
                if let Some(text) = &ev.text
                    && let Some(entry) = self.accepted.get_mut(key)
                {
                    entry.text.clone_from(text);
                }
                if ev.cancelled == Some(true) {
                    self.accepted.remove(key);
                }
            }
            LogEvent::RunStarted(ev) => {
                for id in &ev.input_ids {
                    self.show_input(id.as_str(), ev.run_id.clone(), line.seq);
                }
            }
            LogEvent::InputDelivered(ev) if ev.outcome == DeliveryOutcome::Accepted => {
                self.show_input(ev.input_id.as_str(), ev.run_id.clone(), line.seq);
            }
            LogEvent::ItemCompleted(ev) => match &ev.item.body {
                TurnItemBody::UserInputRequest { request_id, .. } => {
                    // Folded async answer ids (`async-answer:<requestId>`) are hidden when answered.
                    self.folded_answers
                        .insert(format!("async-answer:{}", request_id.as_str()));
                }
                TurnItemBody::UserMessage {
                    message_id, text, ..
                } => {
                    let msg_id = message_id.as_str();
                    let accepted_input = self.accepted.get(msg_id).cloned();
                    if let Some(ref acc) = accepted_input
                        && is_child_completion_wake(&acc.from, &acc.text)
                    {
                        return;
                    }
                    if self.shown.contains(msg_id) && !self.echoed.contains(msg_id) {
                        return;
                    }
                    self.echoed.insert(msg_id.to_owned());
                    let entry_id = accepted_input
                        .as_ref()
                        .and_then(|acc| acc.client_request_id.as_deref())
                        .filter(|id| !id.is_empty())
                        .map(|id| format!("req:{id}"))
                        .unwrap_or_else(|| msg_id.to_owned());
                    self.entries.push(ProjectedEntry {
                        kind: ProjectedKind::User,
                        entry_id,
                        run_id: Some(ev.run_id.clone()),
                        seq: line.seq,
                        text: text.clone(),
                        streaming: false,
                    });
                }
                TurnItemBody::AssistantMessage {
                    message_id,
                    text,
                    streaming,
                    ..
                } => {
                    if self.is_bot() {
                        if self.post_result_runs.contains(&ev.run_id) {
                            return;
                        }
                        if !*streaming && is_bot_no_reply_placeholder(text) {
                            return;
                        }
                        if !*streaming {
                            let norm = normalize_bot_bubble_text(text);
                            if self
                                .bot_notified_by_run
                                .get(&ev.run_id)
                                .is_some_and(|set| set.contains(&norm))
                            {
                                return;
                            }
                        }
                    }
                    self.entries.push(ProjectedEntry {
                        kind: ProjectedKind::Assistant,
                        entry_id: message_id.as_str().to_owned(),
                        run_id: Some(ev.run_id.clone()),
                        seq: line.seq,
                        text: text.clone(),
                        streaming: *streaming,
                    });
                }
                TurnItemBody::ProposedPlan { markdown, .. } => {
                    self.entries.push(ProjectedEntry {
                        kind: ProjectedKind::Plan,
                        entry_id: ev.item.id.as_str().to_owned(),
                        run_id: Some(ev.run_id.clone()),
                        seq: line.seq,
                        text: markdown.clone(),
                        streaming: false,
                    });
                }
                _ => {}
            },
            LogEvent::UserNotified(ev) => {
                if self.is_bot()
                    && ev.kind == NotifyKind::Notice
                    && ev.source.as_ref().is_some_and(|s| {
                        *s == NotificationSource::Watchdog || s.as_str() == "routine"
                    })
                {
                    return;
                }
                if !self.is_bot()
                    || (ev.kind == NotifyKind::Result && is_bot_no_reply_placeholder(&ev.text))
                {
                    return;
                }
                if let Some(ref run_id) = ev.run_id {
                    if ev.kind == NotifyKind::Result {
                        self.post_result_runs.insert(run_id.clone());
                    }
                    let norm = normalize_bot_bubble_text(&ev.text);
                    let set = self.bot_notified_by_run.entry(run_id.clone()).or_default();
                    if !set.insert(norm) {
                        return;
                    }
                }
                self.entries.push(ProjectedEntry {
                    kind: ProjectedKind::Assistant,
                    entry_id: format!("notify:{}", line.seq),
                    run_id: ev.run_id.clone(),
                    seq: line.seq,
                    text: ev.text.clone(),
                    streaming: false,
                });
            }
            _ => {}
        }
    }

    /// Emit byte-budgeted match coordinates into `sink`, updating `total`, `truncated`, and
    /// `bytes_used`. Respects `cancelled` so superseded scans stop immediately.
    pub fn collect_matches(
        self,
        folded_query: &str,
        source_thread_id: Option<&ThreadId>,
        max_bytes: usize,
        cancelled: &AtomicBool,
        sink: &mut FindCollectSink,
    ) -> bool {
        for entry in self.entries {
            if cancelled.load(Ordering::Relaxed) {
                return false;
            }
            if matches!(entry.kind, ProjectedKind::User)
                && self.folded_answers.contains(&entry.entry_id)
            {
                continue;
            }
            let segments = match entry.kind {
                ProjectedKind::User => searchable_message_segments(true, &entry.text, false),
                ProjectedKind::Assistant => {
                    searchable_message_segments(false, &entry.text, entry.streaming)
                }
                ProjectedKind::Plan => searchable_plan_segments(&entry.text),
            };
            let count: u32 = segments
                .iter()
                .map(|seg| count_folded_occurrences(seg, folded_query))
                .fold(0u32, u32::saturating_add);
            for occurrence in 0..count {
                sink.total = sink.total.saturating_add(1);
                if !sink.truncated {
                    let coord = ThreadFindMatchCoord {
                        entry_id: entry.entry_id.clone(),
                        run_id: entry.run_id.clone(),
                        occurrence,
                        seq: entry.seq,
                        source_thread_id: source_thread_id.cloned(),
                    };
                    let encoded_len =
                        serde_json::to_vec(&coord).map_or(usize::MAX, |v| v.len() + 1);
                    if sink.bytes_used.saturating_add(encoded_len) <= max_bytes {
                        sink.bytes_used = sink.bytes_used.saturating_add(encoded_len);
                        sink.matches.push(coord);
                    } else {
                        sink.truncated = true;
                    }
                }
            }
        }
        true
    }
}

/// Scan an in-memory slice of `LogLine`s (for tests and mock `ThreadStore` implementations).
pub fn find_in_lines(
    lines: &[LogLine],
    query: &str,
    upto_seq: Option<u64>,
    source_thread_id: Option<&ThreadId>,
    max_bytes: usize,
    cancelled: &AtomicBool,
) -> ThreadFindScan {
    if query.trim().is_empty() {
        return ThreadFindScan {
            matches: Vec::new(),
            total: 0,
            truncated: false,
            scanned_through_seq: lines.last().map_or(0, |l| l.seq),
        };
    }
    let folded_query = fold_find_case(query);
    let mut acc = ThreadFindAccumulator::new();
    for line in lines {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        if let Some(limit) = upto_seq
            && line.seq > limit
        {
            break;
        }
        acc.observe(line);
    }
    let scanned_through_seq = acc.scanned_through_seq;
    let mut sink = FindCollectSink::new();
    acc.collect_matches(
        &folded_query,
        source_thread_id,
        max_bytes,
        cancelled,
        &mut sink,
    );
    ThreadFindScan {
        matches: sink.matches,
        total: sink.total,
        truncated: sink.truncated,
        scanned_through_seq,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_line(seq: u64, event: serde_json::Value) -> LogLine {
        let mut obj = event.as_object().expect("event object").clone();
        obj.insert("v".into(), json!(1));
        obj.insert("seq".into(), json!(seq));
        obj.insert("at".into(), json!("2026-12-13T00:00:00Z"));
        serde_json::from_value(serde_json::Value::Object(obj)).expect("valid LogLine")
    }

    fn assistant_item(seq: u64, run_id: &str, message_id: &str, text: &str) -> LogLine {
        make_line(
            seq,
            json!({
                "type": "item.completed",
                "runId": run_id,
                "engineLocator": null,
                "item": {
                    "id": format!("item-{seq}"),
                    "threadId": "t1",
                    "runId": run_id,
                    "updatedAt": "2026-12-13T00:00:00Z",
                    "ordinal": seq,
                    "status": "completed",
                    "type": "assistant_message",
                    "messageId": message_id,
                    "text": text,
                    "streaming": false
                }
            }),
        )
    }

    #[test]
    fn case_folding_matches_ts_thread_search_occurrences() {
        assert_eq!(count_folded_occurrences("Needle **needle**", "needle"), 2);
        assert_eq!(count_folded_occurrences("Οδυσσεύς σ", "σ"), 4);
        assert_eq!(count_folded_occurrences("don’t and don't", "don't"), 2);
        assert_eq!(count_folded_occurrences("İstanbul istanbul", "istanbul"), 2);
    }

    #[test]
    fn markdown_extraction_strips_link_hrefs_and_emphasis() {
        let segs = extract_markdown_segments(
            "See [click here](https://needle.example/path) and **needle** plus `needle`.",
            false,
        );
        let total: u32 = segs
            .iter()
            .map(|s| count_folded_occurrences(s, "needle"))
            .sum();
        assert_eq!(total, 2, "must not match hidden link href: {segs:?}");
    }

    #[test]
    fn mirrors_input_changed_req_ids_and_dedup() {
        let lines = vec![
            make_line(
                1,
                json!({
                    "type": "input.accepted",
                    "inputId": "in-1",
                    "clientRequestId": "cr-1",
                    "text": "old needle",
                    "mode": "followup",
                    "from": { "kind": "user" }
                }),
            ),
            make_line(
                2,
                json!({
                    "type": "input.changed",
                    "inputId": "in-1",
                    "text": "updated needle needle"
                }),
            ),
            make_line(
                3,
                json!({
                    "type": "run.started",
                    "runId": "r-1",
                    "inputIds": ["in-1"],
                    "generation": 1,
                    "engineRef": null
                }),
            ),
            assistant_item(4, "r-1", "m-1", "Reply with **needle**"),
        ];
        let cancel = AtomicBool::new(false);
        let scan = find_in_lines(
            &lines,
            "needle",
            None,
            None,
            FIND_MATCHES_MAX_BYTES,
            &cancel,
        );
        assert_eq!(scan.total, 3);
        assert!(!scan.truncated);
        assert_eq!(scan.matches.len(), 3);
        assert_eq!(scan.matches[0].entry_id, "req:cr-1");
        assert_eq!(scan.matches[0].occurrence, 0);
        assert_eq!(scan.matches[1].entry_id, "req:cr-1");
        assert_eq!(scan.matches[1].occurrence, 1);
        assert_eq!(scan.matches[2].entry_id, "m-1");
        assert_eq!(scan.matches[2].occurrence, 0);
    }

    #[test]
    fn enforces_json_byte_budget_even_with_long_escaped_ids() {
        let long_id = format!("msg-\"{}\"", "x".repeat(400));
        let lines: Vec<LogLine> = (1..=20)
            .map(|i| assistant_item(i, "r-1", &format!("{long_id}-{i}"), "needle"))
            .collect();
        let cancel = AtomicBool::new(false);
        let budget = 1024;
        let scan = find_in_lines(&lines, "needle", None, None, budget, &cancel);
        assert_eq!(scan.total, 20);
        assert!(scan.truncated);
        let encoded = serde_json::to_vec(&scan.matches).unwrap();
        assert!(
            encoded.len() <= budget + 2,
            "serialized matches {} exceeded budget {budget}",
            encoded.len()
        );
    }

    #[test]
    fn proposed_plan_title_is_counted_once() {
        let segs = searchable_plan_segments("# Needle Plan\n\nBody without match.");
        let count: u32 = segs
            .iter()
            .map(|s| count_folded_occurrences(s, "needle"))
            .sum();
        assert_eq!(count, 1, "plan title must not be double-counted: {segs:?}");
    }

    #[test]
    fn korean_nfd_and_nfc_match_identically() {
        // macOS APFS / NFD decomposed Jamo must match NFC queries (and vice versa) so Cmd+F counts
        // align 1:1 with global FTS5 trigram search.
        let nfd_compound = "에이전트형드리밍";
        let nfc_query = fold_find_case("드리밍");
        assert_eq!(
            count_folded_occurrences(nfd_compound, &nfc_query),
            1,
            "NFC query must match NFD Korean compound"
        );
        let nfc_compound = "메모리동기화";
        let nfd_query = fold_find_case("동기화");
        assert_eq!(
            count_folded_occurrences(nfc_compound, &nfd_query),
            1,
            "NFD query must match NFC Korean compound"
        );
    }

    #[test]
    fn two_char_cjk_and_english_queries_match_in_find_lines() {
        let lines = vec![
            assistant_item(1, "r-1", "m-ko", "배포 프리즈 검색 완료"),
            assistant_item(2, "r-1", "m-ja", "環境設定とテスト"),
            assistant_item(3, "r-1", "m-zh", "中文搜索索引"),
            assistant_item(4, "r-1", "m-en", "Deploy Freeze Search"),
        ];
        let cancel = AtomicBool::new(false);
        for (q, expected_id) in [
            ("배포", "m-ko"),
            ("프리즈", "m-ko"),
            ("검색", "m-ko"),
            ("設定", "m-ja"),
            ("搜索", "m-zh"),
            ("deploy", "m-en"),
        ] {
            let scan = find_in_lines(&lines, q, None, None, FIND_MATCHES_MAX_BYTES, &cancel);
            assert_eq!(scan.total, 1, "query {q}");
            assert_eq!(scan.matches[0].entry_id, expected_id, "query {q}");
        }
    }
}
