//! Muse item projection onto the helper protocol.

use serde_json::{Map, Value, json};

/// Helper `items.ts:64-88` base envelope; `None` native id produces no native reference.
// discipline-allow: suppression-reason the helper envelope takes the eight base fields of items.ts item() positionally.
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
            let mut body = json!({"driver":"muse"});
            if !content.is_empty() {
                body["summary"] = json!(content);
            } else if let Some(reason) = native.get("reason") {
                body["summary"] = reason.clone();
            }
            return Some(make("compaction", body));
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
    // A Google Workspace tool stays a tool row whatever its name contains, so the store can tell
    // that its output must not be kept.
    let google = goat2_contracts::google_connector_of_tool_name(tool).is_some();
    if kind == "userShell" || (!google && contains_any(tool, &["shell", "bash", "exec_command"])) {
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
        && !google
        && contains_any(tool, &["write", "edit", "patch"])
        && let Some(path) = path
    {
        return Some(make(
            "file_change",
            json!({"fileName":path,"patchOmitted":true}),
        ));
    }
    if kind == "toolCall" && !google && contains_any(tool, &["web", "browse", "fetch"]) {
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

/// Completion classification from `engines/muse/index.ts:400-410`.
/// Returns outcome, optional error item, and optional auth-required event.
pub(crate) fn turn_failure(
    payload: &Value,
    turn_id: &str,
    interrupted: bool,
    now: &str,
) -> (Value, Option<Value>, Option<Value>) {
    match payload["terminal"].as_str() {
        Some("completed") => return (json!({"type":"done"}), None, None),
        Some("cancelled") if interrupted => return (json!({"type":"interrupted"}), None, None),
        _ => {}
    }
    let detail = payload["error"]["message"]
        .as_str()
        .or_else(|| payload["reason"].as_str())
        .unwrap_or("");
    // A terminal event follows admission. Never replay a turn that may have run tools.
    let size_error = payload["error"]["status"] == 413
        || payload["error"]["code"] == 413
        || crate::inline_image::too_large(detail);
    let classified = if size_error {
        None
    } else {
        super::failure::turn_category(&payload["error"], detail)
            .map(|category| super::failure::safe_failure("Muse", category))
    };
    let size_message = crate::inline_image::SizeError::Payload.to_string();
    let message = if size_error {
        &size_message
    } else {
        classified
            .as_ref()
            .map_or("Muse turn failed", |f| f.message.as_str())
    };
    let kind = classified.as_ref().map_or("provider_error", |f| f.kind);
    let failure = item(
        turn_id,
        &format!("{turn_id}:failure"),
        None,
        now,
        "failed",
        Value::Null,
        "error",
        json!({"failure":{"class":kind,"message":message,"code":size_error.then_some("payload_too_large"),"retryable":size_error.then_some(false)}}),
    );
    let auth = classified.as_ref().filter(|f| f.auth).map(|_| json!({"type":"auth_required","turnId":turn_id,"url":null,"message":"Muse requires sign-in"}));
    (
        json!({"type":"failed","reason":message}),
        Some(failure),
        auth,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Their output must never be stored, and the store knows them by the tool's name only.
    #[test]
    fn google_workspace_tools_stay_tool_rows_whatever_their_name_contains() {
        for name in [
            "gmail_goat_edit_draft",
            "google-docs_goat.write_text",
            "google_drive_goat_web_view",
            "gmail_goat_shell",
        ] {
            let row = project_item(
                &json!({"kind":"toolCall","itemId":"x","tool":name,"args":"{\"path\":\"a\",\"query\":\"q\"}","status":"completed","visibleOutput":"x"}),
                "t",
                "i",
                "now",
                "muse",
            )
            .expect("a finished tool call is a row");
            assert_eq!(row["type"], "dynamic_tool", "{name}");
            assert_eq!(row["toolName"], name);
        }
    }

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
    // Translator::item fills these four fields before deserializing TurnItem.
    #[test]
    fn projected_rows_deserialize_via_translator_contract() {
        let samples = [
            json!({"kind":"agentMessage","text":"hello"}),
            json!({"kind":"reasoning","text":"thinking"}),
            json!({"kind":"toolCall","tool":"shell","args":"{\"command\":\"ls\"}"}),
            json!({"kind":"toolCall","tool":"edit","args":"{\"path\":\"a.txt\"}"}),
            json!({"kind":"toolCall","tool":"web_search","args":"{\"query\":\"topic\"}"}),
            json!({"kind":"toolCall","tool":"other"}),
            json!({"kind":"subagent","subagentId":"child","objective":"research"}),
            json!({"kind":"compaction","text":"summary"}),
        ];
        for mut native in samples {
            native["itemId"] = json!("native");
            native["status"] = json!("completed");
            let Some(mut projected) =
                project_item(&native, "t", "i", "2026-01-01T00:00:00Z", "muse")
            else {
                panic!("missing projection")
            };
            projected["threadId"] = json!("thread");
            projected["runId"] = Value::Null;
            projected["ordinal"] = json!(1);
            projected["providerThreadId"] = json!("engine");
            let result = serde_json::from_value::<goat2_contracts::TurnItem>(projected);
            assert!(result.is_ok(), "{native}: {result:?}");
        }
    }

    #[test]
    fn request_todo_and_error_rows_deserialize_as_turn_items() {
        use super::super::approvals::{
            approval_request_item, format_approval, question_request_item,
        };
        let now = "2026-01-01T00:00:00Z";
        let formatted = format_approval(&json!({"subject":{"command":"git status"}}), "native");
        let (question, _) = question_request_item(
            "t",
            "question:q",
            "native",
            now,
            &json!([{"id":"native-q","question":"Choose","options":[{"label":"Yes"}]}]),
            false,
            &mut || "handle".to_string(),
        );
        let todo = todo_list_item("t", &json!([{"text":"Do it","status":"inProgress"}]), now);
        let error = retry_error_item(
            "t",
            "retry",
            &json!({"attempt":1,"maxAttempts":null,"retryDelayMs":null}),
            true,
            now,
        );
        for mut projected in [
            Some(approval_request_item(
                "t",
                "approval:q",
                "native",
                now,
                &formatted,
                "command",
                false,
            )),
            Some(question),
            todo,
            Some(error),
        ]
        .into_iter()
        .flatten()
        {
            projected["threadId"] = json!("thread");
            projected["runId"] = Value::Null;
            projected["ordinal"] = json!(1);
            projected["providerThreadId"] = json!("engine");
            let result = serde_json::from_value::<goat2_contracts::TurnItem>(projected.clone());
            assert!(result.is_ok(), "{projected}: {result:?}");
        }
    }

    #[test]
    fn terminal_size_error_never_echoes_provider_text() {
        let (outcome, item, auth) = turn_failure(
            &json!({"terminal":"failed","error":{"status":413,"message":"private detail"}}),
            "t",
            false,
            "now",
        );
        let item = item.unwrap();
        assert_eq!(item["failure"]["code"], "payload_too_large");
        assert_eq!(item["failure"]["retryable"], false);
        assert!(!outcome.to_string().contains("private detail"));
        assert!(auth.is_none());
    }

    #[test]
    fn failure_is_safe_and_classified() {
        for (detail, expected, auth) in [
            (
                "Your API key has expired (sk-SECRET123)",
                "Muse sign-in required: the provider rejected the credentials.",
                true,
            ),
            (
                "HTTP 402 Payment Required: insufficient credits for sk-SECRET123",
                "Muse stopped: the provider account needs billing or credits.",
                false,
            ),
            (
                "The model SECRET123-model does not exist",
                "Muse stopped: the selected model was not found.",
                false,
            ),
        ] {
            let (outcome, item, auth_event) = turn_failure(
                &json!({"terminal":"failed","error":{"message":detail}}),
                "t",
                false,
                "now",
            );
            assert_eq!(outcome["reason"], expected);
            assert_eq!(
                item.as_ref().map(|v| &v["failure"]["message"]),
                Some(&json!(expected))
            );
            assert_eq!(auth_event.is_some(), auth);
            assert!(!format!("{outcome}{item:?}{auth_event:?}").contains("SECRET123"));
        }
        assert_eq!(
            turn_failure(&json!({"terminal":"cancelled"}), "t", true, "now").0,
            json!({"type":"interrupted"})
        );
    }

    #[test]
    fn bounded_delta_routes_fields_and_caps_utf16_safely() {
        let mut native = json!({});
        let mut bounded = BoundedDelta::default();
        assert!(bounded.apply("i", &mut native, "summary.99", "thought"));
        assert_eq!(native["summary"][99], "thought");
        assert!(!bounded.apply("i", &mut native, "summary.100", "bad"));
        assert!(!bounded.apply("i", &mut native, "summary.01", "bad"));
        let limit = goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES;
        let start = "x".repeat(limit);
        let mut native = json!({"text":start});
        assert!(bounded.apply("large", &mut native, "text", "😀"));
        assert_eq!(native["text"].as_str().map(str::len), Some(limit));
        assert!(bounded.apply("large", &mut native, "text", "a"));
        // The discarded surrogate pair is still accounted for in the UTF-8 byte budget.
        assert_eq!(native["text"].as_str().map(str::len), Some(limit));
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
