//! Turn execution (Remote Control WS streaming + CLI fallback streaming + suspension bridging).

use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};

use crate::catalog::{SessionSelection, TransportMode};
use crate::cli::{self, CliStreamEvent, CliTurnRequest, cli_event_to_acp_update};
use crate::errors::AsideError;
use crate::local_media::ArtifactWatch;
use crate::prompt::ExtractedPrompt;
use crate::remote::{RemoteControlClient, RemoteTurnRequest, SuspensionRequest};
use crate::server::ServerContext;
use crate::state::{ActiveSessionJournalEntry, now_epoch_ms};

/// Immutable snapshot of a session's inputs captured right before executing a turn.
struct TurnSnapshot {
    acp_session_id: String,
    aside_session_id: Option<String>,
    cwd: String,
    project_id: Option<String>,
    working_dirs: Vec<String>,
    selection: SessionSelection,
    committed_selection: Option<SessionSelection>,
    transport: TransportMode,
    remote_host_id: Option<String>,
    recent_summary: Vec<String>,
}

struct TurnGuard {
    ctx: Arc<ServerContext>,
    session_id: String,
    done_tx: watch::Sender<bool>,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        let _ = self.done_tx.send(true);
        let ctx = Arc::clone(&self.ctx);
        let sid = self.session_id.clone();
        tokio::spawn(async move {
            ctx.active_turns.lock().await.remove(&sid);
        });
    }
}

