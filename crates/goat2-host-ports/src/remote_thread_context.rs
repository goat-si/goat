//! Remote thread context for batches: the read limits and the text a caller's model sees for a thread
//! on another machine (moved out of goat2-host-core's mcp/remote_dispatch/remote_read.rs, which keeps
//! the dialing; the host-core-src-lines ratchet). Pure: a thread read answer in, text out.

use std::time::Duration;

use goat2_contracts::LogEvent;
use goat2_contracts::text::clamp_chars;
use serde_json::Value;

pub const REMOTE_THREAD_CONTEXT_READ_LIMIT: u32 = 100;
pub const REMOTE_THREAD_CONTEXT_MAX_CHARS_PER_ITEM: u32 = 1_500;
pub const REMOTE_THREAD_CONTEXT_MAX_CHARS_PER_THREAD: usize = 8_000;
pub const REMOTE_THREAD_CONTEXT_MAX_TOTAL_CHARS: usize = 24_000;
pub const REMOTE_THREAD_CONTEXT_MAX_REASON_CHARS: usize = 240;
pub const REMOTE_THREAD_CONTEXT_RPC_TIMEOUT: Duration = Duration::from_secs(5);

pub fn sanitize_context_reason(raw: &str) -> String {
    let collapsed = raw
        .chars()
        .map(|c| {
            if c == '\r' || c == '\n' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .filter(|c| !c.is_control())
        .collect::<String>();
    let trimmed = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        return "remote read failed".to_owned();
    }
    clamp_chars(&trimmed, REMOTE_THREAD_CONTEXT_MAX_REASON_CHARS)
}

pub fn format_remote_read_content(value: &Value, max_chars: usize) -> (Option<String>, String) {
    let title = value
        .get("card")
        .and_then(|c| c.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut entries: Vec<String> = Vec::new();
    let mut last_user_text: Option<String> = None;
    if let Some(raw_lines) = value.get("lines").and_then(Value::as_array) {
        for raw_line in raw_lines {
            let Ok(line) = serde_json::from_value::<goat2_contracts::LogLine>(raw_line.clone())
            else {
                continue;
            };
            match line.event {
                LogEvent::InputAccepted(input) => {
                    let text = input.text.trim();
                    if !text.is_empty() {
                        last_user_text = Some(text.to_owned());
                        let quote = input.quoted_message.as_deref();
                        let said = goat2_contracts::transcript_text(quote, text);
                        let said = crate::core::instructions_framing::with_earlier_external_note(
                            &input.from,
                            &said,
                        );
                        entries.push(format!("User: {said}"));
                    }
                }
                LogEvent::ItemCompleted(ic) => match ic.item.body {
                    goat2_contracts::TurnItemBody::UserMessage { text, .. } => {
                        let text = text.trim();
                        if !text.is_empty() && last_user_text.as_deref() != Some(text) {
                            last_user_text = Some(text.to_owned());
                            entries.push(format!("User: {text}"));
                        }
                    }
                    goat2_contracts::TurnItemBody::AssistantMessage { text, .. } => {
                        let text = text.trim();
                        if !text.is_empty() {
                            last_user_text = None;
                            entries.push(format!("Assistant: {text}"));
                        }
                    }
                    goat2_contracts::TurnItemBody::ProposedPlan { markdown, .. } => {
                        let text = markdown.trim();
                        if !text.is_empty() {
                            last_user_text = None;
                            entries.push(format!("Proposed plan: {text}"));
                        }
                    }
                    _ => {}
                },
                LogEvent::UserNotified(n) => {
                    let text = n.text.trim();
                    if !text.is_empty() {
                        last_user_text = None;
                        entries.push(
                            match crate::core::instructions_framing::external_notice_note(&n) {
                                Some(note) => format!("External: {note}\n\n{text}"),
                                None => format!("Assistant: {text}"),
                            },
                        );
                    }
                }
                LogEvent::ChildReported(r) => {
                    let text = r.summary.trim();
                    if !text.is_empty() {
                        last_user_text = None;
                        entries.push(format!("Child report: {text}"));
                    }
                }
                _ => {}
            }
        }
    }

    if entries.is_empty()
        && let Some(excerpt) = value
            .get("card")
            .and_then(|c| c.get("latestAnswerExcerpt"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        entries.push(format!("Latest excerpt: {excerpt}"));
    }

    if entries.is_empty() {
        return (title, "(no messages yet)".to_owned());
    }

    // Keep the most recent entries within the character budget.
    let mut kept_rev: Vec<String> = Vec::new();
    let mut used_chars = 0usize;
    let mut truncated = false;
    for entry in entries.into_iter().rev() {
        let entry_chars = entry.chars().count();
        let sep = usize::from(!kept_rev.is_empty());
        if used_chars + sep + entry_chars <= max_chars {
            used_chars += sep + entry_chars;
            kept_rev.push(entry);
        } else {
            if kept_rev.is_empty() && max_chars > 0 {
                kept_rev.push(clamp_chars(&entry, max_chars));
            }
            truncated = true;
            break;
        }
    }
    kept_rev.reverse();
    let mut body = String::new();
    if truncated {
        body.push_str("[earlier messages omitted]\n");
    }
    body.push_str(&kept_rev.join("\n"));
    (title, body)
}
