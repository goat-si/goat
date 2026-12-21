//! Canonical `<remote_reports>` parser matching `packages/goat2-client/src/shared/remoteReports.ts`
//! and iOS/Android `ThreadRemoteReportsParser`.

use serde::{Deserialize, Serialize};

use super::assistant_sanitize::sanitize_assistant_text;

const OPEN_TAG: &str = "<remote_reports>";
const CLOSE_TAG: &str = "</remote_reports>";
const NOTICE_PREFIX: &str = "The following is quoted remote data";
const PREAMBLE_PREFIX: &str = "Reports from threads this thread launched";

/// Normalized status of one reported remote/child thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteReportStatus {
    Completed,
    Progress,
    NeedsInput,
    Failed,
    Unknown,
}

impl RemoteReportStatus {
    pub fn normalize(raw: &str) -> Self {
        let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "completed" | "complete" | "done" | "succeeded" => Self::Completed,
            "progress" | "in_progress" | "running" => Self::Progress,
            "needs_input" | "question" | "waiting" => Self::NeedsInput,
            "failed" | "error" | "stopped" => Self::Failed,
            _ => Self::Unknown,
        }
    }
}

/// One decoded report inside a `<remote_reports>` frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteReport {
    pub id: String,
    pub sequence: Option<u32>,
    pub thread_id: Option<String>,
    pub machine: Option<String>,
    pub status: RemoteReportStatus,
    pub status_text: String,
    pub observed_by_goat: bool,
    pub body: String,
    pub preview: String,
}

/// Full decoded `<remote_reports>` message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteReportsMessage {
    pub reports: Vec<RemoteReport>,
    pub outside: String,
}

struct Draft {
    sequence: Option<u32>,
    thread_id: Option<String>,
    machine: Option<String>,
    status_text: String,
    observed_by_goat: bool,
    lines: Vec<String>,
}

/// Short display label for an unknown thread id (`thr_1f27…8dbf`).
pub fn short_thread_id_label(thread_id: &str) -> String {
    let chars: Vec<char> = thread_id.chars().collect();
    if chars.len() <= 14 {
        return thread_id.to_owned();
    }
    let prefix: String = chars[..8].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{suffix}")
}

fn strip_markdown_line_prefix(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && i < 3 && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    let rest = &line[i..];
    // Heading: `#{1,6} `
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let after = &rest[hashes..];
        if after.starts_with(char::is_whitespace) {
            return after.trim_start();
        }
    }
    // Unordered list: `[-*+] `
    if let Some(first) = rest.as_bytes().first()
        && matches!(first, b'-' | b'*' | b'+')
        && rest[1..].starts_with(char::is_whitespace)
    {
        return rest[1..].trim_start();
    }
    // Ordered list: `\d+[.)] `
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(&punct) = rest.as_bytes().get(digits)
        && matches!(punct, b'.' | b')')
        && rest[digits + 1..].starts_with(char::is_whitespace)
    {
        return rest[digits + 1..].trim_start();
    }
    // Blockquote: `> ?`
    if let Some(after) = rest.strip_prefix('>') {
        return after.strip_prefix(' ').unwrap_or(after);
    }
    line
}

fn replace_markdown_links_with_label(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open_b) = rest.find('[') {
        out.push_str(&rest[..open_b]);
        let after_open = &rest[open_b + 1..];
        let Some(close_b) = after_open.find(']') else {
            out.push_str(&rest[open_b..]);
            return out;
        };
        let label = &after_open[..close_b];
        let after_close = &after_open[close_b + 1..];
        if let Some(after_lparen) = after_close.strip_prefix('(')
            && let Some(close_p) = after_lparen.find(')')
        {
            out.push_str(label);
            rest = &after_lparen[close_p + 1..];
        } else {
            out.push('[');
            out.push_str(label);
            out.push(']');
            rest = after_close;
        }
    }
    out.push_str(rest);
    out
}