pub(crate) async fn handle_session_prompt(
    ctx: Arc<ServerContext>,
    session_id: String,
    id: Option<Value>,
    params: Value,
    mut cancel_rx: watch::Receiver<bool>,
    done_tx: watch::Sender<bool>,
) {
    let _turn_guard = TurnGuard {
        ctx: Arc::clone(&ctx),
        session_id: session_id.clone(),
        done_tx,
    };

    let prompt = match ExtractedPrompt::from_params(&params) {
        Ok(prompt) => prompt,
        Err(err) => {
            if let Some(req_id) = id {
                ctx.send_error(req_id, &err);
            }
            return;
        }
    };
    // Its images are decoded now: the base64 text is not held for the whole turn.
    drop(params);

    if *cancel_rx.borrow() {
        if let Some(req_id) = id {
            ctx.send_response(req_id, json!({ "stopReason": "cancelled" }));
        }
        return;
    }

    let prompt = match crate::proactive::run_command(&ctx, &session_id, prompt).await {
        Ok(Some(prompt)) => prompt,
        Ok(None) => {
            if let Some(req_id) = id {
                ctx.send_response(req_id, json!({ "stopReason": "end_turn" }));
            }
            return;
        }
        Err(err) => {
            if let Some(req_id) = id {
                ctx.send_error(req_id, &err);
            }
            return;
        }
    };

    // Serialize concurrent turns per Aside account/profile via OS advisory file lock, racing
    // against cancellation so a cancelled queued prompt never executes.
    let profile_key = ctx.config.profile_lock_key();
    let _profile_lock = tokio::select! {
        _ = wait_cancel_flag(&mut cancel_rx) => {
            if let Some(req_id) = id {
                ctx.send_response(req_id, json!({ "stopReason": "cancelled" }));
            }
            return;
        }
        res = ctx.state.lock_profile(&profile_key) => {
            match res {
                Ok(lock) => lock,
                Err(err) => {
                    if let Some(req_id) = id {
                        ctx.send_error(
                            req_id,
                            &AsideError::internal(format!("failed acquiring profile lock: {err}")),
                        );
                    }
                    return;
                }
            }
        }
    };

    if *cancel_rx.borrow() {
        if let Some(req_id) = id {
            ctx.send_response(req_id, json!({ "stopReason": "cancelled" }));
        }
        return;
    }

    // Fail-closed guard: retry stopping any unresolved active-session journal entries on this
    // profile (e.g. from a prior failed interrupt/stop) before admitting a new turn.
    match ctx.state.list_unresolved_for_profile(&profile_key) {
        Ok(unresolved) => {
            for entry in unresolved {
                if ctx.stop_journal_entry(&entry).await {
                    let _ = ctx.state.clear_active_session(&entry.aside_session_id);
                } else {
                    if let Some(req_id) = id {
                        ctx.send_error(
                            req_id,
                            &AsideError::internal(format!(
                                "Previous Aside session '{}' on profile '{}' could not be confirmed stopped; refusing concurrent turn.",
                                entry.aside_session_id, profile_key
                            )),
                        );
                    }
                    return;
                }
            }
        }
        Err(err) => {
            if let Some(req_id) = id {
                ctx.send_error(
                    req_id,
                    &AsideError::internal(format!("failed reading recovery journal: {err}")),
                );
            }
            return;
        }
    }

    let Some(mut snap) = snapshot_session(&ctx, &session_id).await else {
        if let Some(req_id) = id {
            ctx.send_error(
                req_id,
                &AsideError::invalid_selection("Session was deleted"),
            );
        }
        return;
    };

    let turn_result = if snap.transport == TransportMode::RemoteControl
        && let (Some(remote), Some(host_id)) = (&ctx.remote, snap.remote_host_id.clone())
    {
        match run_remote_turn(
            &ctx,
            remote,
            &host_id,
            &mut snap,
            &prompt,
            &profile_key,
            cancel_rx.clone(),
        )
        .await
        {
            Ok(ok) => Ok(ok),
            Err(err) if err.should_fallback_to_cli() && snap.aside_session_id.is_none() => {
                let _ = ctx.fallback_catalog_to_cli().await;
                snap.transport = TransportMode::CliFallback;
                snap.remote_host_id = None;
                let _ =
                    update_session_transport(&ctx, &session_id, TransportMode::CliFallback, None)
                        .await;
                run_cli_turn(&ctx, &mut snap, &prompt, &profile_key, cancel_rx).await
            }
            Err(err) => Err(err),
        }
    } else {
        run_cli_turn(&ctx, &mut snap, &prompt, &profile_key, cancel_rx).await
    };

    match turn_result {
        Ok((assistant_text, stop_reason)) => {
            if let Some(live) = ctx.sessions.lock().await.get_mut(&session_id) {
                // Without a session of its own (cancelled before it had one), the turn's options belong
                // to no session: the previous one still runs with the options it had.
                if let Some(ref sid) = snap.aside_session_id {
                    live.aside_session_id = Some(sid.clone());
                    // Over Remote Control an option changed meanwhile is applied already.
                    if snap.transport == TransportMode::CliFallback
                        || live.committed_selection.is_none()
                    {
                        live.committed_selection = Some(snap.selection.clone());
                    }
                }
                record_summary_turn(&mut live.recent_summary, &prompt.summary(), &assistant_text);
            }
            if let Err(err) = ctx.persist_session(&session_id).await {
                if let Some(req_id) = id {
                    ctx.send_error(req_id, &err);
                }
                return;
            }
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

async fn wait_cancel_flag(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn snapshot_session(ctx: &Arc<ServerContext>, session_id: &str) -> Option<TurnSnapshot> {
    let sessions = ctx.sessions.lock().await;
    let sess = sessions.get(session_id)?;
    Some(TurnSnapshot {
        acp_session_id: sess.acp_session_id.clone(),
        aside_session_id: sess.aside_session_id.clone(),
        cwd: sess.cwd.clone(),
        project_id: sess.project_id.clone(),
        working_dirs: sess.working_dirs.clone(),
        selection: sess.selection.clone(),
        committed_selection: sess.committed_selection.clone(),
        transport: sess.transport,
        remote_host_id: sess.remote_host_id.clone(),
        recent_summary: sess.recent_summary.clone(),
    })
}

async fn update_session_transport(
    ctx: &Arc<ServerContext>,
    session_id: &str,
    transport: TransportMode,
    remote_host_id: Option<String>,
) -> Result<(), AsideError> {
    {
        let mut sessions = ctx.sessions.lock().await;
        let Some(live) = sessions.get_mut(session_id) else {
            return Ok(());
        };
        live.transport = transport;
        live.remote_host_id = remote_host_id;
    }
    ctx.persist_session(session_id).await
}

async fn run_remote_turn(
    ctx: &Arc<ServerContext>,
    remote: &RemoteControlClient,
    host_id: &str,
    snap: &mut TurnSnapshot,
    prompt: &ExtractedPrompt,
    profile_key: &str,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(String, String), AsideError> {
    let aside_sid = if let Some(existing_id) = snap.aside_session_id.clone() {
        let updating = ctx.option_updates.lock().await;
        // The newest choice: one made after the snapshot may be with Aside already.
        if let Some(live) = ctx.sessions.lock().await.get(&snap.acp_session_id) {
            snap.selection.clone_from(&live.selection);
            snap.committed_selection
                .clone_from(&live.committed_selection);
        }
        if snap.committed_selection.as_ref() != Some(&snap.selection) {
            remote
                .update_session(
                    host_id,
                    &existing_id,
                    &snap.selection,
                    Some(&snap.working_dirs),
                )
                .await?;
            ctx.selection_applied(&snap.acp_session_id, &snap.selection, &updating)
                .await;
        }
        existing_id
    } else {
        let created = remote
            .create_session(
                host_id,
                snap.project_id.as_deref(),
                &snap.working_dirs,
                &snap.selection,
            )
            .await?;
        snap.aside_session_id = Some(created.clone());
        ctx.record_observed_aside_session_id(&snap.acp_session_id, &created, None)
            .await?;
        created
    };

    ctx.state
        .record_active_session(ActiveSessionJournalEntry {
            acp_session_id: snap.acp_session_id.clone(),
            aside_session_id: aside_sid.clone(),
            transport: TransportMode::RemoteControl.as_str().to_owned(),
            remote_host_id: Some(host_id.to_owned()),
            pid: std::process::id(),
            profile_key: profile_key.to_owned(),
            started_at_ms: now_epoch_ms(),
        })
        .map_err(|e| AsideError::internal(format!("failed writing active session journal: {e}")))?;

    let effective_prompt = if snap.committed_selection.is_none()
        && snap.project_id.is_none()
        && !snap.working_dirs.is_empty()
    {
        format!(
            "{}\n\n{}",
            format_workspace_context(&snap.cwd, &snap.working_dirs),
            prompt.text
        )
    } else {
        prompt.text.clone()
    };

    let (updates_tx, mut updates_rx) = mpsc::unbounded_channel::<Value>();
    let (susp_tx, mut susp_rx) = mpsc::unbounded_channel::<SuspensionRequest>();

    let update_ctx = Arc::clone(ctx);
    let sid_for_updates = snap.acp_session_id.clone();
    let updates_task = tokio::spawn(async move {
        while let Some(update) = updates_rx.recv().await {
            update_ctx.send_session_update(&sid_for_updates, update);
        }
    });

    let susp_ctx = Arc::clone(ctx);
    let mut susp_cancel = cancel_rx.clone();
    let susp_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = wait_cancel_flag(&mut susp_cancel) => break,
                maybe_req = susp_rx.recv() => {
                    let Some(req) = maybe_req else { break; };
                    let req_ctx = Arc::clone(&susp_ctx);
                    tokio::spawn(async move {
                        forward_suspension_request(&req_ctx, req).await;
                    });
                }
            }
        }
    });

    let res = remote
        .run_streaming_turn(RemoteTurnRequest {
            host_id,
            acp_session_id: &snap.acp_session_id,
            aside_session_id: &aside_sid,
            prompt: &effective_prompt,
            images: &prompt.images,
            cancel_rx,
            updates_tx,
            suspensions_tx: susp_tx,
        })
        .await;

    let _ = updates_task.await;
    susp_task.abort();
    let _ = susp_task.await;

    if res.is_ok() || remote.interrupt_session(host_id, &aside_sid).await.is_ok() {
        let _ = ctx.state.clear_active_session(&aside_sid);
    }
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
    snap: &mut TurnSnapshot,
    prompt: &ExtractedPrompt,
    profile_key: &str,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(String, String), AsideError> {
    // Holds the files lent to the CLI until the turn is over.
    let cli_prompt = prompt.for_cli(ctx.config.on_this_machine())?;
    let prompt_text = cli_prompt.text.as_str();
    let selection_changed = snap
        .committed_selection
        .as_ref()
        .is_some_and(|prev| prev != &snap.selection);

    let (resume_id, effective_prompt) = if selection_changed {
        snap.aside_session_id = None;
        let handoff = build_cli_handoff_prompt(
            &snap.cwd,
            &snap.working_dirs,
            &snap.recent_summary,
            prompt_text,
        );
        (None, handoff)
    } else if let Some(existing) = snap.aside_session_id.clone() {
        (Some(existing), prompt_text.to_owned())
    } else {
        let workspace_ctx = format_workspace_context(&snap.cwd, &snap.working_dirs);
        let with_cwd = if !workspace_ctx.is_empty() {
            format!("{workspace_ctx}\n\n{prompt_text}")
        } else {
            prompt_text.to_owned()
        };
        (None, with_cwd)
    };

    if let Some(ref existing) = resume_id {
        ctx.state
            .record_active_session(ActiveSessionJournalEntry {
                acp_session_id: snap.acp_session_id.clone(),
                aside_session_id: existing.clone(),
                transport: TransportMode::CliFallback.as_str().to_owned(),
                remote_host_id: None,
                pid: std::process::id(),
                profile_key: profile_key.to_owned(),
                started_at_ms: now_epoch_ms(),
            })
            .map_err(|e| {
                AsideError::internal(format!("failed writing active session journal: {e}"))
            })?;
    }

    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<CliStreamEvent>();
    let fwd_ctx = Arc::clone(ctx);
    let acp_sid = snap.acp_session_id.clone();
    let profile_owned = profile_key.to_owned();
    let created_with = resume_id.is_none().then(|| snap.selection.clone());
    let forward_created_with = created_with.clone();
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
                        remote_host_id: None,
                        pid: std::process::id(),
                        profile_key: profile_owned.clone(),
                        started_at_ms: now_epoch_ms(),
                    });
                let _ = fwd_ctx
                    .record_observed_aside_session_id(&acp_sid, sid, forward_created_with.as_ref())
                    .await;
            }
            if let Some(update) = cli_event_to_acp_update(&ev) {
                fwd_ctx.send_session_update(&acp_sid, update);
            }
        }
        recorded_sid
    });

    let (config, resumed) = (ctx.config.clone(), resume_id.clone());
    let artifacts =
        tokio::task::spawn_blocking(move || ArtifactWatch::start(&config, resumed.as_deref()))
            .await
            .ok()
            .flatten();
    let cwd_opt = (!snap.cwd.is_empty()).then_some(snap.cwd.as_str());
    let result = cli::run_streaming_turn(
        &ctx.config,
        CliTurnRequest {
            selection: &snap.selection,
            cwd: cwd_opt,
            resume_session_id: resume_id.as_deref(),
            prompt: &effective_prompt,
            cancel_rx,
            events_tx,
        },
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
        snap.aside_session_id = Some(sid.clone());
        let _ = ctx
            .record_observed_aside_session_id(&snap.acp_session_id, &sid, created_with.as_ref())
            .await;
        if result.as_ref().is_ok_and(|r| r.stop_confirmed) {
            let _ = ctx.state.clear_active_session(&sid);
        }
        if let Some(artifacts) = artifacts {
            let updates = tokio::task::spawn_blocking(move || artifacts.updates(&sid)).await;
            for update in updates.unwrap_or_default() {
                ctx.send_session_update(&snap.acp_session_id, update);
            }
        }
    }

    result.map(|r| (r.assistant_text, r.stop_reason))
}

