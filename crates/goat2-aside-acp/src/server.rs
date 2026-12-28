//! Bidirectional ACP JSON-RPC 2.0 stdio server for `aside-acp`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, MutexGuard, OnceCell, mpsc, oneshot, watch};

use crate::catalog::{
    AsideCatalog, EFFORT_ULTRABROWSE, MODE_FULL_ACCESS, MODE_GUARD, SessionSelection, TransportMode,
};
use crate::cli;
use crate::commands::{self, AsideSkill};
use crate::config::{AsideAcpConfig, load_user_models_file};
use crate::errors::{AsideDiagnostic, AsideError, ERR_INVALID_PARAMS};
use crate::local_models::load_local_models;
use crate::remote::RemoteControlClient;
use crate::state::{ActiveSessionJournalEntry, StateStore, StoredSessionRecord};
use crate::steer::TurnPrompts;
use crate::turn::handle_session_prompt;
use crate::usage::AsideUsageSummary;

const AGENT_NAME: &str = "aside-acp";
const AGENT_TITLE: &str = "Aside";
const AGENT_VERSION: &str = "0.1.0";

#[derive(Debug, Clone)]
pub(crate) struct LiveSession {
    pub(crate) acp_session_id: String,
    pub(crate) aside_session_id: Option<String>,
    pub(crate) cwd: String,
    pub(crate) project_id: Option<String>,
    pub(crate) working_dirs: Vec<String>,
    pub(crate) selection: SessionSelection,
    pub(crate) committed_selection: Option<SessionSelection>,
    /// The effort the session had when Ultrabrowse was switched on.
    pub(crate) effort_before_proactive: Option<String>,
    pub(crate) transport: TransportMode,
    pub(crate) remote_host_id: Option<String>,
    pub(crate) recent_summary: Vec<String>,
}

impl LiveSession {
    pub(crate) fn set_effort(&mut self, effort: &str) {
        let before = std::mem::replace(&mut self.selection.effort, effort.to_owned());
        if effort == EFFORT_ULTRABROWSE && before != EFFORT_ULTRABROWSE {
            self.effort_before_proactive = Some(before);
        }
    }
}

pub(crate) struct ActiveTurnHandle {
    pub(crate) cancel_tx: watch::Sender<bool>,
    pub(crate) done_rx: watch::Receiver<bool>,
    pub(crate) prompts: Arc<TurnPrompts>,
}

pub(crate) struct ServerContext {
    pub(crate) config: AsideAcpConfig,
    pub(crate) state: StateStore,
    pub(crate) remote: Option<RemoteControlClient>,
    pub(crate) catalog: Mutex<Option<(Option<String>, AsideCatalog)>>,
    pub(crate) skills: Arc<OnceCell<Vec<AsideSkill>>>,
    /// One option update of a running Aside session at a time, so the last one sent is the last applied.
    pub(crate) option_updates: Mutex<()>,
    pub(crate) sessions: Mutex<HashMap<String, LiveSession>>,
    pub(crate) active_turns: Mutex<HashMap<String, ActiveTurnHandle>>,
    pub(crate) deleting_sessions: Mutex<HashSet<String>>,
    pub(crate) pending_client_requests: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    pub(crate) next_outbound_id: AtomicU64,
    pub(crate) writer_tx: mpsc::UnboundedSender<Value>,
}

