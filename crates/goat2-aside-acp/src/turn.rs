//! Turn execution (Remote Control WS streaming + CLI fallback streaming + suspension bridging).

use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};

use crate::catalog::{SessionSelection, TransportMode};
use crate::cli::{self, CliStreamEvent, CliTurnRequest, ResultImages, cli_event_to_acp_update};
use crate::cli_batch::{DISPLAYED, is_image_note};
use crate::errors::AsideError;
use crate::expired_sign_ins;
use crate::local_media::{ArtifactWatch, is_unchanged};
use crate::media::tool_images;
use crate::prompt::ExtractedPrompt;
use crate::remote::{HostLocality, RemoteControlClient, RemoteTurnRequest, SuspensionRequest};
use crate::server::ServerContext;
use crate::state::{ActiveSessionJournalEntry, now_epoch_ms};
use crate::steer::{CANCELLED, END_TURN, SteerFeed, SteerIntake, TurnPrompts, raised};

/// Immutable snapshot of a session's inputs captured right before executing a turn.
struct TurnSnapshot {
    acp_session_id: String,
    aside_session_id: Option<String>,
    cwd: String,
    project_id: Option<String>,
    working_dirs: Vec<String>,
    committed_dirs: Option<Vec<String>>,
    selection: SessionSelection,
    committed_selection: Option<SessionSelection>,
    transport: TransportMode,
    remote_host_id: Option<String>,
    recent_summary: Vec<String>,
    profile_key: String,
}

/// Ends the turn when its task ends early, by a panic.
struct TurnGuard {
    ctx: Arc<ServerContext>,
    session_id: String,
    prompts: Arc<TurnPrompts>,
    done_tx: watch::Sender<bool>,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.prompts.close(false);
        let _ = self.done_tx.send(true);
        let ctx = Arc::clone(&self.ctx);
        let sid = self.session_id.clone();
        let prompts = Arc::clone(&self.prompts);
        tokio::spawn(async move { ctx.forget_turn(&sid, &prompts).await });
    }
}

/// Runs the turn of a prompt. A steer that Aside may have taken after the end runs again after it.
pub(crate) async fn handle_session_prompt(
    ctx: Arc<ServerContext>,
    session_id: String,
    params: Arc<Value>,
    prompts: Arc<TurnPrompts>,
    cancel_rx: watch::Receiver<bool>,
    done_tx: watch::Sender<bool>,
) {
    let _turn_guard = TurnGuard {
        ctx: Arc::clone(&ctx),
        session_id: session_id.clone(),
        prompts: Arc::clone(&prompts),
        done_tx,
    };
    let mut params = params;
    let result = loop {
        let result = run_prompt(&ctx, &session_id, params, &prompts, cancel_rx.clone()).await;
        let active = ctx.active_turns.lock().await;
        let cancelled = *cancel_rx.borrow();
        let completed = result.as_ref().is_ok_and(|stop| stop == END_TURN);
        if completed
            && !cancelled
            && let Some(next) = prompts.next_run()
        {
            params = next;
            continue;
        }
        // From here on, the client's next prompt is a turn of its own.
        prompts.close(cancelled);
        drop(active);
        if completed && !cancelled {
            let mut ended = cancel_rx.clone();
            // The client counts the size with this turn, so the answer waits for it, but not after a
            // stop or a new prompt.
            tokio::select! {
                biased;
                () = raised(&mut ended) => {}
                () = send_context_usage(&ctx, &session_id) => {}
            }
        }
        ctx.forget_turn(&session_id, &prompts).await;
        break result;
    };
    prompts.finish(result).await;
}

/// Tells the client how full the context of a local session is, when the CLI says so.
async fn send_context_usage(ctx: &ServerContext, session_id: &str) {
    let live = ctx.sessions.lock().await.get(session_id).cloned();
    if let Some(live) = live
        && live.transport == TransportMode::CliFallback
        && let Some(aside_session) = live.aside_session_id
        && let Some(usage) = crate::status::context_usage(ctx, &aside_session).await
    {
        ctx.send_session_update(session_id, usage);
    }
}

