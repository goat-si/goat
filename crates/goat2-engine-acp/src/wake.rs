//! Post-settle evidence and bounded buffering, ported from v1 `wakeEvidence.ts:10-94` and
//! `wakeBuffer.ts:6-78` at 916b5ccc1b2.
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::{flavor::AcpFlavor, items::ToolState};

fn kind(frame: &Value) -> &str {
    frame
        .pointer("/update/sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn display_text(content: &Value) -> Option<&str> {
    match content.get("type")?.as_str()? {
        "text" => content.get("text")?.as_str(),
        "resource" => content
            .pointer("/resource/text")
            .and_then(Value::as_str)
            .or(Some("resource")),
        "resource_link" | "image" | "audio" | "_goat2_unknown" => Some("resource"),
        _ => None,
    }
}

fn monitor_chatter(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)^\s*(?:<monitor-event\s|Monitor\s+[\"']?[0-9a-f-]{8,}[\"']?\s+ended)"#)
            .expect("monitor regex")
    })
    .is_match(text)
}

fn content_display_text(content: Option<&Value>) -> Option<String> {
    let content = content?;
    if let Some(items) = content.as_array() {
        let joined: Vec<&str> = items
            .iter()
            .filter_map(display_text)
            .filter(|s| !s.is_empty())
            .collect();
        return (!joined.is_empty()).then(|| joined.join("\n"));
    }
    display_text(content).map(str::to_owned)
}

fn content_is_plain_text(content: Option<&Value>) -> bool {
    let Some(content) = content else {
        return false;
    };
    if let Some(items) = content.as_array() {
        return !items.is_empty()
            && items
                .iter()
                .all(|c| c.get("type").and_then(Value::as_str) == Some("text"));
    }
    content.get("type").and_then(Value::as_str) == Some("text")
}