impl ServerContext {
    pub(crate) fn new(config: AsideAcpConfig, writer_tx: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            remote: RemoteControlClient::from_config(&config),
            state: StateStore::new(config.state_dir.clone()),
            config,
            catalog: Mutex::new(None),
            skills: Arc::default(),
            option_updates: Mutex::new(()),
            sessions: Mutex::new(HashMap::new()),
            active_turns: Mutex::new(HashMap::new()),
            deleting_sessions: Mutex::new(HashSet::new()),
            pending_client_requests: Mutex::new(HashMap::new()),
            next_outbound_id: AtomicU64::new(1),
            writer_tx,
        }
    }

    pub(crate) fn send_message(&self, msg: Value) {
        let _ = self.writer_tx.send(msg);
    }

    pub(crate) fn send_response(&self, id: Value, result: Value) {
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }));
    }

    pub(crate) fn send_error(&self, id: Value, err: &AsideError) {
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": err.to_rpc_error()
        }));
    }

    pub(crate) fn send_session_update(&self, session_id: &str, update: Value) {
        self.send_message(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": update
            }
        }));
    }

    pub(crate) async fn send_client_request(&self, method: &str, params: Value) -> Option<Value> {
        let id_num = self.next_outbound_id.fetch_add(1, Ordering::Relaxed);
        let id_key = format!("aside-req-{id_num}");
        let (tx, rx) = oneshot::channel();
        self.pending_client_requests
            .lock()
            .await
            .insert(id_key.clone(), tx);
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id_key,
            "method": method,
            "params": params
        }));
        tokio::time::timeout(std::time::Duration::from_secs(300), rx)
            .await
            .ok()
            .and_then(Result::ok)
    }

    pub(crate) async fn resolve_catalog(
        &self,
        force_refresh: bool,
    ) -> (Option<String>, AsideCatalog) {
        let cached = self.catalog.lock().await.clone();
        if !force_refresh && let Some((host_id, mut catalog)) = cached {
            // The model files are cheap to read again, unlike the usage call that verified the account.
            if catalog.transport_mode == TransportMode::CliFallback {
                let remote_error = catalog.remote_error.take();
                catalog = self.local_catalog(catalog.usage, catalog.diagnostic);
                catalog.remote_error = remote_error;
                *self.catalog.lock().await = Some((host_id.clone(), catalog.clone()));
            }
            return (host_id, catalog);
        }
        let resolved = if let Some(remote) = &self.remote {
            match remote.probe_catalog().await {
                Ok((host_id, catalog)) => (Some(host_id), catalog),
                Err(err) => {
                    let mut fallback = self.cli_catalog().await;
                    fallback.remote_error = Some(self.config.without_token(&err.to_string()));
                    (None, fallback)
                }
            }
        } else {
            (None, self.cli_catalog().await)
        };
        *self.catalog.lock().await = Some(resolved.clone());
        resolved
    }

    /// The catalog of the CLI transport, with the reason when the CLI gave no usage.
    async fn cli_catalog(&self) -> AsideCatalog {
        let (usage, diagnostic) = match cli::probe_usage(&self.config).await {
            Ok(usage) => (Some(usage), None),
            Err(error) => (None, Some(error.diagnostic())),
        };
        self.local_catalog(usage, diagnostic)
    }

    fn local_catalog(
        &self,
        usage: Option<AsideUsageSummary>,
        diagnostic: Option<AsideDiagnostic>,
    ) -> AsideCatalog {
        let user_file = load_user_models_file(&self.config.models_config_path);
        let local = load_local_models(&self.config);
        let mut catalog = AsideCatalog::fallback(usage, user_file.as_ref(), local);
        catalog.diagnostic = diagnostic;
        catalog
    }

    pub(crate) async fn fallback_catalog_to_cli(&self) -> AsideCatalog {
        let fallback = self.cli_catalog().await;
        *self.catalog.lock().await = Some((None, fallback.clone()));
        fallback
    }

    /// Writes a session's current state, if it still exists. The session lock is held until the file is
    /// written, so an older state never replaces a newer one.
    pub(crate) async fn persist_session(&self, acp_session_id: &str) -> Result<(), AsideError> {
        let sessions = self.sessions.lock().await;
        let Some(sess) = sessions.get(acp_session_id) else {
            return Ok(());
        };
        let record = StoredSessionRecord {
            acp_session_id: sess.acp_session_id.clone(),
            aside_session_id: sess.aside_session_id.clone(),
            cwd: sess.cwd.clone(),
            working_dirs: sess.working_dirs.clone(),
            project_id: sess.project_id.clone(),
            transport: sess.transport.as_str().to_owned(),
            remote_host_id: sess.remote_host_id.clone(),
            model: sess.selection.model.clone(),
            effort: sess.selection.effort.clone(),
            speed: sess.selection.speed.clone(),
            mode: sess.selection.mode.clone(),
            committed_selection: sess.committed_selection.clone(),
            effort_before_proactive: sess.effort_before_proactive.clone(),
            recent_summary: sess.recent_summary.clone(),
        };
        self.state
            .upsert_session(&record)
            .map_err(|e| AsideError::internal(format!("failed persisting session state: {e}")))
    }

    /// Record a newly observed Aside session ID immediately in memory (if not deleted) and on disk.
    /// `created_with` is the selection a new CLI session was started with: it stays bound to that session
    /// even when its first turn fails.
    pub(crate) async fn record_observed_aside_session_id(
        &self,
        acp_session_id: &str,
        aside_session_id: &str,
        created_with: Option<&SessionSelection>,
    ) -> Result<(), AsideError> {
        {
            let mut sessions = self.sessions.lock().await;
            let Some(sess) = sessions.get_mut(acp_session_id) else {
                return Ok(());
            };
            let bound = created_with.is_none() || sess.committed_selection.as_ref() == created_with;
            if bound && sess.aside_session_id.as_deref() == Some(aside_session_id) {
                return Ok(());
            }
            if let Some(selection) = created_with {
                sess.committed_selection = Some(selection.clone());
            }
            sess.aside_session_id = Some(aside_session_id.to_owned());
        }
        self.persist_session(acp_session_id).await
    }

    /// Applies the session's options to its running Aside session over Remote Control. A refused change
    /// goes out again with the next turn.
    pub(crate) async fn push_selection(&self, session_id: &str) {
        let updating = self.option_updates.lock().await;
        // Read under the lock: a newer choice may have come in while this one waited.
        let session = self.sessions.lock().await.get(session_id).cloned();
        if let Some(session) = session
            && session.transport == TransportMode::RemoteControl
            && let (Some(remote), Some(host_id), Some(aside_sid)) = (
                &self.remote,
                session.remote_host_id.as_deref(),
                session.aside_session_id.as_deref(),
            )
        {
            let (selection, dirs) = (&session.selection, &session.working_dirs);
            let sent = remote.update_session(host_id, aside_sid, selection, Some(dirs));
            if sent.await.is_ok() {
                self.selection_applied(session_id, selection, &updating)
                    .await;
                let _ = self.persist_session(session_id).await;
            }
        }
    }

    /// Aside took these options: the next turn compares with them, not with what the last turn ran on.
    pub(crate) async fn selection_applied(
        &self,
        session_id: &str,
        selection: &SessionSelection,
        _updating: &MutexGuard<'_, ()>,
    ) {
        if let Some(live) = self.sessions.lock().await.get_mut(session_id)
            && let Some(committed) = live.committed_selection.as_mut()
        {
            committed.clone_from(selection);
        }
    }

    pub(crate) async fn stop_journal_entry(&self, entry: &ActiveSessionJournalEntry) -> bool {
        if entry.transport == TransportMode::RemoteControl.as_str() {
            if let Some(remote) = &self.remote {
                let host = match entry.remote_host_id.clone() {
                    Some(h) => Ok(h),
                    None => remote.discover_host_id().await,
                };
                match host {
                    Ok(hid) => remote
                        .interrupt_session(&hid, &entry.aside_session_id)
                        .await
                        .is_ok(),
                    Err(_) => false,
                }
            } else {
                false
            }
        } else {
            cli::stop_session(&self.config, &entry.aside_session_id)
                .await
                .is_ok()
        }
    }

    /// Stops the runs that dead bridge processes left behind. An entry goes only after its stop
    /// succeeded, so a failure is tried again.
    pub(crate) async fn sweep_orphaned_sessions(&self) {
        let orphans = || self.state.list_orphaned_active_sessions();
        for entry in orphans().unwrap_or_default() {
            // A held lock means that a live process runs a turn of that session.
            let Ok(Some(_lock)) = self.state.try_lock_session(&entry.acp_session_id) else {
                continue;
            };
            // It may have run and ended before the lock was free.
            let left = orphans().is_ok_and(|orphans| orphans.contains(&entry));
            if left && self.stop_journal_entry(&entry).await {
                let _ = self.state.clear_active_session(&entry.aside_session_id);
            }
        }
    }
}