/// Runs one prompt in Aside and returns its stop reason.
async fn run_prompt(
    ctx: &Arc<ServerContext>,
    session_id: &str,
    params: Arc<Value>,
    prompts: &Arc<TurnPrompts>,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<String, AsideError> {
    let prompt = ExtractedPrompt::for_aside(&params, &ctx.config)?;
    // Its images are decoded now: the base64 text is not held for the whole turn.
    drop(params);

    if *cancel_rx.borrow() {
        return Ok(CANCELLED.to_owned());
    }
    // The command waits for Aside when it changes an option.
    let left = tokio::select! {
        () = raised(&mut cancel_rx) => return Ok(CANCELLED.to_owned()),
        left = crate::proactive::run_command(ctx, session_id, prompt) => left?,
    };
    let Some(prompt) = left else {
        return Ok(END_TURN.to_owned());
    };

    // One turn of a session at a time, in every bridge process. Racing against cancellation, so a
    // cancelled queued prompt never executes. A steer goes into the turn that holds the lock.
    let _session_lock = tokio::select! {
        () = raised(&mut cancel_rx) => return Ok(CANCELLED.to_owned()),
        res = ctx.state.lock_session(session_id) => res.map_err(|err| {
            AsideError::internal(format!("failed acquiring session lock: {err}"))
        })?,
    };
    if *cancel_rx.borrow() {
        return Ok(CANCELLED.to_owned());
    }

    // Fail-closed guard: what an earlier turn of this session left running is stopped first.
    let unresolved = ctx
        .state
        .list_unresolved_for_session(session_id)
        .map_err(|err| AsideError::internal(format!("failed reading recovery journal: {err}")))?;
    for entry in unresolved {
        if !ctx.stop_journal_entry(&entry).await {
            return Err(AsideError::internal(format!(
                "Previous Aside session '{}' could not be confirmed stopped; refusing concurrent turn.",
                entry.aside_session_id
            )));
        }
        let _ = ctx.state.clear_active_session(&entry.aside_session_id);
    }

    let mut snap = snapshot_session(ctx, session_id)
        .await
        .ok_or_else(|| AsideError::invalid_selection("Session was deleted"))?;

    // Read first: the account can change while the turn runs.
    let config = ctx.config_in_use().await;
    let turn_result = if snap.transport == TransportMode::RemoteControl
        && let (Some(remote), Some(host_id)) = (&ctx.remote, snap.remote_host_id.clone())
    {
        match run_remote_turn(
            ctx,
            remote,
            &host_id,
            &mut snap,
            &prompt,
            prompts,
            cancel_rx.clone(),
        )
        .await
        {
            Err(err) if err.should_fallback_to_cli() && snap.aside_session_id.is_none() => {
                let catalog = ctx.fallback_catalog_to_cli().await;
                snap.transport = TransportMode::CliFallback;
                snap.remote_host_id = None;
                let _ = update_session_transport(ctx, session_id, TransportMode::CliFallback, None)
                    .await;
                // Guard does not ask over the CLI, which the client has to say from now on.
                let live = ctx.sessions.lock().await.get(session_id).cloned();
                if let Some(live) = live {
                    ctx.send_session_update(
                        session_id,
                        json!({
                            "sessionUpdate": "config_option_update",
                            "configOptions": catalog.build_config_options(&live.selection, live.transport)
                        }),
                    );
                }
                run_cli_turn(ctx, &mut snap, &prompt, prompts, cancel_rx).await
            }
            result => result,
        }
    } else {
        run_cli_turn(ctx, &mut snap, &prompt, prompts, cancel_rx).await
    };
    let steers = prompts.take_said();
    // Remote Control lists the providers that work by itself.
    let turn_result = match snap.transport {
        TransportMode::CliFallback => {
            expired_sign_ins::after_turn(&ctx.state, &config, &snap.selection.model, turn_result)
        }
        TransportMode::RemoteControl => turn_result,
    };
    let (assistant_text, stop_reason) = turn_result?;

    if let Some(live) = ctx.sessions.lock().await.get_mut(session_id) {
        // Without a session of its own (cancelled before it had one), the turn's options belong
        // to no session: the previous one still runs with the options it had.
        if let Some(ref sid) = snap.aside_session_id {
            live.aside_session_id = Some(sid.clone());
            // Over Remote Control an option changed meanwhile is applied already.
            if snap.transport == TransportMode::CliFallback || live.committed_selection.is_none() {
                live.committed_selection = Some(snap.selection.clone());
            }
            // The CLI reads about new folders in the prompt, so it knows them once a turn ran.
            if snap.transport == TransportMode::CliFallback && stop_reason == END_TURN {
                live.committed_dirs = Some(snap.working_dirs.clone());
            }
        }
        let mut said = prompt.summary();
        for steer in steers {
            said.push_str("\n[Sent meanwhile] ");
            said.push_str(&steer);
        }
        // A later turn may be told this summary, and an old id must not come back with it.
        let answer = crate::turn_id::scrub(&assistant_text);
        record_summary_turn(&mut live.recent_summary, &said, &answer);
    }
    ctx.persist_session(session_id).await?;
    if snap.transport == TransportMode::CliFallback {
        crate::commands::catch_up(ctx, session_id);
    }
    Ok(stop_reason)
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
        committed_dirs: sess.committed_dirs.clone(),
        selection: sess.selection.clone(),
        committed_selection: sess.committed_selection.clone(),
        transport: sess.transport,
        remote_host_id: sess.remote_host_id.clone(),
        recent_summary: sess.recent_summary.clone(),
        profile_key: ctx.config.profile_key(),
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

/// Sends the Aside session the options and folders it does not have yet.
async fn apply_options(
    ctx: &Arc<ServerContext>,
    remote: &RemoteControlClient,
    host_id: &str,
    aside_session_id: &str,
    snap: &mut TurnSnapshot,
) -> Result<(), AsideError> {
    let Some(updates) = ctx.option_updates(&snap.acp_session_id).await else {
        return Err(AsideError::invalid_selection("Session was deleted"));
    };
    let updating = updates.lock().await;
    // The newest choice: one made after the snapshot may be with Aside already.
    let mut unconfirmed = false;
    if let Some(live) = ctx.sessions.lock().await.get(&snap.acp_session_id) {
        unconfirmed = live.options_unconfirmed;
        snap.selection.clone_from(&live.selection);
        snap.committed_selection
            .clone_from(&live.committed_selection);
        snap.working_dirs.clone_from(&live.working_dirs);
        snap.committed_dirs.clone_from(&live.committed_dirs);
    }
    let (selection, dirs) = (&snap.selection, &snap.working_dirs);
    if unconfirmed
        || snap.committed_selection.as_ref() != Some(selection)
        || snap.committed_dirs.as_ref() != Some(dirs)
    {
        let aside = (remote, host_id, aside_session_id);
        ctx.update_options(aside, &snap.acp_session_id, selection, dirs, &updating)
            .await?;
    }
    Ok(())
}

async fn run_remote_turn(
    ctx: &Arc<ServerContext>,
    remote: &RemoteControlClient,
    host_id: &str,
    snap: &mut TurnSnapshot,
    prompt: &ExtractedPrompt,
    prompts: &Arc<TurnPrompts>,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<(String, String), AsideError> {
    let aside_sid = if let Some(existing_id) = snap.aside_session_id.clone() {
        let applied = tokio::select! {
            () = raised(&mut cancel_rx) => None,
            applied = apply_options(ctx, remote, host_id, &existing_id, snap) => Some(applied),
        };
        let Some(applied) = applied else {
            // Aside may not have the options of this turn, so they are not recorded as the session's.
            snap.aside_session_id = None;
            return Ok((String::new(), CANCELLED.to_owned()));
        };
        applied?;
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
        let dirs = Some(snap.working_dirs.as_slice());
        ctx.record_observed_aside_session_id(&snap.acp_session_id, &created, None, dirs)
            .await?;
        created
    };

    // Before the journal: without a connection nothing was sent, so nothing is left to stop.
    let Some(socket) = remote
        .open_session_socket(host_id, &aside_sid, &mut cancel_rx)
        .await?
    else {
        return Ok((String::new(), CANCELLED.to_owned()));
    };

    ctx.state
        .record_active_session(ActiveSessionJournalEntry {
            acp_session_id: snap.acp_session_id.clone(),
            aside_session_id: aside_sid.clone(),
            transport: TransportMode::RemoteControl.as_str().to_owned(),
            remote_host_id: Some(host_id.to_owned()),
            pid: std::process::id(),
            profile_key: snap.profile_key.clone(),
            started_at_ms: now_epoch_ms(),
        })
        .map_err(|e| AsideError::internal(format!("failed writing active session journal: {e}")))?;

    let locality = tokio::select! {
        () = raised(&mut cancel_rx) => return Ok((String::new(), CANCELLED.to_owned())),
        locality = remote.host_locality(host_id) => locality,
    };
    let confirmed_local = locality.is_confirmed_local();
    maybe_emit_generic_machine_name_notice(ctx, &snap.acp_session_id, prompt, locality, remote);
    let effective_prompt = if snap.committed_selection.is_none()
        && snap.project_id.is_none()
        && !snap.working_dirs.is_empty()
    {
        format!(
            "{}\n\n{}",
            format_workspace_context(&snap.cwd, &snap.working_dirs),
            prompt.for_remote(confirmed_local)
        )
    } else {
        prompt.for_remote(confirmed_local)
    };

    // Only Aside itself knows the windows of its models. The CLI's catalog has built-in numbers.
    let (_, catalog) = ctx.resolve_catalog(false).await;
    let context_window = catalog
        .find_model(&snap.selection.model)
        .filter(|_| catalog.transport_mode == TransportMode::RemoteControl)
        .and_then(|model| model.context_window_tokens);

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
                () = raised(&mut susp_cancel) => break,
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

    let (ready_tx, ready) = mpsc::channel(1);
    let (over_tx, over) = watch::channel(false);
    let feed = SteerFeed {
        ctx,
        session_id: &snap.acp_session_id,
        transport: TransportMode::RemoteControl,
        prompts,
        ready: ready_tx,
        reachable: watch::channel(true).1,
        over,
        cancel: cancel_rx.clone(),
    };
    let turn = async {
        let res = remote
            .run_streaming_turn(
                RemoteTurnRequest {
                    host_id,
                    acp_session_id: &snap.acp_session_id,
                    aside_session_id: &aside_sid,
                    prompt: &effective_prompt,
                    images: &prompt.images,
                    context_window,
                    cancel_rx,
                    updates_tx,
                    suspensions_tx: susp_tx,
                    steers: SteerIntake {
                        ready,
                        prompts: Arc::clone(prompts),
                    },
                    confirmed_local,
                },
                socket,
            )
            .await;
        let _ = over_tx.send(true);
        res
    };
    let (res, ()) = tokio::join!(turn, feed.run());

    let _ = updates_task.await;
    susp_task.abort();
    let _ = susp_task.await;

    let settled = res.is_ok() && !prompts.is_unconfirmed();
    if settled || remote.interrupt_session(host_id, &aside_sid).await.is_ok() {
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
    prompts: &Arc<TurnPrompts>,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(String, String), AsideError> {
    // Holds the files lent to the CLI until the turn is over.
    let cli_prompt = prompt.for_cli(ctx.config.on_this_machine())?;
    let prompt_text = cli_prompt.text.as_str();
    let selection_changed = snap
        .committed_selection
        .as_ref()
        .is_some_and(|prev| prev != &snap.selection);

    // Without a session, a new one is told what was said before.
    let (resume_id, effective_prompt) = if selection_changed || snap.aside_session_id.is_none() {
        snap.aside_session_id = None;
        let handoff = build_cli_handoff_prompt(
            &snap.cwd,
            &snap.working_dirs,
            &snap.recent_summary,
            prompt_text,
        );
        (None, handoff)
    } else {
        let resume_id = snap.aside_session_id.clone();
        // A resumed session knows its folders, unless some were added since.
        let told = resume_id.is_some() && snap.committed_dirs.as_ref() == Some(&snap.working_dirs);
        let workspace_ctx = format_workspace_context(&snap.cwd, &snap.working_dirs);
        let with_cwd = if !told && !workspace_ctx.is_empty() {
            format!("{workspace_ctx}\n\n{prompt_text}")
        } else {
            prompt_text.to_owned()
        };
        (resume_id, with_cwd)
    };

    if let Some(ref existing) = resume_id {
        ctx.state
            .record_active_session(ActiveSessionJournalEntry {
                acp_session_id: snap.acp_session_id.clone(),
                aside_session_id: existing.clone(),
                transport: TransportMode::CliFallback.as_str().to_owned(),
                remote_host_id: None,
                pid: std::process::id(),
                profile_key: snap.profile_key.clone(),
                started_at_ms: now_epoch_ms(),
            })
            .map_err(|e| {
                AsideError::internal(format!("failed writing active session journal: {e}"))
            })?;
    }

    let (config, resumed) = (ctx.config.clone(), resume_id.clone());
    let artifacts =
        tokio::task::spawn_blocking(move || ArtifactWatch::start(&config, resumed.as_deref()))
            .await
            .ok()
            .flatten()
            .map(Arc::new);
    let shown = artifacts.clone();
    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<CliStreamEvent>();
    let fwd_ctx = Arc::clone(ctx);
    let acp_sid = snap.acp_session_id.clone();
    let profile_owned = snap.profile_key.clone();
    let created_with = resume_id.is_none().then(|| snap.selection.clone());
    let forward_created_with = created_with.clone();
    let told_dirs = created_with.as_ref().map(|_| snap.working_dirs.clone());
    let forward_told_dirs = told_dirs.clone();
    let (reached, reachable) = watch::channel(false);
    let notice = Arc::<tokio::sync::Mutex<Option<Value>>>::default();
    let forward_notice = Arc::clone(&notice);
    let forward_task = tokio::spawn(async move {
        let mut recorded_sid: Option<String> = None;
        let mut has_begun = false;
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
                    .record_observed_aside_session_id(
                        &acp_sid,
                        sid,
                        forward_created_with.as_ref(),
                        forward_told_dirs.as_deref(),
                    )
                    .await;
                reached.send_replace(true);
            }
            if let Some(mut update) = cli_event_to_acp_update(&ev) {
                if !std::mem::replace(&mut has_begun, true) {
                    crate::goat_tools::tell(&fwd_ctx, &acp_sid, &forward_notice).await;
                }
                if let CliStreamEvent::ToolResult { images, .. } = ev
                    && fwd_ctx.config.on_this_machine()
                {
                    let session = recorded_sid.clone().zip(shown.clone());
                    update = with_images(update, images, session).await;
                }
                fwd_ctx.send_session_update(&acp_sid, update);
            }
        }
        (recorded_sid, has_begun)
    });

    let cwd_opt = (!snap.cwd.is_empty()).then_some(snap.cwd.as_str());
    let (ready_tx, ready) = mpsc::channel(1);
    let (over_tx, over) = watch::channel(false);
    let mut told = over.clone();
    let feed = SteerFeed {
        ctx,
        session_id: &snap.acp_session_id,
        transport: TransportMode::CliFallback,
        prompts,
        ready: ready_tx,
        reachable,
        over,
        cancel: cancel_rx.clone(),
    };
    let turn = async {
        let result = cli::run_streaming_turn(
            &ctx.config,
            CliTurnRequest {
                selection: &snap.selection,
                cwd: cwd_opt,
                resume_session_id: resume_id.as_deref(),
                prompt: &effective_prompt,
                cancel_rx,
                events_tx,
                steers: SteerIntake {
                    ready,
                    prompts: Arc::clone(prompts),
                },
            },
        )
        .await;
        let _ = over_tx.send(true);
        result
    };
    // What a look finds after the first text is dropped, and the next turn looks again.
    let look = async {
        tokio::select! {
            () = raised(&mut told) => {}
            found = crate::goat_tools::look(ctx, &snap.acp_session_id) => *notice.lock().await = found,
        }
    };
    let (result, (), ()) = tokio::join!(turn, feed.run(), look);

    let (observed_sid, has_begun) = forward_task.await.unwrap_or_default();
    // Some CLIs name the session before they look for it. A turn that has begun may have done some work.
    if let (Some(gone), Err(error)) = (&resume_id, &result)
        && !has_begun
        && observed_sid.as_ref().is_none_or(|sid| sid == gone)
        && error.to_string() == "Session not found"
    {
        if let Some(live) = ctx.sessions.lock().await.get_mut(&snap.acp_session_id) {
            live.aside_session_id = None;
        }
        let _ = ctx.state.clear_active_session(gone);
        ctx.persist_session(&snap.acp_session_id).await?;
        return Err(AsideError::internal(
            "The Aside session of this thread no longer exists. Send the message again to go on in a new one, which is told what was said before.",
        ));
    }
    let final_sid = result
        .as_ref()
        .ok()
        .and_then(|r| r.aside_session_id.clone())
        .or(observed_sid)
        .or(resume_id);
    if let Some(sid) = final_sid {
        snap.aside_session_id = Some(sid.clone());
        let _ = ctx
            .record_observed_aside_session_id(
                &snap.acp_session_id,
                &sid,
                created_with.as_ref(),
                told_dirs.as_deref(),
            )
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

/// Adds the images a result speaks of. A file that was read is named to GOAT as a read image, which shows it
/// under its own rules for files of the workspace.
async fn with_images(
    mut update: Value,
    images: ResultImages,
    session: Option<(String, Arc<ArtifactWatch>)>,
) -> Value {
    let found = tokio::task::spawn_blocking(move || match (images, session) {
        (ResultImages::Read(path, started), _) => (Vec::new(), is_unchanged(&path, started)),
        (ResultImages::Displayed(paths), Some((sid, watch))) => {
            (watch.displayed(&sid, paths), false)
        }
        _ => (Vec::new(), false),
    });
    let (displayed, was_read) = found.await.unwrap_or_default();
    let (paths, images): (Vec<_>, Vec<_>) = displayed.into_iter().unzip();
    if let Some(content) = update["content"].as_array_mut()
        && !images.is_empty()
    {
        let text = &mut content[0]["content"]["text"];
        *text = json!(without_shown(text.as_str().unwrap_or_default(), &paths));
        content.extend(tool_images(&images));
    }
    if was_read {
        update["kind"] = json!("read");
    }
    update
}

/// The text of a result beside the images it speaks of: only their file names are left.
fn without_shown(text: &str, paths: &[String]) -> String {
    let (mut kept, mut notes) = (Vec::new(), 0);
    for line in text.lines() {
        let path = line.strip_prefix(DISPLAYED).and_then(|rest| {
            let shown = |path: &&String| rest.starts_with(&format!("{path} ["));
            paths.iter().find(shown)
        });
        if let Some(path) = path {
            notes += 1;
            kept.push(path.rsplit('/').next().unwrap_or_default());
        } else if notes > 0 && is_image_note(line) {
            notes -= 1;
        } else {
            kept.push(line);
        }
    }
    kept.join("\n")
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
            "[Continuing conversation in a new session]\n{}",
            recent_summary.join("\n---\n")
        ));
    }
    sections.push(prompt.to_owned());
    sections.join("\n\n")
}

fn generic_machine_name_notice_update() -> Value {
    json!({
        "sessionUpdate": "notice",
        "severity": "warning",
        "title": "Aside Remote Control omitted goatTurn for this machine",
        "description": "This computer uses a generic default name, so goatTurn was omitted to avoid routing GOAT tool context to another machine. Give this computer a unique name in System Settings (macOS: General -> About -> Name), then start a new thread or restart GOAT so Aside Remote Control can confirm it is local."
    })
}

fn maybe_emit_generic_machine_name_notice(
    ctx: &ServerContext,
    session_id: &str,
    prompt: &ExtractedPrompt,
    locality: HostLocality,
    remote: &RemoteControlClient,
) {
    if prompt.has_goat_turn()
        && locality.is_generic_machine_name()
        && remote.claim_generic_machine_name_notice()
    {
        ctx.send_session_update(session_id, generic_machine_name_notice_update());
        eprintln!(
            "aside-acp: {}",
            json!({
                "level": "warn",
                "event": "remote_goat_turn_omitted",
                "reason": "generic_machine_name",
                "action": "Set a unique computer name in System Settings, then start a new thread or restart GOAT."
            })
        );
    }
}

#[cfg(test)]
mod tests {
    use goat2_engine_api::goat_turn::{GOAT_TURN_PREFIX, new_goat_turn};

    use super::*;
    use crate::config::AsideAcpConfig;

    #[test]
    fn generic_machine_name_notice_emits_once_and_never_leaks_goat_turn() {
        let mut cfg = AsideAcpConfig::from_env();
        cfg.api_token = Some("tok-test".into());
        let remote = RemoteControlClient::from_config(&cfg).expect("remote");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ctx = ServerContext::new(cfg.clone(), tx);
        let plain = ExtractedPrompt::for_aside(&json!({ "text": "hi" }), &cfg).expect("plain");
        let turn = ExtractedPrompt::for_aside(
            &json!({ "_meta": { "goatTurn": new_goat_turn() }, "text": "hi" }),
            &cfg,
        )
        .expect("turn");
        let emit = |p, loc| maybe_emit_generic_machine_name_notice(&ctx, "s1", p, loc, &remote);
        emit(&plain, HostLocality::OmittedGenericMachineName);
        emit(&turn, HostLocality::Unconfirmed);
        assert!(rx.try_recv().is_err());
        emit(&turn, HostLocality::OmittedGenericMachineName);
        let msg = rx.try_recv().expect("one-time notice");
        let raw = msg.to_string();
        assert_eq!(msg["params"]["update"]["sessionUpdate"], "notice");
        assert_eq!(msg["params"]["update"]["severity"], "warning");
        assert!(raw.contains("System Settings") && !raw.contains(GOAT_TURN_PREFIX));
        emit(&turn, HostLocality::OmittedGenericMachineName);
        assert!(rx.try_recv().is_err());
    }
}