/// v1 `acpPostSettleWakeEvidence` / `acpPostSettleContinuationOfferEvidence`.
pub(crate) fn evidence(frame: &Value, flavor: &dyn AcpFlavor) -> (bool, bool) {
    let Some(update) = frame.get("update") else {
        return (false, false);
    };
    let kind = kind(frame);
    let content = update.get("content");
    let text = content_display_text(content);
    let ingests = match kind {
        "agent_message_chunk" | "agent_thought_chunk" | "agent_message" | "agent_thought" => {
            text.as_deref().is_some_and(|s| !s.is_empty())
        }
        "tool_call" | "tool_call_update" => update
            .get("toolCallId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty()),
        "plan" => update.get("entries").is_some_and(Value::is_array),
        "plan_update" => update
            .pointer("/plan/planId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.trim().is_empty()),
        "plan_removed" => update
            .get("planId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.trim().is_empty()),
        "compaction_update" | "compaction_summary_chunk" => update
            .get("compactionId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
        _ => false,
    };
    if !ingests {
        return (false, false);
    }
    if matches!(kind, "agent_message_chunk" | "agent_message") && content_is_plain_text(content) {
        let text = text.as_deref().unwrap_or("");
        if text.trim().is_empty()
            || monitor_chatter(text)
            || !flavor.background_tool_mutations(text).is_empty()
        {
            return (false, false);
        }
    }
    let result = match kind {
        "agent_message_chunk" | "agent_message" => {
            text.as_deref().is_some_and(|s| !s.trim().is_empty())
        }
        "tool_call" | "tool_call_update" => {
            let mut tool = ToolState::default();
            tool.merge(update);
            let tool = flavor.normalize_tool_call(tool);
            matches!(tool.status.as_deref(), Some("completed" | "failed"))
        }
        _ => false,
    };
    (true, result)
}

/// v1 `acpPostSettleWakeShouldBuffer`: running tasks suppress uncorrelated chatter.
pub(crate) fn should_buffer(frame: &Value, background_running: bool) -> bool {
    !background_running
        || !matches!(
            kind(frame),
            "agent_message_chunk" | "agent_thought_chunk" | "agent_message" | "agent_thought"
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Result,
    Thought,
    Other,
}
struct Frame {
    value: Value,
    chars: usize,
    kind: Kind,
}
#[derive(Default)]
pub(crate) struct WakeBuffer {
    frames: Vec<Frame>,
    chars: usize,
}
impl WakeBuffer {
    pub(crate) fn append(&mut self, value: Value, result: bool) -> bool {
        let chars = value.to_string().encode_utf16().count();
        const LIMIT: usize = 4 * 1024 * 1024;
        if chars > LIMIT {
            return false;
        }
        let kind = if result {
            Kind::Result
        } else if matches!(kind(&value), "agent_thought_chunk" | "agent_thought") {
            Kind::Thought
        } else {
            Kind::Other
        };
        while self.frames.len() >= 128 || self.chars + chars > LIMIT {
            let thought = self.frames.iter().position(|f| f.kind == Kind::Thought);
            let candidate = if thought.is_some() || kind == Kind::Thought {
                thought
            } else {
                self.frames.iter().position(|f| f.kind == Kind::Other)
            };
            let Some(index) = candidate else {
                return false;
            };
            self.chars -= self.frames.remove(index).chars;
        }
        self.chars += chars;
        self.frames.push(Frame { value, chars, kind });
        true
    }
    pub(crate) fn into_frames(self) -> Vec<Value> {
        self.frames.into_iter().map(|f| f.value).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn frame(kind: &str, text: &str) -> Value {
        json!({"sessionId":"s", "update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}})
    }
    // v1 wakeBuffer.test.ts:16-30.
    #[test]
    fn evicts_old_thought_to_keep_result_and_recent_thought() {
        let mut buffer = WakeBuffer::default();
        let answer = frame("agent_message_chunk", "answer");
        let stale = frame("agent_thought_chunk", &"a".repeat(2 * 1024 * 1024));
        let recent = frame("agent_thought_chunk", &"b".repeat(2 * 1024 * 1024));
        assert!(buffer.append(answer.clone(), true));
        assert!(buffer.append(stale, false));
        assert!(buffer.append(recent.clone(), false));
        assert_eq!(buffer.into_frames(), vec![answer, recent]);
    }
    // v1 wakeBuffer.test.ts:32-46.
    #[test]
    fn never_evicts_admitted_results() {
        let mut buffer = WakeBuffer::default();
        let first = frame("agent_message_chunk", "first");
        assert!(buffer.append(first.clone(), true));
        for _ in 0..127 {
            assert!(buffer.append(first.clone(), true));
        }
        assert!(!buffer.append(first.clone(), true));
        assert_eq!(buffer.into_frames(), vec![first; 128]);
    }
    #[test]
    fn evidence_excludes_chatter_and_running_tools() {
        let flavor = crate::agents::grok::Grok::default();
        assert_eq!(
            evidence(&frame("agent_message_chunk", " result "), &flavor),
            (true, true)
        );
        assert_eq!(
            evidence(
                &frame("agent_message_chunk", "<monitor-event task_id=\"abc\">"),
                &flavor
            ),
            (false, false)
        );
        let tool = json!({"update":{"sessionUpdate":"tool_call_update","toolCallId":"t","status":"in_progress"}});
        assert_eq!(evidence(&tool, &flavor), (true, false));
        assert!(!should_buffer(&frame("agent_message_chunk", "x"), true));
        assert!(should_buffer(&tool, true));
    }

    #[test]
    fn compaction_completion_does_not_offer_a_continuation() {
        let flavor = crate::agents::grok::Grok::default();
        let frame = json!({"update":{"sessionUpdate":"compaction_update","compactionId":"c1","status":"completed"}});
        assert_eq!(evidence(&frame, &flavor), (true, false));
    }

    #[test]
    fn v2_agent_message_array_offers_continuation_and_respects_buffer_guard() {
        let flavor = crate::agents::grok::Grok::default();
        let msg = json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "agent_message",
                "content": [{"type": "text", "text": "completed background output"}]
            }
        });
        assert_eq!(evidence(&msg, &flavor), (true, true));
        assert!(!should_buffer(&msg, true));
        let chatter = json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "agent_message",
                "content": [{"type": "text", "text": "<monitor-event task_id=\"abc\">"}]
            }
        });
        assert_eq!(evidence(&chatter, &flavor), (false, false));
    }
}