/// Run the ACP server over `reader` and `writer` until EOF.
pub async fn run_server<R, W>(
    config: AsideAcpConfig,
    reader: R,
    mut writer: W,
) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Value>();
    let writer_task = tokio::spawn(async move {
        while let Some(msg) = writer_rx.recv().await {
            if let Ok(mut line) = serde_json::to_string(&msg) {
                line.push('\n');
                if writer.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
        }
    });

    let ctx = Arc::new(ServerContext::new(config, writer_tx));

    // Recover orphaned sessions BEFORE accepting turns so new prompts never race orphan cleanup.
    ctx.sweep_orphaned_sessions().await;

    let mut lines = reader.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if msg.get("method").is_none()
            && let Some(id_val) = msg.get("id")
        {
            let key = id_val
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| id_val.to_string());
            if let Some(tx) = ctx.pending_client_requests.lock().await.remove(&key) {
                let _ = tx.send(msg);
            }
            continue;
        }

        let Some(method) = msg.get("method").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        match method.as_str() {
            "session/prompt" => {
                admit_and_spawn_prompt(&ctx, id, params).await;
            }
            "session/cancel" => {
                handle_session_cancel(&ctx, id, params).await;
            }
            "$/cancel_request" => cancel_request(&ctx, &params).await,
            "session/delete" => {
                // Mark deleting synchronously to block new prompts, then run async teardown so
                // the stdin loop stays responsive for pending cancel/permission frames.
                admit_and_spawn_delete(&ctx, id, params).await;
            }
            _ => {
                handle_control_message(&ctx, &method, id, params).await;
            }
        }
    }

    drop(ctx);
    let _ = writer_task.await;
    Ok(())
}

