//! Retries, errors, approval and question requests, and async subagent snapshots.

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, ProviderFailure, ProviderRequestKind, ProviderRetry,
    RequestId, RequestKind, SubagentOrigin, TurnItemBody, TurnItemStatus, UserInputOption,
    UserInputQuestion,
};
use goat2_engine_api::EngineEvent;
use serde_json::Value;

use super::{Translator, content, s};

/// mhc's permission prompt answers (`maho-ext-permission-system` `show_permission_prompt`).
/// mhc's other allow, "Allow always", writes the rule to the project's approval store on disk,
/// so it is never sent for a session-only approval: GOAT's own session cache covers that.
pub(in crate::pi) const MHC_ALLOW_ONCE: &str = "Allow once";
pub(in crate::pi) const MHC_DENY: &str = "Deny";
const MHC_ALLOW_ALWAYS: &str = "Allow always";
const MHC_DENY_WITH_FEEDBACK: &str = "Deny with feedback";
const MHC_PERMISSION_TITLE: &str = "Permission required: ";

impl Translator {
    /// An mhc permission prompt, recognized by its exact shape only: a `select` titled
    /// `Permission required: <permission>`, then `\n\n` and at least one detail line, offering "Allow once",
    /// "Allow always", at most one wider-scope label, "Deny" and "Deny with feedback".
    /// Returns the title's first line and the details. Pi and OmO selects are never prompts.
    pub(in crate::pi) fn mhc_permission<'a>(&self, event: &'a Value) -> Option<(&'a str, &'a str)> {
        if self.driver != "mhc" || s(event, "method") != Some("select") {
            return None;
        }
        let title = s(event, "title")?;
        let (head, detail) = title.split_once("\n\n")?;
        let name = head.strip_prefix(MHC_PERMISSION_TITLE)?;
        let options = event
            .get("options")?
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?;
        let known = [
            MHC_ALLOW_ONCE,
            MHC_ALLOW_ALWAYS,
            MHC_DENY,
            MHC_DENY_WITH_FEEDBACK,
        ];
        let shape = match options.as_slice() {
            [
                MHC_ALLOW_ONCE,
                MHC_ALLOW_ALWAYS,
                MHC_DENY,
                MHC_DENY_WITH_FEEDBACK,
            ] => true,
            [
                MHC_ALLOW_ONCE,
                MHC_ALLOW_ALWAYS,
                wider,
                MHC_DENY,
                MHC_DENY_WITH_FEEDBACK,
            ] => !wider.trim().is_empty() && !known.contains(wider),
            _ => false,
        };
        (shape && !name.trim().is_empty() && !name.contains('\n') && !detail.trim().is_empty())
            .then_some((head, detail))
    }
    pub(super) fn retry_item(
        &mut self,
        turn: &str,
        retry: ProviderRetry,
        message: String,
        status: TurnItemStatus,
        retryable: bool,
    ) -> EngineEvent {
        let id = format!("terminal-failure:{turn}");
        let code = super::super::failure::code_of(&message);
        self.emit(
            turn,
            &id,
            status,
            None,
            TurnItemBody::Error {
                failure: ProviderFailure {
                    class: super::super::failure::class_of(&message).0,
                    message,
                    code: code.map(str::to_owned),
                    retryable: Some(retryable || code.is_some()),
                    reset_at: None,
                    log: None,
                },
                retry: Some(retry),
            },
            None,
        )
    }
    pub(super) fn error(&mut self, turn: &str, id: &str, message: String) -> EngineEvent {
        use crate::inline_image::SizeError;
        let schema = super::super::failure::code_of(&message);
        let code = if message == SizeError::Exhausted.to_string() {
            Some("compression_exhausted".to_owned())
        } else if message == SizeError::Payload.to_string() {
            Some("payload_too_large".to_owned())
        } else {
            schema.map(str::to_owned)
        };
        self.emit(
            turn,
            id,
            TurnItemStatus::Failed,
            None,
            TurnItemBody::Error {
                failure: ProviderFailure {
                    class: super::super::failure::class_of(&message).0,
                    message,
                    retryable: code.as_ref().map(|_| schema.is_some()),
                    code,
                    reset_at: None,
                    log: None,
                },
                retry: None,
            },
            None,
        )
    }
    pub(super) fn request(&mut self, out: &mut Vec<EngineEvent>, event: &Value, turn: &str) {
        let Some(method) = s(event, "method") else {
            return;
        };
        if !matches!(method, "confirm" | "select" | "input" | "editor") {
            return;
        }
        let Some(id) = s(event, "id") else {
            return;
        };
        if !self.pending.insert(id.into()) {
            return;
        }
        let title = s(event, "title")
            .filter(|t| !t.trim().is_empty())
            .unwrap_or("Question");
        let detail = s(event, "message")
            .or_else(|| s(event, "placeholder"))
            .filter(|t| !t.trim().is_empty());
        let request_id = RequestId::new(Self::item_id(turn, id).0);
        if let Some((head, detail)) = self.mhc_permission(event) {
            // mhc asks for every file tool (edit, write, apply_patch, multiedit) as `edit`.
            let file = head.strip_prefix(MHC_PERMISSION_TITLE) == Some("edit");
            // A prompt GOAT never remembers gets no "for session" choice, which would do nothing
            // (as Codex's `command_options` when session approval is disallowed). The key is the
            // one the pump caches under.
            let cacheable = !super::super::session::is_non_cacheable_approval(
                s(event, "title").unwrap_or(""),
                s(event, "message").unwrap_or(""),
            );
            let option = |decision, label: &str| ApprovalOption {
                decision,
                label: label.to_owned(),
                warning: None,
            };
            let body = TurnItemBody::ApprovalRequest {
                request_id,
                request_kind: if file {
                    ProviderRequestKind::FileChange
                } else {
                    ProviderRequestKind::Command
                },
                prompt: Some(detail.to_owned()),
                reason: None,
                options: (!cacheable).then(|| {
                    vec![
                        option(ApprovalDecision::Accept, "Allow"),
                        option(ApprovalDecision::Decline, "Decline"),
                        option(ApprovalDecision::Cancel, "Cancel"),
                    ]
                }),
                exact: false,
            };
            let opened = self.open_request(
                turn,
                id,
                head,
                RequestKind::Approval,
                detail.to_owned(),
                body,
            );
            out.push(opened);
            return;
        }
        let is_screen_confirm = method == "confirm" && title == "Allow Screen tool?";
        let summary = if is_screen_confirm {
            "Screen tool".to_owned()
        } else {
            detail.unwrap_or(title).to_owned()
        };
        let body = if method == "confirm" {
            if is_screen_confirm {
                TurnItemBody::ApprovalRequest {
                    request_id,
                    request_kind: ProviderRequestKind::Command,
                    prompt: Some("Screen tool".to_owned()),
                    reason: detail.map(str::to_owned),
                    options: None,
                    exact: false,
                }
            } else {
                let file = matches!(title, "Allow edit?" | "Allow write?");
                TurnItemBody::ApprovalRequest {
                    request_id,
                    request_kind: if file {
                        ProviderRequestKind::FileChange
                    } else {
                        ProviderRequestKind::Command
                    },
                    prompt: Some(summary.clone()),
                    reason: None,
                    options: None,
                    exact: false,
                }
            }
        } else {
            let options = if method == "select" {
                event
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(|v| UserInputOption {
                                label: if v.is_empty() { "Empty value" } else { v }.into(),
                                description: if v.is_empty() { "Empty value" } else { v }.into(),
                                value: Some(v.into()),
                                preview: None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else if method == "input" {
                vec![UserInputOption {
                    label: "Submit empty value".into(),
                    description: "Send an empty string to the extension.".into(),
                    value: Some("".into()),
                    preview: None,
                }]
            } else {
                vec![]
            };
            let question = self
                .structured_question(event)
                .map(|(question, _)| question);
            TurnItemBody::UserInputRequest {
                restart_message_eligible: question
                    .as_ref()
                    .map(|q| !q.question.trim().is_empty())
                    .unwrap_or(!summary.trim().is_empty())
                    .then_some(true),
                request_id,
                questions: vec![question.unwrap_or(UserInputQuestion {
                    id: id.into(),
                    header: if detail.is_some() { title } else { "Question" }.into(),
                    question: summary.clone(),
                    options,
                    multi_select: None,
                    allow_custom_answer: None,
                    initial_answer:
                        (method == "editor").then(|| s(event, "prefill").unwrap_or("").into()),
                    required: None,
                })],
            }
        };
        let kind = if method == "confirm" {
            RequestKind::Approval
        } else {
            RequestKind::Question
        };
        let opened = self.open_request(turn, id, title, kind, summary, body);
        out.push(opened);
    }
    fn open_request(
        &mut self,
        turn: &str,
        id: &str,
        title: &str,
        kind: RequestKind,
        summary: String,
        body: TurnItemBody,
    ) -> EngineEvent {
        let item = self.item(
            turn,
            id,
            TurnItemStatus::Waiting,
            Some(title.into()),
            body,
            None,
        );
        EngineEvent::RequestOpened {
            turn_id: turn.into(),
            key: id.into(),
            item_id: Some(item.id.clone()),
            kind,
            summary,
            item: Some(Box::new(item)),
        }
    }
    pub(in crate::pi) fn structured_question(
        &self,
        event: &Value,
    ) -> Option<(UserInputQuestion, super::super::dialog::Route)> {
        let id = s(event, "id")?;
        self.tools
            .values()
            .filter(|tool| tool.active && tool.name == "ask_user_question")
            .find_map(|tool| super::super::dialog::recognize(id, event, &tool.args))
    }
    pub(super) fn async_snapshot(&mut self, out: &mut Vec<EngineEvent>, _turn: &str) {
        for run in self.async_latest.clone() {
            let Some(run_id) = s(&run, "id") else {
                continue;
            };
            let Some((tool, turn)) = self.async_tools.get(run_id).cloned() else {
                continue;
            };
            let mut unsettled = false;
            if let Some(children) = run.get("children").and_then(Value::as_array) {
                for child in children.iter().take(256) {
                    let (Some(id), Some(agent), Some(state)) =
                        (s(child, "id"), s(child, "agent"), s(child, "state"))
                    else {
                        continue;
                    };
                    if s(child, "kind") != Some("step") {
                        continue;
                    }
                    let status = match state {
                        "queued" => "pending",
                        "running" => "running",
                        "paused" => "waiting",
                        "complete" | "partial" => "completed",
                        "failed" | "rejected" => "failed",
                        "stopped" => "interrupted",
                        _ => continue,
                    };
                    unsettled |= matches!(status, "pending" | "running" | "waiting");
                    let key = (run_id.to_owned(), id.to_owned());
                    let model = s(child, "model").unwrap_or("");
                    if self
                        .async_emitted
                        .get(&key)
                        .is_some_and(|(_, old_status, old_model)| {
                            old_status == status && old_model == model
                        })
                    {
                        continue;
                    }
                    self.async_emitted
                        .insert(key, (agent.to_owned(), status.to_owned(), model.to_owned()));
                    let result = serde_json::json!({"details":{"results":[{"agent":agent,"task":"","asyncMemberId":id,"asyncStatus":status}]}});
                    self.subagents(out, &turn, &tool, &result, false);
                }
            }
            if !unsettled
                && matches!(
                    s(&run, "state"),
                    Some("complete" | "partial" | "failed" | "rejected" | "stopped")
                )
            {
                let final_status = if matches!(s(&run, "state"), Some("complete" | "partial")) {
                    "completed"
                } else {
                    "interrupted"
                };
                let missing: Vec<_> = self
                    .async_emitted
                    .iter()
                    .filter(|((id, _), (_, status, _))| {
                        id == run_id && matches!(status.as_str(), "pending" | "running" | "waiting")
                    })
                    .map(|((_, id), (agent, _, _))| (id.clone(), agent.clone()))
                    .collect();
                for (id, agent) in missing {
                    let result = serde_json::json!({"details":{"results":[{"agent":agent,"task":"","asyncMemberId":id,"asyncStatus":final_status}]}});
                    self.subagents(out, &turn, &tool, &result, false);
                }
                self.async_emitted.retain(|(id, _), _| id != run_id);
                self.async_tools.remove(run_id);
            }
        }
    }
    pub(super) fn subagents(
        &mut self,
        out: &mut Vec<EngineEvent>,
        turn: &str,
        tool: &str,
        result: &Value,
        ended: bool,
    ) {
        let Some(results) = result.pointer("/details/results").and_then(Value::as_array) else {
            return;
        };
        if results.is_empty()
            && let Some(id) = result.pointer("/details/asyncId").and_then(Value::as_str)
            && self.async_tools.len() < 128
        {
            self.async_tools
                .entry(id.to_owned())
                .or_insert_with(|| (tool.to_owned(), turn.to_owned()));
            self.async_snapshot(out, turn);
        }
        for (index, entry) in results.iter().enumerate() {
            let (Some(agent), Some(task)) = (s(entry, "agent"), s(entry, "task")) else {
                continue;
            };
            let suffix = s(entry, "asyncMemberId")
                .map(str::to_owned)
                .or_else(|| {
                    entry
                        .get("step")
                        .and_then(Value::as_i64)
                        .map(|n| n.to_string())
                })
                .unwrap_or_else(|| index.to_string());
            let id = format!("{tool}:subagent:{suffix}");
            let finished = match s(entry, "asyncStatus") {
                Some("pending" | "waiting" | "running") => false,
                Some("completed" | "failed" | "interrupted") => true,
                _ => ended || entry["finished"] == true,
            };
            let status = match s(entry, "asyncStatus") {
                Some("pending") => TurnItemStatus::Pending,
                Some("waiting") => TurnItemStatus::Waiting,
                Some("running") => TurnItemStatus::Running,
                Some("completed") => TurnItemStatus::Completed,
                Some("failed") => TurnItemStatus::Failed,
                Some("interrupted") => TurnItemStatus::Interrupted,
                _ if finished && s(entry, "stopReason") == Some("aborted") => {
                    TurnItemStatus::Interrupted
                }
                _ if finished
                    && (s(entry, "stopReason") == Some("error")
                        || entry.get("exitCode").and_then(Value::as_i64).unwrap_or(0) != 0) =>
                {
                    TurnItemStatus::Failed
                }
                _ if finished => TurnItemStatus::Completed,
                _ => TurnItemStatus::Running,
            };
            let failed = matches!(status, TurnItemStatus::Failed | TurnItemStatus::Interrupted);
            // A failed child's error text or stderr is never passed on; its last answer may be.
            let text = if failed
                && let Some(detail) = s(entry, "errorMessage").or_else(|| s(entry, "stderr"))
            {
                super::super::failure::safe(Some(detail), "Pi subagent failed.")
            } else {
                String::new()
            };
            let text = if text.is_empty() {
                entry
                    .get("messages")
                    .and_then(Value::as_array)
                    .and_then(|a| {
                        a.iter()
                            .rev()
                            .filter(|m| s(m, "role") == Some("assistant"))
                            .map(|m| content(&m["content"]))
                            .find(|t| !t.is_empty())
                    })
                    .unwrap_or_default()
            } else {
                text
            };
            out.push(EngineEvent::SubagentUpdate {
                turn_id: Some(turn.into()),
                subagent_id: id.clone(),
                status: status.clone(),
                title: Some(agent.into()),
                progress: (!finished && !text.is_empty()).then(|| text.chars().take(200).collect()),
            });
            if finished {
                let model = s(entry, "model").and_then(|m| {
                    let trimmed = m.trim();
                    (!trimmed.is_empty()
                        && trimmed.encode_utf16().count() <= 200
                        && !trimmed
                            .chars()
                            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
                    .then(|| trimmed.to_owned())
                });
                let duration_ms = entry
                    .get("durationMs")
                    .or_else(|| entry.get("duration_ms"))
                    .and_then(Value::as_u64);
                let body = TurnItemBody::Subagent {
                    subagent_id: id.clone(),
                    origin: SubagentOrigin::ProviderNative,
                    driver: self.driver.into(),
                    provider_instance_id: self.provider_instance_id.clone(),
                    child_thread_id: None,
                    child_session_id: None,
                    model,
                    duration_ms,
                    prompt: task.into(),
                    progress: None,
                    result: (!text.is_empty()).then(|| text.chars().take(10_000).collect()),
                };
                out.push(self.emit(turn, &id, status, Some(agent.into()), body, Some(tool)));
            }
        }
    }
}
