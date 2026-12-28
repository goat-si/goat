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
/// Muse keeps the item's whole output for `item/readOutput`.
fn has_stored_output(native: &Value) -> bool {
    let stored = &native["outputRef"];
    stored["availability"] == "available" && stored["byteLen"].as_u64().is_some_and(|len| len > 0)
}
fn output_fields(out: &str, native: &Value) -> Value {
    if out.is_empty() {
        // Nothing to show here, but a later read can fetch it.
        return if has_stored_output(native) {
            json!({"outputOmitted":true})
        } else {
            json!({})
        };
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
        "subagent" | "workflow" => {
            return Some(make(
                "subagent",
                agent_body(
                    agent_id(native).clone(),
                    instance_id,
                    agent_title(native),
                    agent_result(native),
                ),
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
        let mut body = output_fields(&output, native);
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
    let mut body = output_fields(&output, native);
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

/// `toolCall`, `userShell`, `subagent` and `workflow` items as they start: the finished row's shape without
/// anything only the end knows. None for tools that have no row.
pub(crate) fn project_started(
    native: &Value,
    turn_id: &str,
    id: &str,
    now: &str,
    instance_id: &str,
) -> Option<Value> {
    let kind = native["kind"].as_str()?;
    if !["toolCall", "userShell", "subagent", "workflow"].contains(&kind) {
        return None;
    }
    let mut row = project_item(native, turn_id, id, now, instance_id)?;
    mark_running(&mut row, now);
    Some(row)
}

fn mark_running(row: &mut Value, now: &str) {
    if let Some(row) = row.as_object_mut() {
        for key in [
            "output",
            "outputOmitted",
            "patchOmitted",
            "exitCode",
            "results",
        ] {
            row.remove(key);
        }
        row.insert("status".into(), json!("running"));
        row.insert("startedAt".into(), json!(now));
        row.insert("completedAt".into(), Value::Null);
        if row.get("type") == Some(&json!("subagent")) {
            row.insert("result".into(), Value::Null);
        }
    }
}

fn first_text<'a>(native: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|key| native[*key].as_str())
        .find(|text| !text.trim().is_empty())
}

/// The id a subagent or workflow is known by. A workflow is named by its run.
pub(crate) fn agent_id(native: &Value) -> &Value {
    let key = if native["kind"] == "workflow" {
        "workflowRunId"
    } else {
        "subagentId"
    };
    native
        .get(key)
        .filter(|v| !v.is_null())
        .unwrap_or(&native["itemId"])
}

fn agent_title(native: &Value) -> Value {
    if native["kind"] == "workflow" {
        return json!(first_text(native, &["entryId", "scriptId"]).unwrap_or("Muse workflow"));
    }
    native
        .get("objective")
        .filter(|v| !v.is_null())
        .or_else(|| native.get("role").filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or(json!("Muse agent"))
}

fn agent_result(native: &Value) -> Value {
    if native["kind"] == "workflow" {
        return json!(first_text(
            native,
            &["finalSummary", "message", "failureReason"]
        ));
    }
    native["result"]
        .get("summary")
        .cloned()
        .unwrap_or(Value::Null)
}

fn agent_body(id: Value, instance_id: &str, prompt: Value, result: Value) -> Value {
    json!({"subagentId":id,"origin":"provider_native","driver":"muse","providerInstanceId":instance_id,"childThreadId":null,"prompt":prompt,"result":result})
}

/// Live progress of a subagent or workflow (engine-helper `engines/muse/index.ts:373`).
pub(crate) fn subagent_update_event(turn_id: &str, native: &Value) -> Value {
    let status = match native["status"].as_str() {
        Some("inProgress") => "running",
        Some("completed") => "completed",
        Some("cancelled") => "cancelled",
        _ => "failed",
    };
    let progress = match native["kind"].as_str() {
        Some("workflow") if status == "running" => json!(native["declaredPhase"].as_str()),
        _ => agent_result(native),
    };
    json!({"type":"subagent_update","turnId":turn_id,"subagentId":agent_id(native),"status":status,"title":agent_title(native),"progress":progress})
}

/// One attempt of one workflow child (`item.children[]`, keyed by `(childId, attempt)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkflowChild {
    /// `<childId>:<attempt>`, unique within its workflow.
    pub(crate) key: String,
    pub(crate) status: &'static str,
    title: String,
    progress: Option<String>,
    result: Option<String>,
}

impl WorkflowChild {
    pub(crate) fn is_running(&self) -> bool {
        self.status == "running"
    }

    pub(crate) fn subagent_id(&self, workflow: &Value) -> String {
        let run = agent_id(workflow).as_str().unwrap_or("workflow");
        format!("{run}:{}", self.key)
    }

    pub(crate) fn update_event(&self, turn_id: &str, workflow: &Value) -> Value {
        json!({"type":"subagent_update","turnId":turn_id,"subagentId":self.subagent_id(workflow),"status":self.status,"title":self.title,"progress":self.progress})
    }

    /// The child's row, below its workflow's.
    pub(crate) fn row(
        &self,
        turn_id: &str,
        workflow: &Value,
        workflow_row: &str,
        now: &str,
        instance_id: &str,
    ) -> Value {
        let mut row = item(
            turn_id,
            &format!("{workflow_row}:{}", self.key),
            Some(&self.key),
            now,
            self.status,
            Value::Null,
            "subagent",
            agent_body(
                json!(self.subagent_id(workflow)),
                instance_id,
                json!(self.title),
                json!(self.result),
            ),
        );
        row["parentItemId"] = json!(workflow_row);
        if self.is_running() {
            mark_running(&mut row, now);
        }
        row
    }
}

/// The attempt's outcome: `terminal`, else `status`. A "completed" attempt with a `failureKind` failed.
/// `status` is an open vocabulary, so an unknown word counts as running while the workflow runs.
fn child_status(child: &Value, workflow_status: &str) -> &'static str {
    let word = child["terminal"]
        .as_str()
        .or_else(|| child["status"].as_str())
        .unwrap_or("");
    match word {
        "completed" if child["failureKind"].is_string() => "failed",
        "completed" | "succeeded" => "completed",
        "failed" | "timedOut" | "rejected" => "failed",
        "cancelled" | "skipped" => "cancelled",
        _ if child["terminal"].is_string() => "failed",
        // The workflow ended without an outcome for this child.
        _ => match workflow_status {
            "inProgress" => "running",
            "completed" => "completed",
            _ => "cancelled",
        },
    }
}

pub(crate) fn workflow_children(workflow: &Value) -> Vec<WorkflowChild> {
    let workflow_status = workflow["status"].as_str().unwrap_or("");
    let children = workflow["children"].as_array().into_iter().flatten();
    children
        .filter_map(|child| {
            let id = child["childId"].as_str()?;
            let status = child_status(child, workflow_status);
            let owned = |key: &str| first_text(child, &[key]).map(str::to_string);
            Some(WorkflowChild {
                key: format!("{id}:{}", child["attempt"].as_u64().unwrap_or(1)),
                status,
                title: owned("label").unwrap_or_else(|| id.to_string()),
                progress: owned("phase"),
                result: owned("failureReason").filter(|_| status == "failed"),
            })
        })
        .collect()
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
    let refused = super::failure::is_policy_refusal(&payload["error"])
        || payload["reason"]
            .as_str()
            .is_some_and(goat2_engine_api::is_policy_refusal);
    let refusal =
        goat2_engine_api::policy_refusal_failure(goat2_engine_api::policy_refusal_message("Muse"));
    let classified = if size_error || refused {
        None
    } else {
        super::failure::turn_category(&payload["error"], detail)
            .map(|category| super::failure::safe_failure("Muse", category))
    };
    let size_message = crate::inline_image::SizeError::Payload.to_string();
    let message = if size_error {
        &size_message
    } else if refused {
        &refusal.message
    } else {
        classified
            .as_ref()
            .map_or("Muse turn failed", |f| f.message.as_str())
    };
    let kind = classified.as_ref().map_or("provider_error", |f| f.kind);
    let (code, retryable) = if size_error {
        (Some("payload_too_large"), Some(false))
    } else if refused {
        (refusal.code.as_deref(), refusal.retryable)
    } else {
        (None, None)
    };
    let failure = item(
        turn_id,
        &format!("{turn_id}:failure"),
        None,
        now,
        "failed",
        Value::Null,
        "error",
        json!({"failure":{"class":kind,"message":message,"code":code,"retryable":retryable}}),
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

    #[test]
    fn a_policy_stop_is_the_shared_failure() {
        for payload in [
            json!({"terminal":"failed","reason":"refusal"}),
            json!({"terminal":"failed","error":{"code":"content_filter","message":"login SECRET"}}),
            json!({"terminal":"failed","error":{"kind":"safety"}}),
        ] {
            let (outcome, row, auth) = turn_failure(&payload, "t", false, "now");
            let message = goat2_engine_api::policy_refusal_message("Muse");
            assert_eq!(outcome, json!({"type":"failed","reason":message}));
            let row = row.expect("an error row");
            assert_eq!(row["failure"]["code"], goat2_engine_api::POLICY_REFUSAL);
            assert_eq!(row["failure"]["retryable"], false);
            assert!(auth.is_none());
        }
        let other = json!({"terminal":"failed","error":{"message":"the refusal of a tool"}});
        let (_, row, _) = turn_failure(&other, "t", false, "now");
        assert!(row.expect("an error row")["failure"]["code"].is_null());
    }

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
            json!({"kind":"workflow","workflowRunId":"run","entryId":"review","finalSummary":"ok"}),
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
    fn request_and_todo_rows_deserialize_as_turn_items() {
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
    fn a_workflow_childs_outcome_wins_over_its_status() {
        let status = |child: Value, workflow: &str| {
            let mut child = child;
            child["childId"] = json!("c");
            workflow_children(&json!({"kind":"workflow","status":workflow,"children":[child]}))[0]
                .status
        };
        for (child, while_running, at_the_end) in [
            (json!({"status":"queued"}), "running", "completed"),
            (json!({"status":"somethingNew"}), "running", "completed"),
            (json!({"status":"completed"}), "completed", "completed"),
            (
                json!({"status":"completed","terminal":"cancelled"}),
                "cancelled",
                "cancelled",
            ),
            (
                json!({"status":"closed","terminal":"completed","failureKind":"x"}),
                "failed",
                "failed",
            ),
            (json!({"status":"skipped"}), "cancelled", "cancelled"),
        ] {
            assert_eq!(
                status(child.clone(), "inProgress"),
                while_running,
                "{child}"
            );
            assert_eq!(status(child.clone(), "completed"), at_the_end, "{child}");
        }
        assert_eq!(
            status(json!({"status":"running"}), "cancelled"),
            "cancelled"
        );
        assert!(workflow_children(&json!({"children":[{"label":"no id"}]})).is_empty());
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