/// Convenience entry point binding to process stdin/stdout.
pub async fn run_stdio_server(config: AsideAcpConfig) -> std::io::Result<()> {
    let reader = BufReader::new(tokio::io::stdin());
    let writer = tokio::io::stdout();
    run_server(config, reader, writer).await
}

/// Register the active turn synchronously on the reader loop BEFORE spawning so an immediate
/// `session/cancel` or `session/delete` always observes the turn handle without racing. A prompt for a
/// session whose turn runs goes into that turn.
async fn admit_and_spawn_prompt(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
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

    if ctx.deleting_sessions.lock().await.contains(&session_id) {
        if let Some(req_id) = id {
            ctx.send_error(
                req_id,
                &AsideError::invalid_selection("Session is being deleted"),
            );
        }
        return;
    }

    if !ctx.sessions.lock().await.contains_key(&session_id) {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Unknown sessionId"));
        }
        return;
    }

    let params = Arc::new(params);
    let (prompts, cancel_rx, done_tx) = {
        let mut active = ctx.active_turns.lock().await;
        if let Some(turn) = active.get(&session_id) {
            let ending = *turn.cancel_tx.borrow() || !turn.prompts.push(id.clone(), params);
            if ending && let Some(req_id) = id {
                ctx.send_error(
                    req_id,
                    &AsideError::invalid_selection(
                        "The running prompt of this session is ending; send this again after it.",
                    ),
                );
            }
            return;
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (done_tx, done_rx) = watch::channel(false);
        let prompts = TurnPrompts::new(id, ctx.writer_tx.clone());
        active.insert(
            session_id.clone(),
            ActiveTurnHandle {
                cancel_tx,
                done_rx,
                prompts: Arc::clone(&prompts),
            },
        );
        (prompts, cancel_rx, done_tx)
    };

    let task_ctx = Arc::clone(ctx);
    tokio::spawn(async move {
        handle_session_prompt(task_ctx, session_id, params, prompts, cancel_rx, done_tx).await;
    });
}

/// Takes back a steer that is not on its way to Aside yet. Any other request runs on: a turn ends with
/// `session/cancel`.
async fn cancel_request(ctx: &ServerContext, params: &Value) {
    if let Some(request) = params.get("requestId") {
        let active = ctx.active_turns.lock().await;
        let _ = active.values().any(|turn| turn.prompts.withdraw(request));
    }
}

async fn admit_and_spawn_delete(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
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
    ctx.deleting_sessions
        .lock()
        .await
        .insert(session_id.clone());
    let task_ctx = Arc::clone(ctx);
    tokio::spawn(async move {
        handle_session_delete(task_ctx, session_id, id).await;
    });
}