/// Plain-text preview of a remote report body (default `max_chars = 160`).
pub fn remote_report_preview(body: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let parts: Vec<String> = normalized
        .split('\n')
        .map(|raw| {
            let without_prefix = strip_markdown_line_prefix(raw);
            let unlinked = replace_markdown_links_with_label(without_prefix);
            unlinked
                .replace("**", "")
                .replace("__", "")
                .replace('`', "")
                .trim()
                .to_owned()
        })
        .filter(|s| !s.is_empty())
        .collect();
    let plain = parts.join(" ");
    let count = plain.chars().count();
    if count <= max_chars {
        return plain;
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let prefix: String = plain.chars().take(max_chars - 1).collect();
    format!("{}…", prefix.trim_end())
}

fn parse_json_quoted(input: &str) -> Option<(String, &str)> {
    let bytes = input.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut i = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i = i.saturating_add(2),
            b'"' => {
                let raw = &input[..=i];
                let decoded =
                    serde_json::from_str::<String>(raw).unwrap_or_else(|_| input[1..i].to_owned());
                return Some((decoded, &input[i + 1..]));
            }
            _ => i += 1,
        }
    }
    None
}

fn parse_status_token(rest: &str) -> Option<(String, &str)> {
    let end = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    if end == 0 {
        return None;
    }
    Some((rest[..end].to_owned(), &rest[end..]))
}

fn parse_observed_tail(rest: &str) -> Option<bool> {
    let trimmed = rest.trim_end();
    if trimmed.is_empty() {
        return Some(false);
    }
    if trimmed == " (observed by GOAT)" {
        return Some(true);
    }
    None
}

fn parse_optional_sequence(rest: &str) -> (Option<u32>, &str) {
    if let Some(after_space) = rest.strip_prefix(' ') {
        let digits = after_space.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && let Ok(seq) = after_space[..digits].parse::<u32>()
        {
            return (Some(seq), &after_space[digits..]);
        }
    }
    (None, rest)
}

fn parse_header(line: &str) -> Option<Draft> {
    if let Some(after_report) = line.strip_prefix("Report") {
        let (sequence, rest) = parse_optional_sequence(after_report);
        if let Some(rest) = rest.strip_prefix(" from thread ") {
            let (thread_id, rest) = parse_json_quoted(rest)?;
            let rest = rest.strip_prefix(" on ")?;
            let (machine, rest) = parse_json_quoted(rest)?;
            let rest = rest.strip_prefix(" [")?;
            let (_corr_id, rest) = parse_json_quoted(rest)?;
            let rest = rest.strip_prefix("]: ")?;
            let (status_text, rest) = parse_status_token(rest)?;
            let observed_by_goat = parse_observed_tail(rest)?;
            return Some(Draft {
                sequence,
                thread_id: (!thread_id.is_empty()).then_some(thread_id),
                machine: (!machine.is_empty()).then_some(machine),
                status_text,
                observed_by_goat,
                lines: Vec::new(),
            });
        }
        if let Some(rest) = rest.strip_prefix(" from a thread on ") {
            let (machine, rest) = parse_json_quoted(rest)?;
            let rest = rest.strip_prefix(" [")?;
            let (_corr_id, rest) = parse_json_quoted(rest)?;
            let rest = rest.strip_prefix("]: ")?;
            let (status_text, rest) = if rest.starts_with('"') {
                parse_json_quoted(rest)?
            } else {
                parse_status_token(rest)?
            };
            let observed_by_goat = parse_observed_tail(rest)?;
            return Some(Draft {
                sequence,
                thread_id: None,
                machine: (!machine.is_empty()).then_some(machine),
                status_text,
                observed_by_goat,
                lines: Vec::new(),
            });
        }
    }

    // Legacy line: `^Thread (\S+) \(([A-Za-z_-]+)\): ?(.*)$`
    if let Some(rest) = line.strip_prefix("Thread ") {
        let sp = rest.find(' ')?;
        let thread_id = &rest[..sp];
        if thread_id.is_empty() {
            return None;
        }
        let after_tid = rest[sp + 1..].strip_prefix('(')?;
        let close_p = after_tid.find("):")?;
        let status_text = &after_tid[..close_p];
        if status_text.is_empty()
            || !status_text
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'-'))
        {
            return None;
        }
        let after_colon = &after_tid[close_p + 2..];
        let first_body = after_colon.strip_prefix(' ').unwrap_or(after_colon);
        let lines = if first_body.is_empty() {
            Vec::new()
        } else {
            vec![first_body.to_owned()]
        };
        return Some(Draft {
            sequence: None,
            thread_id: Some(thread_id.to_owned()),
            machine: None,
            status_text: status_text.to_owned(),
            observed_by_goat: false,
            lines,
        });
    }

    None
}