fn format_workspace_context(cwd: &str, working_dirs: &[String]) -> String {
    let mut lines = Vec::new();
    if !cwd.is_empty() {
        lines.push(format!("[Workspace directory: {cwd}]"));
    }
    let extras: Vec<&str> = working_dirs
        .iter()
        .map(String::as_str)
        .filter(|d| !d.is_empty() && *d != cwd)
        .collect();
    if !extras.is_empty() {
        lines.push(format!(
            "[Additional workspace directories: {}]",
            extras.join(", ")
        ));
    }
    lines.join("\n")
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

fn record_summary_turn(summary: &mut Vec<String>, prompt: &str, answer: &str) {
    let p_snippet: String = prompt.chars().take(400).collect();
    let a_snippet: String = answer.chars().take(600).collect();
    summary.push(format!("User: {p_snippet}\nAssistant: {a_snippet}"));
    if summary.len() > 6 {
        let excess = summary.len() - 6;
        summary.drain(..excess);
    }
}

fn build_cli_handoff_prompt(
    cwd: &str,
    working_dirs: &[String],
    recent_summary: &[String],
    prompt: &str,
) -> String {
    let mut sections = Vec::new();
    let workspace_ctx = format_workspace_context(cwd, working_dirs);
    if !workspace_ctx.is_empty() {
        sections.push(workspace_ctx);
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