async fn handle_control_message(
    ctx: &Arc<ServerContext>,
    method: &str,
    id: Option<Value>,
    params: Value,
) {
    match method {
        "initialize" => {
            let requested_version = params
                .get("protocolVersion")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .min(1);
            // Advertise `sessionCapabilities.resume` (not `loadSession` transcript replay) because
            // Aside sessions resume natively without replaying full private transcript history.
            // Advertise `additionalDirectories` only when Remote Control (`workingDirs`) is active.
            let mut session_caps = serde_json::Map::new();
            session_caps.insert("resume".to_owned(), json!({}));
            session_caps.insert("delete".to_owned(), json!({}));
            if ctx.remote.is_some() {
                session_caps.insert("additionalDirectories".to_owned(), json!({}));
            }
            let result = json!({
                "protocolVersion": requested_version,
                "agentInfo": {
                    "name": AGENT_NAME,
                    "title": AGENT_TITLE,
                    "version": AGENT_VERSION
                },
                "agentCapabilities": {
                    "loadSession": false,
                    "promptCapabilities": {
                        "embeddedContext": true,
                        "image": true
                    },
                    "sessionCapabilities": session_caps,
                    // A prompt sent while one runs goes into the running turn.
                    "_meta": { "steerWithPrompt": true }
                },
                "authMethods": []
            });
            if let Some(req_id) = id {
                ctx.send_response(req_id, result);
            }
        }
        "authenticate" => {
            if let Some(req_id) = id {
                ctx.send_response(req_id, json!({}));
            }
        }
        "session/new" => handle_session_new(ctx, id, params).await,
        "session/resume" => handle_session_resume(ctx, id, params).await,
        "session/set_config_option" => handle_set_config_option(ctx, id, params).await,
        "session/set_mode" => handle_set_mode(ctx, id, params).await,
        _ => {
            if let Some(req_id) = id {
                ctx.send_message(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method not found: {method}")
                    }
                }));
            }
        }
    }
}

async fn handle_session_new(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
    let skills = commands::find_skills(ctx);
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let (host_id, catalog) = ctx.resolve_catalog(false).await;
    let selection = catalog.default_selection();
    let session_id = format!("acp_{}", uuid::Uuid::new_v4().simple());

    let (project_id, mut working_dirs) =
        if let (Some(remote), Some(hid)) = (&ctx.remote, host_id.as_deref()) {
            remote.resolve_cwd_binding(hid, &cwd).await
        } else if !cwd.is_empty() {
            (None, vec![cwd.clone()])
        } else {
            (None, Vec::new())
        };
    if let Some(extra) = params
        .get("additionalDirectories")
        .and_then(Value::as_array)
    {
        for dir in extra.iter().filter_map(Value::as_str).map(str::trim) {
            if !dir.is_empty() && !working_dirs.iter().any(|d| d == dir) {
                working_dirs.push(dir.to_owned());
            }
        }
    }

    let live = LiveSession {
        acp_session_id: session_id.clone(),
        aside_session_id: None,
        cwd,
        project_id,
        working_dirs,
        selection: selection.clone(),
        committed_selection: None,
        effort_before_proactive: None,
        transport: catalog.transport_mode,
        remote_host_id: host_id,
        recent_summary: Vec::new(),
    };
    ctx.sessions.lock().await.insert(session_id.clone(), live);
    if let Err(err) = ctx.persist_session(&session_id).await {
        ctx.sessions.lock().await.remove(&session_id);
        if let Some(req_id) = id {
            ctx.send_error(req_id, &err);
        }
        return;
    }

    let result = json!({
        "sessionId": session_id,
        "modes": AsideCatalog::build_modes(&selection),
        "configOptions": catalog.build_config_options(&selection)
    });
    if let Some(req_id) = id {
        ctx.send_response(req_id, result);
    }
    commands::advertise(ctx, session_id, skills);
}

