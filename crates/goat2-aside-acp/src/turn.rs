//! Turn execution (Remote Control WS streaming + CLI fallback streaming + suspension bridging).

use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};

use crate::catalog::TransportMode;
use crate::cli::{self, CliStreamEvent, cli_event_to_acp_update};
use crate::errors::AsideError;
use crate::remote::{RemoteControlClient, RemoteTurnRequest, SuspensionRequest};
use crate::server::{LiveSession, ServerContext};
use crate::state::{ActiveSessionJournalEntry, now_epoch_ms};

pub(crate) async fn handle_session_prompt(
    ctx: Arc<ServerContext>,
    id: Option<Value>,
    params: Value,
) {
    let Some(session_id) = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing sessionId"));
        }
        return;
    };

    let prompt_text = extract_prompt_text(&params);
    if prompt_text.trim().is_empty() {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Empty prompt"));
        }
        return;
    }

    let Some(mut sess) = ctx.sessions.lock().await.get(&session_id).cloned() else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Unknown sessionId"));
        }
        return;
    };

    let (cancel_tx, cancel_rx) = watch::channel(false);
    ctx.active_cancels
        .lock()
        .await
        .insert(session_id.clone(), cancel_tx);

    let profile_key = ctx.config.profile_lock_key();
    let _profile_lock = match ctx.state.lock_profile(&profile_key).await {
        Ok(lock) => lock,
        Err(err) => {
            ctx.active_cancels.lock().await.remove(&session_id);
            if let Some(req_id) = id {
                ctx.send_error(
                    req_id,
                    &AsideError::internal(format!("failed acquiring profile lock: {err}")),
                );
            }
            return;
        }
    };

    let turn_result = if sess.transport == TransportMode::RemoteControl
        && let (Some(remote), Some(host_id)) = (&ctx.remote, sess.remote_host_id.clone())
    {
        run_remote_turn(
            &ctx,
            remote,
            &host_id,
            &mut sess,
            &prompt_text,
            &profile_key,
            cancel_rx,
        )
        .await
    } else {
        run_cli_turn(&ctx, &mut sess, &prompt_text, &profile_key, cancel_rx).await
    };

    ctx.active_cancels.lock().await.remove(&session_id);

    match turn_result {
        Ok((assistant_text, stop_reason)) => {
            record_summary_turn(&mut sess, &prompt_text, &assistant_text);
            sess.committed_selection = Some(sess.selection.clone());
            ctx.persist_session(&sess);
            ctx.sessions.lock().await.insert(session_id.clone(), sess);
            if let Some(req_id) = id {
                ctx.send_response(req_id, json!({ "stopReason": stop_reason }));
            }
        }
        Err(err) => {
            if let Some(req_id) = id {
                ctx.send_error(req_id, &err);
            }
        }
    }
}

