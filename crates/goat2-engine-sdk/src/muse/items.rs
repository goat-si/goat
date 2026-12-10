//! Muse item projection onto the helper protocol.
#![allow(dead_code)] // Consumed by the native session in the next slice.

use serde_json::{Map, Value, json};

/// Helper `items.ts:64-88` base envelope; `None` native id produces no native reference.
#[allow(clippy::too_many_arguments)]
pub(crate) fn item(
    turn_id: &str,
    id: &str,
    native_id: Option<&str>,
    now: &str,
    status: &str,
    title: Value,
    kind: &str,
    body: Value,
) -> Value {
    let mut value = json!({"id":id,"providerTurnId":turn_id,"nativeItemRef":{"driver":"muse","nativeId":native_id,"strength":if native_id.is_some(){"strong"}else{"none"}},"parentItemId":null,"status":status,"title":title,"startedAt":null,"completedAt":now,"updatedAt":now,"type":kind});
    if let (Some(target), Some(fields)) = (value.as_object_mut(), body.as_object()) {
        target.extend(fields.clone());
    }
    value
}
fn string<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v[*k].as_str())
}
fn text(native: &Value) -> String {
    if let Some(t) = native["text"].as_str() {
        return t.into();
    }
    if let Some(summary) = native["summary"].as_array() {
        return summary
            .iter()
            .map(|s| s.as_str().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
    }
    native["fallbackText"].as_str().unwrap_or("").into()
}
fn output_fields(out: &str) -> Value {
    if out.is_empty() {
        return json!({});
    }
    match serde_json::to_vec(out) {
        Ok(v) if v.len() > goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES => {
            json!({"outputOmitted":true})
        }
        _ => json!({"output":out}),
    }
}
fn contains_any(tool: &str, patterns: &[&str]) -> bool {
    let tool = tool.to_lowercase();
    patterns.iter().any(|p| tool.contains(p))
}

/// Port of `engines/muse/presentation.ts:16-39` and `items.ts:64-101`.
pub(crate) fn project_item(
    native: &Value,
    turn_id: &str,
    id: &str,
    now: &str,
    instance_id: &str,
) -> Option<Value> {
    let native_status = native["status"].as_str().unwrap_or("");
    let status = match native_status {
        "completed" => "completed",
        "cancelled" => "cancelled",
        _ => "failed",
    };
    let kind = native["kind"].as_str().unwrap_or("");
    let native_id = native["itemId"].as_str().unwrap_or("undefined");
    let title = native.get("tool").cloned().unwrap_or(Value::Null);
    let make = |kind: &str, body: Value| {
        item(
            turn_id,
            id,
            Some(native_id),
            now,
            status,
            title.clone(),
            kind,
            body,
        )
    };
    let content = text(native);
    match kind {
        "agentMessage" => {
            return Some(make(
                "assistant_message",
                json!({"messageId":id,"text":content,"streaming":false}),
            ));
        }
        "reasoning" => return Some(make("reasoning", json!({"text":content,"streaming":false}))),
        "userMessage" | "reminderChild" => return None,
        "subagent" => {
            return Some(make(
                "subagent",
                json!({"subagentId":native.get("subagentId").filter(|v| !v.is_null()).unwrap_or(&native["itemId"]),"origin":"provider_native","driver":"muse","providerInstanceId":instance_id,"childThreadId":null,"prompt":native.get("objective").filter(|v| !v.is_null()).or_else(|| native.get("role").filter(|v| !v.is_null())).cloned().unwrap_or(json!("Muse agent")),"result":native["result"].get("summary").cloned().unwrap_or(Value::Null)}),
            ));
        }
        "compaction" => {
            return Some(make(
                "compaction",
                json!({"driver":"muse","summary":if content.is_empty(){native.get("reason").cloned().unwrap_or(Value::Null)}else{json!(content)}}),
            ));
        }
        _ => {}
    }
    let tool = native["tool"].as_str().unwrap_or(kind);
    if kind == "toolCall"
        && ["write_todos", "request_user_input", "workflow"].contains(&tool)
        && native_status != "failed"
    {
        return None;
    }
    let args = native["args"]
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let visible = string(native, &["visibleOutput"])
        .or_else(|| native["result"]["summary"].as_str())
        .or_else(|| string(native, &["text"]))
        .map(str::to_owned)
        .or_else(|| {
            native["summary"].as_array().map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        })
        .or_else(|| {
            string(native, &["finalSummary", "fallbackText", "objective"]).map(str::to_owned)
        })
        .unwrap_or_default();
    let output = if status == "failed" {
        let reason = native["failureReason"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Muse reported {native_status}."));
        if visible.is_empty() {
            reason
        } else {
            format!("{reason}\n{visible}")
        }
    } else {
        visible
    };
    if kind == "userShell" || contains_any(tool, &["shell", "bash", "exec_command"]) {
        let input = string(native, &["commandText"])
            .or_else(|| string(&args, &["command", "cmd"]))
            .or_else(|| native["args"].as_str())
            .unwrap_or("");
        let mut body = output_fields(&output);
        if let Some(obj) = body.as_object_mut() {
            obj.insert("input".into(), json!(input));
            if native["exitCode"].is_number() {
                obj.insert("exitCode".into(), native["exitCode"].clone());
            }
        }
        return Some(make("command_execution", body));
    }
    let path = string(&args, &["file_path", "path", "filePath"])
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if kind == "toolCall"
        && contains_any(tool, &["write", "edit", "patch"])
        && let Some(path) = path
    {
        return Some(make(
            "file_change",
            json!({"fileName":path,"patchOmitted":true}),
        ));
    }
    if kind == "toolCall" && contains_any(tool, &["web", "browse", "fetch"]) {
        let mut body = Map::new();
        if let Some(query) = string(&args, &["query", "url", "pattern"])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body.insert("patterns".into(), json!([query]));
        }
        if let Some(results) = native["visibleOutput"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v["results"].as_array().cloned())
            .filter(|a| !a.is_empty())
        {
            body.insert(
                "results".into(),
                Value::Array(
                    results
                        .iter()
                        .map(|v| {
                            let mut o = Map::new();
                            for key in ["url", "title", "snippet"] {
                                if let Some(s) = v[key].as_str() {
                                    o.insert(key.into(), json!(s));
                                }
                            }
                            Value::Object(o)
                        })
                        .collect(),
                ),
            );
        }
        return Some(make("web_search", Value::Object(body)));
    }
    let mut body = output_fields(&output);
    if let Some(obj) = body.as_object_mut() {
        obj.insert("toolName".into(), json!(tool));
        obj.insert("input".into(), args);
        obj.insert(
            "toolSummary".into(),
            native["result"]
                .get("summary")
                .filter(|v| !v.is_null())
                .or_else(|| native.get("finalSummary").filter(|v| !v.is_null()))
                .or_else(|| native.get("fallbackText").filter(|v| !v.is_null()))
                .cloned()
                .unwrap_or(json!("")),
        );
    }
    Some(make("dynamic_tool", body))
}

/// `session/todoListChanged` projection in `engines/muse/index.ts:432-437`.
pub(crate) fn todo_list_item(turn_id: &str, items: &Value, now: &str) -> Option<Value> {
    let steps: Vec<Value> = items.as_array()?.iter().filter_map(|v| {
        let text = v["text"].as_str()?.trim();
        if text.is_empty() || v["status"].as_str() == Some("cancelled") { return None; }
        Some((text, match v["status"].as_str() { Some("completed") => "completed", Some("inProgress") => "running", _ => "pending" }))
    }).enumerate().map(|(i,(text,status))| json!({"id":format!("{turn_id}:todo:{i}"),"text":text,"status":status})).collect();
    let id = format!("{turn_id}:todo");
    Some(item(
        turn_id,
        &id,
        None,
        now,
        "completed",
        Value::Null,
        "todo_list",
        json!({"planId":id,"steps":steps}),
    ))
}

/// `item/*` subagent event projection in `engines/muse/index.ts:373`.
pub(crate) fn subagent_update_event(turn_id: &str, native: &Value) -> Value {
    let status = match native["status"].as_str() {
        Some("inProgress") => "running",
        Some("completed") => "completed",
        Some("cancelled") => "cancelled",
        _ => "failed",
    };
    json!({"type":"subagent_update","turnId":turn_id,"subagentId":native.get("subagentId").filter(|v| !v.is_null()).unwrap_or(&native["itemId"]),"status":status,"title":native.get("objective").filter(|v| !v.is_null()).or_else(||native.get("role").filter(|v| !v.is_null())).cloned().unwrap_or(json!("Muse agent")),"progress":native["result"].get("summary").cloned().unwrap_or(Value::Null)})
}

/// Retry row construction in `engines/muse/index.ts:396-398`.
pub(crate) fn retry_error_item(
    turn_id: &str,
    key: &str,
    retry: &Value,
    terminal_completed: bool,
    now: &str,
) -> Value {
    item(
        turn_id,
        &format!("{turn_id}:{key}"),
        None,
        now,
        if terminal_completed {
            "completed"
        } else {
            "interrupted"
        },
        Value::Null,
        "error",
        json!({"failure":{"class":"provider_error","message":"Muse model request retried","code":null,"retryable":null},"retry":retry}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projects_visible_items_and_hides_internal_tools() {
        let message = project_item(
            &json!({"kind":"agentMessage","itemId":"m1","status":"completed","text":"hello"}),
            "t",
            "i",
            "now",
            "muse",
        );
        assert_eq!(
            message,
            Some(
                json!({"id":"i","providerTurnId":"t","nativeItemRef":{"driver":"muse","nativeId":"m1","strength":"strong"},"parentItemId":null,"status":"completed","title":null,"startedAt":null,"completedAt":"now","updatedAt":"now","type":"assistant_message","messageId":"i","text":"hello","streaming":false})
            )
        );
        assert!(
            project_item(
                &json!({"kind":"toolCall","tool":"write_todos","status":"completed"}),
                "t",
                "i",
                "now",
                "muse"
            )
            .is_none()
        );
        let shell = project_item(
            &json!({"kind":"toolCall","itemId":"x","tool":"bash","args":"{\"command\":\"pwd\"}","status":"completed","visibleOutput":"/tmp"}),
            "t",
            "i",
            "now",
            "muse",
        );
        assert_eq!(
            shell.as_ref().and_then(|v| v["type"].as_str()),
            Some("command_execution")
        );
        assert_eq!(
            shell.as_ref().and_then(|v| v["input"].as_str()),
            Some("pwd")
        );
        assert_eq!(
            shell.as_ref().and_then(|v| v["output"].as_str()),
            Some("/tmp")
        );
    }
    #[test]
    fn todo_filtering_uses_filtered_indices() {
        let todo = todo_list_item(
            "t",
            &json!([{"text":" A ","status":"completed"},{"text":"x","status":"cancelled"},{"text":" B ","status":"inProgress"}]),
            "now",
        );
        assert_eq!(
            todo.as_ref().map(|v| &v["steps"]),
            Some(
                &json!([{"id":"t:todo:0","text":"A","status":"completed"},{"id":"t:todo:1","text":"B","status":"running"}])
            )
        );
    }
}

/// Per-item field accounting from `engines/muse/index.ts:439-456`.
#[derive(Default)]
pub(crate) struct BoundedDelta {
    bytes: std::collections::HashMap<(String, String), usize>,
}
impl BoundedDelta {
    pub(crate) fn clear_item(&mut self, item_id: &str) {
        self.bytes.retain(|(id, _), _| id != item_id);
    }
    /// Apply the field routing from `index.ts:374-385`; false means an unsupported field.
    pub(crate) fn apply(
        &mut self,
        item_id: &str,
        native: &mut Value,
        field: &str,
        delta: &str,
    ) -> bool {
        let (key, index) = match field {
            "text" => ("text", None),
            "output" | "visibleOutput" => ("visibleOutput", None),
            _ => {
                let Some(suffix) = field.strip_prefix("summary.") else {
                    return false;
                };
                if suffix.is_empty()
                    || (suffix.len() > 1 && suffix.starts_with('0'))
                    || suffix.len() > 2
                    || !suffix.bytes().all(|b| b.is_ascii_digit())
                {
                    return false;
                }
                let Ok(index) = suffix.parse::<usize>() else {
                    return false;
                };
                ("summary", Some(index))
            }
        };
        let Some(obj) = native.as_object_mut() else {
            return false;
        };
        if let Some(index) = index {
            let value = obj.entry(key).or_insert_with(|| json!([]));
            let Some(array) = value.as_array_mut() else {
                return false;
            };
            if array.len() <= index {
                array.resize(index + 1, Value::Null);
            }
            let current = array[index].as_str().unwrap_or("");
            array[index] = Value::String(self.append(item_id, field, current, delta));
        } else {
            let current = obj.get(key).and_then(Value::as_str).unwrap_or("");
            let next = self.append(item_id, key, current, delta);
            obj.insert(key.into(), Value::String(next));
        }
        true
    }
    fn append(&mut self, item_id: &str, field: &str, current: &str, delta: &str) -> String {
        let tracked = self
            .bytes
            .entry((item_id.into(), field.into()))
            .or_insert(current.len());
        let previous = *tracked;
        *tracked = tracked.saturating_add(delta.len());
        let length = current.encode_utf16().count();
        let max = goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES;
        if length > max || previous > max {
            return current.to_owned();
        }
        let remaining = max + 1 - length;
        let mut used = 0;
        let suffix: String = delta
            .chars()
            .take_while(|c| {
                used += c.len_utf16();
                used <= remaining
            })
            .collect();
        format!("{current}{suffix}")
    }
}