async fn handle_session_resume(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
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
    let cwd_override = params
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let skills = commands::find_skills(ctx);
    let (_, catalog) = ctx.resolve_catalog(false).await;

    let restored: Result<LiveSession, AsideError> = {
        let mem = ctx.sessions.lock().await.get(&session_id).cloned();
        if let Some(sess) = mem {
            Ok(sess)
        } else if let Some(rec) = ctx.state.load_sessions().remove(&session_id) {
            // Preserve the session's bound transport and host; fail explicitly rather than
            // routing a remote session ID to local CLI or to a different remote host.
            let bound_transport = if rec.transport == TransportMode::RemoteControl.as_str() {
                TransportMode::RemoteControl
            } else {
                TransportMode::CliFallback
            };
            if bound_transport == TransportMode::RemoteControl {
                let Some(remote) = &ctx.remote else {
                    if let Some(req_id) = id {
                        ctx.send_error(
                            req_id,
                            &AsideError::offline(
                                "Session was created over Remote Control, but ASIDE_API_TOKEN is not configured.",
                            ),
                        );
                    }
                    return;
                };
                if let Some(ref bound_host) = rec.remote_host_id
                    && let Some(ref aside_sid) = rec.aside_session_id
                    && remote.get_session(bound_host, aside_sid).await.is_err()
                {
                    if let Some(req_id) = id {
                        ctx.send_error(
                            req_id,
                            &AsideError::offline(format!(
                                "Bound Aside Remote Control host '{bound_host}' or session '{aside_sid}' is unreachable."
                            )),
                        );
                    }
                    return;
                }
            }
            let mut sel = rec.selection();
            catalog.clamp_selection(&mut sel);
            // Records written before the field existed count as unchanged.
            let committed = rec
                .aside_session_id
                .as_ref()
                .map(|_| rec.committed_selection.clone().unwrap_or(sel.clone()));
            let cwd = cwd_override.clone().unwrap_or(rec.cwd);
            let mut working_dirs = rec.working_dirs;
            if !cwd.is_empty() && !working_dirs.iter().any(|d| d == &cwd) {
                working_dirs.insert(0, cwd.clone());
            }
            Ok(LiveSession {
                acp_session_id: rec.acp_session_id,
                aside_session_id: rec.aside_session_id,
                cwd,
                project_id: rec.project_id,
                working_dirs,
                selection: sel,
                committed_selection: committed,
                effort_before_proactive: rec.effort_before_proactive,
                transport: bound_transport,
                remote_host_id: rec.remote_host_id,
                recent_summary: rec.recent_summary,
            })
        } else {
            Err(AsideError::invalid_selection(format!(
                "Session not found: {session_id}"
            )))
        }
    };

    let sess = match restored {
        Ok(s) => s,
        Err(err) => {
            if let Some(req_id) = id {
                ctx.send_error(req_id, &err);
            }
            return;
        }
    };

    let selection = sess.selection.clone();
    // A turn may have changed a session that is already live.
    ctx.sessions
        .lock()
        .await
        .entry(session_id.clone())
        .or_insert(sess);
    if let Err(err) = ctx.persist_session(&session_id).await {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &err);
        }
        return;
    }

    let result = json!({
        "sessionId": session_id,
        "modes": AsideCatalog::build_modes(&selection),
        "configOptions": catalog.build_config_options(&selection)
    });
    if let Some(req_id) = id {
        ctx.send_response(req_id, result);
    }
    commands::advertise(ctx, session_id, skills);
}

async fn handle_set_config_option(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
    let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing sessionId"));
        }
        return;
    };
    let config_id = params
        .get("configId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let value_str = params
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();

    let (_, catalog) = ctx.resolve_catalog(false).await;
    let updated_sess = {
        let mut sessions = ctx.sessions.lock().await;
        let Some(sess) = sessions.get_mut(session_id) else {
            if let Some(req_id) = id {
                ctx.send_message(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": ERR_INVALID_PARAMS, "message": "Unknown sessionId" }
                }));
            }
            return;
        };
        match config_id {
            "model" if !value_str.is_empty() => sess.selection.model = value_str.to_owned(),
            "thought_level" | "effort" if !value_str.is_empty() => {
                sess.set_effort(value_str);
            }
            "serviceTier" | "speed" if !value_str.is_empty() => {
                sess.selection.speed = value_str.to_owned();
            }
            "mode" | "permission_mode"
                if value_str == MODE_GUARD || value_str == MODE_FULL_ACCESS =>
            {
                sess.selection.mode = value_str.to_owned();
            }
            "mode" | "permission_mode" => {
                if let Some(req_id) = id {
                    ctx.send_error(
                        req_id,
                        &AsideError::invalid_selection(format!("Invalid mode: {value_str}")),
                    );
                }
                return;
            }
            _ => {}
        }
        catalog.clamp_selection(&mut sess.selection);
        sess.clone()
    };

    if let Err(err) = ctx.persist_session(session_id).await {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &err);
        }
        return;
    }

    ctx.push_selection(session_id).await;

    let config_options = catalog.build_config_options(&updated_sess.selection);
    ctx.send_session_update(
        session_id,
        json!({
            "sessionUpdate": "config_option_update",
            "configOptions": config_options
        }),
    );
    if let Some(req_id) = id {
        ctx.send_response(req_id, json!({ "configOptions": config_options }));
    }
}