async fn run_remote_turn(
    ctx: &Arc<ServerContext>,
    remote: &RemoteControlClient,
    host_id: &str,
    sess: &mut LiveSession,
    prompt_text: &str,
    profile_key: &str,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(String, String), AsideError> {
    let aside_sid = if let Some(existing_id) = sess.aside_session_id.clone() {
        if sess.committed_selection.as_ref() != Some(&sess.selection) {
            remote
                .update_session(
                    host_id,
                    &existing_id,
                    &sess.selection,
                    Some(&sess.working_dirs),
                )
                .await?;
        }
        existing_id
    } else {
        let created = remote
            .create_session(
                host_id,
                sess.project_id.as_deref(),
                &sess.working_dirs,
                &sess.selection,
            )
            .await?;
        sess.aside_session_id = Some(created.clone());
        ctx.persist_session(sess);
        created
    };

    let _ = ctx.state.record_active_session(ActiveSessionJournalEntry {
        acp_session_id: sess.acp_session_id.clone(),
        aside_session_id: aside_sid.clone(),
        transport: TransportMode::RemoteControl.as_str().to_owned(),
        pid: std::process::id(),
        profile_key: profile_key.to_owned(),
        started_at_ms: now_epoch_ms(),
    });

    let effective_prompt = if sess.committed_selection.is_none()
        && sess.project_id.is_none()
        && !sess.cwd.is_empty()
    {
        format!("[Workspace directory: {}]\n\n{}", sess.cwd, prompt_text)
    } else {
        prompt_text.to_owned()
    };

    let (updates_tx, mut updates_rx) = mpsc::unbounded_channel::<Value>();
    let (susp_tx, mut susp_rx) = mpsc::unbounded_channel::<SuspensionRequest>();

    let update_ctx = Arc::clone(ctx);
    let sid_for_updates = sess.acp_session_id.clone();
    let updates_task = tokio::spawn(async move {
        while let Some(update) = updates_rx.recv().await {
            update_ctx.send_session_update(&sid_for_updates, update);
        }
    });

    let susp_ctx = Arc::clone(ctx);
    let susp_task = tokio::spawn(async move {
        while let Some(req) = susp_rx.recv().await {
            forward_suspension_request(&susp_ctx, req).await;
        }
    });

    let res = remote
        .run_streaming_turn(RemoteTurnRequest {
            host_id,
            acp_session_id: &sess.acp_session_id,
            aside_session_id: &aside_sid,
            prompt: &effective_prompt,
            cancel_rx,
            updates_tx,
            suspensions_tx: susp_tx,
        })
        .await;

    let _ = updates_task.await;
    let _ = susp_task.await;
    let _ = ctx.state.clear_active_session(&aside_sid);
    res
}

async fn forward_suspension_request(ctx: &Arc<ServerContext>, req: SuspensionRequest) {
    match req {
        SuspensionRequest::Permission {
            session_id,
            tool_call_id,
            title,
            raw_input,
            reply,
        } => {
            let resp = ctx
                .send_client_request(
                    "session/request_permission",
                    json!({
                        "sessionId": session_id,
                        "toolCall": {
                            "toolCallId": tool_call_id,
                            "title": title,
                            "kind": "other",
                            "rawInput": raw_input
                        },
                        "options": [
                            { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                            { "optionId": "allow_always", "name": "Always allow", "kind": "allow_always" },
                            { "optionId": "reject_once", "name": "Deny", "kind": "reject_once" }
                        ]
                    }),
                )
                .await;
            let option_id = resp
                .as_ref()
                .and_then(|r| r.pointer("/result/outcome/optionId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let _ = reply.send(option_id);
        }
        SuspensionRequest::Question {
            session_id,
            message,
            questions,
            reply,
        } => {
            let schema = build_elicitation_schema(&questions);
            let resp = ctx
                .send_client_request(
                    "elicitation/create",
                    json!({
                        "sessionId": session_id,
                        "mode": "form",
                        "message": message,
                        "requestedSchema": schema
                    }),
                )
                .await;
            let answers = resp
                .as_ref()
                .filter(|r| r.pointer("/result/action").and_then(Value::as_str) == Some("accept"))
                .and_then(|r| r.pointer("/result/content"))
                .and_then(Value::as_object)
                .map(|obj| {
                    Value::Array(
                        obj.iter()
                            .map(|(k, v)| {
                                let ans = v
                                    .as_str()
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| v.to_string());
                                json!({ "header": k, "answer": ans })
                            })
                            .collect(),
                    )
                });
            let _ = reply.send(answers);
        }
    }
}

async fn run_cli_turn(
    ctx: &Arc<ServerContext>,
    sess: &mut LiveSession,
    prompt_text: &str,
    profile_key: &str,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(String, String), AsideError> {
    let selection_changed = sess
        .committed_selection
        .as_ref()
        .is_some_and(|prev| prev != &sess.selection);

    let (resume_id, effective_prompt) = if selection_changed {
        sess.aside_session_id = None;
        let handoff = build_cli_handoff_prompt(&sess.cwd, &sess.recent_summary, prompt_text);
        (None, handoff)
    } else if let Some(existing) = sess.aside_session_id.clone() {
        (Some(existing), prompt_text.to_owned())
    } else {
        let with_cwd = if !sess.cwd.is_empty() {
            format!("[Workspace directory: {}]\n\n{}", sess.cwd, prompt_text)
        } else {
            prompt_text.to_owned()
        };
        (None, with_cwd)
    };

    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<CliStreamEvent>();
    let fwd_ctx = Arc::clone(ctx);
    let acp_sid = sess.acp_session_id.clone();
    let profile_owned = profile_key.to_owned();
    let forward_task = tokio::spawn(async move {
        let mut recorded_sid: Option<String> = None;
        while let Some(ev) = events_rx.recv().await {
            if let CliStreamEvent::SessionId(ref sid) = ev {
                recorded_sid = Some(sid.clone());
                let _ = fwd_ctx
                    .state
                    .record_active_session(ActiveSessionJournalEntry {
                        acp_session_id: acp_sid.clone(),
                        aside_session_id: sid.clone(),
                        transport: TransportMode::CliFallback.as_str().to_owned(),
                        pid: std::process::id(),
                        profile_key: profile_owned.clone(),
                        started_at_ms: now_epoch_ms(),
                    });
            }
            if let Some(update) = cli_event_to_acp_update(&ev) {
                fwd_ctx.send_session_update(&acp_sid, update);
            }
        }
        recorded_sid
    });

    if let Some(ref existing) = resume_id {
        let _ = ctx.state.record_active_session(ActiveSessionJournalEntry {
            acp_session_id: sess.acp_session_id.clone(),
            aside_session_id: existing.clone(),
            transport: TransportMode::CliFallback.as_str().to_owned(),
            pid: std::process::id(),
            profile_key: profile_key.to_owned(),
            started_at_ms: now_epoch_ms(),
        });
    }

    let result = cli::run_streaming_turn(
        &ctx.config,
        &sess.selection,
        resume_id.as_deref(),
        &effective_prompt,
        cancel_rx,
        events_tx,
    )
    .await;

    let observed_sid = forward_task.await.ok().flatten();
    let final_sid = result
        .as_ref()
        .ok()
        .and_then(|r| r.aside_session_id.clone())
        .or(observed_sid)
        .or(resume_id);
    if let Some(sid) = final_sid {
        let _ = ctx.state.clear_active_session(&sid);
        sess.aside_session_id = Some(sid);
    }

    result.map(|r| (r.assistant_text, r.stop_reason))
}

fn extract_prompt_text(params: &Value) -> String {
    let Some(blocks) = params.get("prompt").and_then(Value::as_array) else {
        return params
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
    };
    let mut parts = Vec::new();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(Value::as_str) {
                    parts.push(t.to_owned());
                }
            }
            Some("resource") => {
                if let Some(t) = block.pointer("/resource/text").and_then(Value::as_str) {
                    parts.push(t.to_owned());
                }
            }
            _ => {}
        }
    }
    parts.join("\n")
}

fn build_elicitation_schema(questions: &[Value]) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();
    for (idx, q) in questions.iter().enumerate() {
        let header = q
            .get("header")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("question_{}", idx + 1));
        let title = q
            .get("question")
            .or_else(|| q.get("title"))
            .and_then(Value::as_str)
            .unwrap_or(&header);
        let mut field = Map::new();
        field.insert("type".to_owned(), json!("string"));
        field.insert("title".to_owned(), json!(title));
        if let Some(opts) = q.get("options").and_then(Value::as_array) {
            let labels: Vec<Value> = opts
                .iter()
                .filter_map(|o| {
                    o.as_str()
                        .or_else(|| o.get("label").and_then(Value::as_str))
                        .map(|s| json!(s))
                })
                .collect();
            if !labels.is_empty() {
                field.insert("enum".to_owned(), Value::Array(labels));
            }
        }
        required.push(json!(header));
        props.insert(header, Value::Object(field));
    }
    if props.is_empty() {
        props.insert(
            "response".to_owned(),
            json!({ "type": "string", "title": "Response" }),
        );
        required.push(json!("response"));
    }
    json!({
        "type": "object",
        "properties": props,
        "required": required
    })
}

fn record_summary_turn(sess: &mut LiveSession, prompt: &str, answer: &str) {
    let p_snippet: String = prompt.chars().take(400).collect();
    let a_snippet: String = answer.chars().take(600).collect();
    sess.recent_summary
        .push(format!("User: {p_snippet}\nAssistant: {a_snippet}"));
    if sess.recent_summary.len() > 6 {
        let excess = sess.recent_summary.len() - 6;
        sess.recent_summary.drain(..excess);
    }
}

fn build_cli_handoff_prompt(cwd: &str, recent_summary: &[String], prompt: &str) -> String {
    let mut sections = Vec::new();
    if !cwd.is_empty() {
        sections.push(format!("[Workspace directory: {cwd}]"));
    }
    if !recent_summary.is_empty() {
        sections.push(format!(
            "[Continuing conversation after model/option change]\n{}",
            recent_summary.join("\n---\n")
        ));
    }
    sections.push(prompt.to_owned());
    sections.join("\n\n")
}