fn finish_draft(draft: Draft, index: usize) -> RemoteReport {
    let raw_body = draft.lines.join("\n");
    let body = sanitize_assistant_text(&raw_body, false).trim().to_owned();
    let preview = remote_report_preview(&body, 160);
    let label = draft
        .thread_id
        .as_deref()
        .or(draft.machine.as_deref())
        .unwrap_or("anon");
    RemoteReport {
        id: format!("report-{index}-{label}"),
        sequence: draft.sequence,
        thread_id: draft.thread_id,
        machine: draft.machine,
        status: RemoteReportStatus::normalize(&draft.status_text),
        status_text: draft.status_text,
        observed_by_goat: draft.observed_by_goat,
        body,
        preview,
    }
}

fn unquote_report_line(line: &str) -> &str {
    let trimmed_start = line.trim_start();
    if let Some(after) = trimmed_start.strip_prefix('>') {
        after.strip_prefix(' ').unwrap_or(after)
    } else {
        line
    }
}

fn parse_block(inner: &str, reports: &mut Vec<RemoteReport>) {
    let mut current: Option<Draft> = None;
    let mut orphan: Vec<String> = Vec::new();
    let normalized = inner.replace("\r\n", "\n").replace('\r', "\n");

    for raw_line in normalized.split('\n') {
        let line = raw_line.trim_end_matches([' ', '\t']);
        let trimmed = line.trim();
        if trimmed.starts_with(NOTICE_PREFIX) || trimmed.starts_with(PREAMBLE_PREFIX) {
            continue;
        }
        if trimmed == OPEN_TAG || trimmed == CLOSE_TAG {
            continue;
        }
        if let Some(header) = parse_header(trimmed) {
            if let Some(existing) = current.replace(header) {
                let idx = reports.len();
                reports.push(finish_draft(existing, idx));
            }
            continue;
        }
        let unquoted = unquote_report_line(line);
        if let Some(draft) = current.as_mut() {
            draft.lines.push(unquoted.to_owned());
        } else {
            orphan.push(unquoted.to_owned());
        }
    }

    if let Some(existing) = current {
        let idx = reports.len();
        reports.push(finish_draft(existing, idx));
    } else if !orphan.join("\n").trim().is_empty() {
        let idx = reports.len();
        reports.push(finish_draft(
            Draft {
                sequence: None,
                thread_id: None,
                machine: None,
                status_text: String::new(),
                observed_by_goat: false,
                lines: orphan,
            },
            idx,
        ));
    }
}

fn line_tag_index(text: &str, tag: &str, from: usize) -> Option<usize> {
    let mut search = from;
    while search < text.len() {
        let rel = text[search..].find(tag)?;
        let found = search + rel;
        let mut line_start = found;
        while line_start > 0 {
            let prev = text.as_bytes()[line_start - 1];
            if prev == b' ' || prev == b'\t' {
                line_start -= 1;
            } else {
                break;
            }
        }
        if line_start == 0 || text.as_bytes()[line_start - 1] == b'\n' || line_start == from {
            return Some(found);
        }
        let between = &text[from..found];
        let after = &text[found + tag.len()..];
        if !between.contains('\n') && after.trim().is_empty() {
            return Some(found);
        }
        search = found + tag.len();
    }
    None
}

/// Parse `<remote_reports>` frames at the start of `text`, returning `None` for any other message.
pub fn parse_remote_reports(text: &str) -> Option<RemoteReportsMessage> {
    if !text.trim_start().starts_with(OPEN_TAG) {
        return None;
    }
    let mut reports = Vec::new();
    let mut outside_parts: Vec<&str> = Vec::new();
    let mut cursor = 0usize;

    while cursor < text.len() {
        let Some(open_idx) = line_tag_index(text, OPEN_TAG, cursor) else {
            outside_parts.push(&text[cursor..]);
            break;
        };
        outside_parts.push(&text[cursor..open_idx]);
        let body_start = open_idx + OPEN_TAG.len();
        let close_idx = line_tag_index(text, CLOSE_TAG, body_start);
        let inner_end = close_idx.unwrap_or(text.len());
        parse_block(&text[body_start..inner_end], &mut reports);
        cursor = close_idx.map_or(text.len(), |c| c + CLOSE_TAG.len());
    }

    if reports.is_empty() {
        return None;
    }
    let raw_outside = outside_parts.join("\n");
    let outside = sanitize_assistant_text(&raw_outside, false)
        .trim()
        .to_owned();
    Some(RemoteReportsMessage { reports, outside })
}
