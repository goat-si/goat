//! Pure JSON host-frame decoder for the `M1-INT` zero-ping-pong pipeline.

use serde_json::Value;

use super::types::ParsedPipelineFrame;

/// Parse one raw UTF-8 JSON host frame into a typed [`ParsedPipelineFrame`] without panicking.
pub fn parse_pipeline_frame(raw_json: &str) -> ParsedPipelineFrame {
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return ParsedPipelineFrame::Other {
            frame_type: "invalid_json".into(),
        };
    };
    let Some(obj) = val.as_object() else {
        return ParsedPipelineFrame::Other {
            frame_type: "non_object".into(),
        };
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| obj.get("method").and_then(Value::as_str))
        .unwrap_or("unknown");

    match kind {
        "text_append" => {
            let Some(thread_id) = obj.get("threadId").and_then(Value::as_str) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(item_id) = obj.get("itemId").and_then(Value::as_str) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(text) = obj.get("text").and_then(Value::as_str) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let offset = obj.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let stream_kind = obj
                .get("streamKind")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let is_final = obj.get("isFinal").and_then(Value::as_bool).unwrap_or(false);
            let title = obj.get("title").and_then(Value::as_str).map(str::to_owned);
            let needs_you = obj.get("needsYou").and_then(Value::as_bool);
            ParsedPipelineFrame::TextAppend {
                thread_id: thread_id.to_owned(),
                item_id: item_id.to_owned(),
                offset,
                text: text.to_owned(),
                stream_kind,
                is_final,
                title,
                needs_you,
            }
        }
        "thread_status" | "activity_upsert" => {
            let Some(thread_id) = obj.get("threadId").and_then(Value::as_str) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            ParsedPipelineFrame::ThreadStatus {
                thread_id: thread_id.to_owned(),
                title: obj.get("title").and_then(Value::as_str).map(str::to_owned),
                preview: obj
                    .get("preview")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                is_running: obj
                    .get("isRunning")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                needs_you: obj
                    .get("needsYou")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }
        }
        "outbox_ack" => {
            if let Some(id) = obj.get("clientRequestId").and_then(Value::as_str)
                && !id.trim().is_empty()
            {
                return ParsedPipelineFrame::OutboxAck {
                    client_request_id: id.to_owned(),
                };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        other => ParsedPipelineFrame::Other {
            frame_type: other.to_owned(),
        },
    }
}