async fn handle_set_mode(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
    let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing sessionId"));
        }
        return;
    };
    let Some(mode_id) = params.get("modeId").and_then(Value::as_str) else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing modeId"));
        }
        return;
    };
    let normalized = match mode_id {
        MODE_GUARD | "ask" => MODE_GUARD,
        MODE_FULL_ACCESS => MODE_FULL_ACCESS,
        other => {
            if let Some(req_id) = id {
                ctx.send_error(
                    req_id,
                    &AsideError::invalid_selection(format!("Unsupported modeId: {other}")),
                );
            }
            return;
        }
    };
    {
        let mut sessions = ctx.sessions.lock().await;
        let Some(sess) = sessions.get_mut(session_id) else {
            if let Some(req_id) = id {
                ctx.send_error(req_id, &AsideError::invalid_selection("Unknown sessionId"));
            }
            return;
        };
        sess.selection.mode = normalized.to_owned();
    }
    if let Err(err) = ctx.persist_session(session_id).await {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &err);
        }
        return;
    }
    ctx.send_session_update(
        session_id,
        json!({
            "sessionUpdate": "current_mode_update",
            "currentModeId": normalized
        }),
    );
    if let Some(req_id) = id {
        ctx.send_response(req_id, json!({}));
    }
}

async fn handle_session_cancel(ctx: &Arc<ServerContext>, id: Option<Value>, params: Value) {
    if let Some(session_id) = params.get("sessionId").and_then(Value::as_str)
        && let Some(active) = ctx.active_turns.lock().await.get(session_id)
    {
        let _ = active.cancel_tx.send(true);
    }
    if let Some(req_id) = id {
        ctx.send_response(req_id, json!({}));
    }
}

async fn handle_session_delete(ctx: Arc<ServerContext>, session_id: String, id: Option<Value>) {
    // Cancel any active turn on this session and wait on its durable watch channel (fail closed on timeout).
    let maybe_done_rx = {
        let active = ctx.active_turns.lock().await;
        active.get(&session_id).map(|handle| {
            let _ = handle.cancel_tx.send(true);
            handle.done_rx.clone()
        })
    };
    if let Some(mut done_rx) = maybe_done_rx {
        let settled = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            done_rx.wait_for(|&done| done),
        )
        .await
        .is_ok();
        if !settled {
            ctx.deleting_sessions.lock().await.remove(&session_id);
            if let Some(req_id) = id {
                ctx.send_error(
                    req_id,
                    &AsideError::internal(
                        "Timed out waiting for active Aside turn to finish before deleting session.",
                    ),
                );
            }
            return;
        }
    }

    let removed = ctx.sessions.lock().await.remove(&session_id);
    let stored = ctx.state.load_sessions().remove(&session_id);
    let aside_sid = removed
        .as_ref()
        .and_then(|s| s.aside_session_id.clone())
        .or_else(|| stored.as_ref().and_then(|r| r.aside_session_id.clone()));
    let remote_transport = match (&removed, &stored) {
        (Some(live), _) => live.transport == TransportMode::RemoteControl,
        (None, Some(record)) => record.transport == TransportMode::RemoteControl.as_str(),
        (None, None) => false,
    };
    let remote_host_id = removed
        .as_ref()
        .and_then(|s| s.remote_host_id.clone())
        .or_else(|| stored.and_then(|r| r.remote_host_id));

    if let Some(sid) = aside_sid {
        let backend_res = match &ctx.remote {
            // The CLI knows nothing of a session of another host.
            Some(remote) if remote_transport => archive(remote, remote_host_id, &sid).await,
            remote => match cli::delete_session(&ctx.config, &sid).await {
                Ok(()) => Ok(()),
                Err(cli_err) => match remote {
                    Some(remote) => match archive(remote, remote_host_id, &sid).await {
                        Err(AsideError::RemoteUnavailable { .. }) => Err(cli_err),
                        archived => archived,
                    },
                    None => Err(cli_err),
                },
            },
        };
        if let Err(err) = backend_res {
            if let Some(sess) = removed {
                ctx.sessions.lock().await.insert(session_id.clone(), sess);
            }
            ctx.deleting_sessions.lock().await.remove(&session_id);
            if let Some(req_id) = id {
                ctx.send_error(req_id, &err);
            }
            return;
        }
        let _ = ctx.state.clear_active_session(&sid);
    }

    let _ = ctx.state.remove_session(&session_id);
    ctx.state.remove_session_lock(&session_id);
    ctx.deleting_sessions.lock().await.remove(&session_id);
    if let Some(req_id) = id {
        ctx.send_response(req_id, json!({}));
    }
}

async fn archive(
    remote: &RemoteControlClient,
    host_id: Option<String>,
    session_id: &str,
) -> Result<(), AsideError> {
    let host_id = match host_id {
        Some(host_id) => host_id,
        None => remote.discover_host_id().await?,
    };
    remote.archive_session(&host_id, session_id).await
}
