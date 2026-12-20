//! Pure JSON host-frame decoder for the `M1-INT` zero-ping-pong pipeline.

use serde_json::{Map, Value};

use super::types::{ParsedPipelineFrame, ThreadLifecycleEvent};

fn non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_log_line(obj: &Map<String, Value>) -> Option<ThreadLifecycleEvent> {
    let line_type = obj.get("type").and_then(Value::as_str)?;
    let seq = obj.get("seq").and_then(Value::as_u64);
    let run_id = non_empty_str(obj.get("runId"));

    match line_type {
        "run.started" => Some(ThreadLifecycleEvent::RunStarted { run_id, seq }),
        "item.completed" => {
            let item_obj = obj.get("item").and_then(Value::as_object);
            let item_id = item_obj
                .and_then(|item| non_empty_str(item.get("id")))
                .or_else(|| non_empty_str(obj.get("itemId")))?;
            let item_type = item_obj
                .and_then(|item| non_empty_str(item.get("type")))
                .or_else(|| non_empty_str(obj.get("itemType")));
            Some(ThreadLifecycleEvent::ItemCompleted {
                run_id,
                item_id,
                item_type,
                seq,
            })
        }
        "run.finished" => {
            let outcome =
                non_empty_str(obj.get("outcome")).or_else(|| non_empty_str(obj.get("status")));
            Some(ThreadLifecycleEvent::RunFinished {
                run_id,
                outcome,
                seq,
            })
        }
        _ => None,
    }
}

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
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(item_id) = non_empty_str(obj.get("itemId")) else {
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
            let stream_kind = non_empty_str(obj.get("streamKind"));
            // Real GOAT 2 `HostFrame::TextAppend` has no `isFinal` wire field; completion arrives
            // on `thread_event` / `thread_event_batch` (`item.completed` / `run.finished`). Keep
            // parsing optional `isFinal` for backward compatibility with synthetic frames.
            let is_final = obj.get("isFinal").and_then(Value::as_bool).unwrap_or(false);
            let replace = obj.get("replace").and_then(Value::as_bool).unwrap_or(false);
            let title = obj.get("title").and_then(Value::as_str).map(str::to_owned);
            let needs_you = obj.get("needsYou").and_then(Value::as_bool);
            ParsedPipelineFrame::TextAppend {
                thread_id,
                item_id,
                offset,
                text: text.to_owned(),
                stream_kind,
                is_final,
                replace,
                title,
                needs_you,
            }
        }
        "thread_event" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(line_obj) = obj.get("line").and_then(Value::as_object) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            if let Some(ev) = parse_log_line(line_obj) {
                return ParsedPipelineFrame::ThreadLifecycle {
                    thread_id,
                    events: vec![ev],
                };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        "thread_event_batch" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(lines) = obj.get("lines").and_then(Value::as_array) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let events: Vec<ThreadLifecycleEvent> = lines
                .iter()
                .filter_map(Value::as_object)
                .filter_map(parse_log_line)
                .collect();
            if !events.is_empty() {
                return ParsedPipelineFrame::ThreadLifecycle { thread_id, events };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        "run.started" | "item.completed" | "run.finished" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            if let Some(ev) = parse_log_line(obj) {
                return ParsedPipelineFrame::ThreadLifecycle {
                    thread_id,
                    events: vec![ev],
                };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        "thread_reset" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let epoch = non_empty_str(obj.get("epoch"));
            ParsedPipelineFrame::ThreadReset { thread_id, epoch }
        }
        "thread_status" | "activity_upsert" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            ParsedPipelineFrame::ThreadStatus {
                thread_id,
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
            if let Some(id) = non_empty_str(obj.get("clientRequestId")) {
                return ParsedPipelineFrame::OutboxAck {
                    client_request_id: id,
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
