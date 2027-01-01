//! Bidirectional ACP JSON-RPC 2.0 stdio server for `aside-acp`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, MutexGuard, OnceCell, mpsc, oneshot, watch};

use crate::catalog::{AsideCatalog, EFFORT_ULTRABROWSE, SessionSelection, TransportMode};
use crate::cli;
use crate::commands::{self, AsideSkill};
use crate::config::{AsideAcpConfig, load_user_models_file};
use crate::errors::{AsideDiagnostic, AsideError};
use crate::expired_sign_ins;
use crate::local_models::{app_account, load_local_models, never_opened};
use crate::remote::RemoteControlClient;
use crate::session_delete::admit_and_spawn_delete;
use crate::session_options::{handle_set_config_option, handle_set_mode};
use crate::state::{ActiveSessionJournalEntry, StateStore, StoredSessionRecord};
use crate::status;
use crate::steer::TurnPrompts;
use crate::turn::handle_session_prompt;
use crate::turn_id::{OpenPrompts, Scrubber};
use crate::usage::AsideUsageSummary;

const AGENT_NAME: &str = "aside-acp";
const AGENT_TITLE: &str = "Aside";
const AGENT_VERSION: &str = "0.1.0";

#[derive(Clone, Copy)]
struct ServerTimeouts {
    writer_io: Duration,
    eof_cancel: Duration,
    eof_writer_drain: Duration,
}

const SERVER_TIMEOUTS: ServerTimeouts = ServerTimeouts {
    writer_io: Duration::from_secs(5),
    eof_cancel: Duration::from_secs(5),
    eof_writer_drain: Duration::from_secs(2),
};

#[derive(Debug, Clone)]
pub(crate) struct LiveSession {
    pub(crate) acp_session_id: String,
    pub(crate) aside_session_id: Option<String>,
    pub(crate) cwd: String,
    pub(crate) project_id: Option<String>,
    pub(crate) working_dirs: Vec<String>,
    /// The folders the Aside session was told about. They differ from the ones above after a resume with
    /// new ones.
    pub(crate) committed_dirs: Option<Vec<String>>,
    pub(crate) selection: SessionSelection,
    pub(crate) committed_selection: Option<SessionSelection>,
    /// An update of the options or folders went out and was not confirmed, so Aside may have either.
    pub(crate) options_unconfirmed: bool,
    /// The person read in this thread that its agent has no GOAT tools.
    pub(crate) told_goat_tools: bool,
    /// The effort the session had when Ultrabrowse was switched on.
    pub(crate) effort_before_proactive: Option<String>,
    pub(crate) transport: TransportMode,
    pub(crate) remote_host_id: Option<String>,
    pub(crate) recent_summary: Vec<String>,
    /// One option update of the Aside session at a time, so the last one sent is the last applied.
    pub(crate) option_updates: Arc<Mutex<()>>,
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
    pub(crate) sessions: Mutex<HashMap<String, LiveSession>>,
    pub(crate) active_turns: Mutex<HashMap<String, ActiveTurnHandle>>,
    pub(crate) deleting_sessions: Mutex<HashSet<String>>,
    pending_client_requests: Mutex<Option<HashMap<String, oneshot::Sender<Value>>>>,
    pub(crate) next_outbound_id: AtomicU64,
    pub(crate) writer_tx: mpsc::UnboundedSender<Value>,
    pub(crate) open_prompts: OpenPrompts,
    /// When Aside was last seen with GOAT's tools.
    pub(crate) goat_tools_found: Mutex<Option<(std::time::Instant, crate::goat_tools::GoatTools)>>,
    /// Until when nobody asks for the size of a context, after a question took too long.
    pub(crate) context_pause: std::sync::Mutex<Option<tokio::time::Instant>>,
}

impl ServerContext {
    pub(crate) fn new(config: AsideAcpConfig, writer_tx: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            remote: RemoteControlClient::from_config(&config),
            state: StateStore::new(config.state_dir.clone()),
            config,
            catalog: Mutex::new(None),
            skills: Arc::default(),
            sessions: Mutex::new(HashMap::new()),
            active_turns: Mutex::new(HashMap::new()),
            deleting_sessions: Mutex::new(HashSet::new()),
            pending_client_requests: Mutex::new(Some(HashMap::new())),
            next_outbound_id: AtomicU64::new(1),
            writer_tx,
            open_prompts: OpenPrompts::default(),
            goat_tools_found: Mutex::default(),
            context_pause: std::sync::Mutex::default(),
        }
    }

    /// Removes an ended turn. The session's next turn may run already.
    pub(crate) async fn forget_turn(&self, session_id: &str, prompts: &Arc<TurnPrompts>) {
        let mut active = self.active_turns.lock().await;
        if (active.get(session_id)).is_some_and(|turn| Arc::ptr_eq(&turn.prompts, prompts)) {
            active.remove(session_id);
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
            .as_mut()?
            .insert(id_key.clone(), tx);
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id_key,
            "method": method,
            "params": params
        }));
        let response = tokio::time::timeout(Duration::from_secs(300), rx)
            .await
            .ok()
            .and_then(Result::ok);
        if response.is_none() {
            self.take_request(&id_key).await;
        }
        response
    }

    async fn take_request(&self, key: &str) -> Option<oneshot::Sender<Value>> {
        let mut pending = self.pending_client_requests.lock().await;
        pending.as_mut()?.remove(key)
    }

    async fn shutdown(&self, grace: Duration) {
        // Close registration as well as existing waits. A suspended turn can ask again during shutdown.
        self.pending_client_requests.lock().await.take();
        let mut turns = Vec::new();
        for turn in self.active_turns.lock().await.values() {
            turn.cancel_tx.send_replace(true);
            turns.push(turn.done_rx.clone());
        }
        let _ = tokio::time::timeout(grace, async {
            for mut done in turns {
                let _ = done.wait_for(|&finished| finished).await;
            }
        })
        .await;
    }

    pub(crate) async fn resolve_catalog(
        &self,
        force_refresh: bool,
    ) -> (Option<String>, AsideCatalog) {
        let cached = self.catalog.lock().await.clone();
        let same_account = |catalog: &AsideCatalog| {
            catalog.transport_mode != TransportMode::CliFallback
                || catalog.app_account == app_account(&self.config)
        };
        if !force_refresh
            && let Some((host_id, mut catalog)) =
                cached.filter(|(_, catalog)| same_account(catalog))
        {
            // The model files are cheap to read again, unlike the usage call that verified the account.
            if catalog.transport_mode == TransportMode::CliFallback {
                let remote_error = catalog.remote_error.take();
                let cli_version = catalog.cli_version.take();
                let app_account = catalog.app_account.take();
                catalog = self.local_catalog(catalog.usage, catalog.diagnostic, catalog.account);
                catalog.remote_error = remote_error;
                catalog.cli_version = cli_version;
                catalog.app_account = app_account;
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
        // Read first: after a switch during the check, the next session asks again.
        let app_account = app_account(&self.config);
        let (account, usage) = status::check_account(&self.config).await;
        let (usage, diagnostic) = match usage {
            Ok(usage) => (Some(usage), None),
            Err(error) => (None, Some(error.diagnostic())),
        };
        let mut catalog = self.local_catalog(usage, diagnostic, account);
        catalog.cli_version = status::cli(&self.config).await.ok().map(|cli| cli.version);
        catalog.app_account = app_account;
        catalog
    }

    fn local_catalog(
        &self,
        usage: Option<AsideUsageSummary>,
        diagnostic: Option<AsideDiagnostic>,
        account: Option<String>,
    ) -> AsideCatalog {
        let user_file = load_user_models_file(&self.config.models_config_path);
        let config = self.config_of(account.clone());
        let local = load_local_models(&config);
        let mut catalog = AsideCatalog::fallback(usage, user_file.as_ref(), local);
        expired_sign_ins::mark(&self.state, &config, &mut catalog);
        catalog.diagnostic = diagnostic.map(|found| match found.kind {
            "browser_closed" if never_opened(&self.config) => AsideDiagnostic {
                kind: "not_set_up",
                ..found
            },
            _ => found,
        });
        catalog.account = account;
        catalog
    }

    /// The settings with the account Aside named: `aside account use` can choose another one than the
    /// app shows.
    fn config_of(&self, account: Option<String>) -> AsideAcpConfig {
        let mut config = self.config.clone();
        config.account = account.or(config.account);
        config
    }

    /// The settings that the local turns of this bridge run with.
    pub(crate) async fn config_in_use(&self) -> AsideAcpConfig {
        let catalog = self.catalog.lock().await;
        self.config_of(catalog.as_ref().and_then(|(_, c)| c.account.clone()))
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
            committed_dirs: sess.committed_dirs.clone(),
            project_id: sess.project_id.clone(),
            transport: sess.transport.as_str().to_owned(),
            remote_host_id: sess.remote_host_id.clone(),
            model: sess.selection.model.clone(),
            effort: sess.selection.effort.clone(),
            speed: sess.selection.speed.clone(),
            mode: sess.selection.mode.clone(),
            committed_selection: sess.committed_selection.clone(),
            options_unconfirmed: sess.options_unconfirmed,
            told_goat_tools: sess.told_goat_tools,
            effort_before_proactive: sess.effort_before_proactive.clone(),
            recent_summary: sess.recent_summary.clone(),
        };
        self.state
            .upsert_session(&record)
            .map_err(|e| AsideError::internal(format!("failed persisting session state: {e}")))
    }

    /// Record a newly observed Aside session ID immediately in memory (if not deleted) and on disk.
    /// `created_with` is the selection a new CLI session was started with: it stays bound to that session
    /// even when its first turn fails. `told_dirs` are the folders a new session was started with.
    pub(crate) async fn record_observed_aside_session_id(
        &self,
        acp_session_id: &str,
        aside_session_id: &str,
        created_with: Option<&SessionSelection>,
        told_dirs: Option<&[String]>,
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
            if let Some(dirs) = told_dirs {
                sess.committed_dirs = Some(dirs.to_vec());
            }
            sess.aside_session_id = Some(aside_session_id.to_owned());
        }
        self.persist_session(acp_session_id).await
    }

    /// Applies the session's options to its running Aside session over Remote Control. A refused change
    /// goes out again with the next turn.
    pub(crate) async fn push_selection(&self, session_id: &str) {
        let Some(updates) = self.option_updates(session_id).await else {
            return;
        };
        let updating = updates.lock().await;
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
            // The change before this one took all of it along.
            if !session.options_unconfirmed
                && session.committed_selection.as_ref() == Some(selection)
                && session.committed_dirs.as_ref() == Some(dirs)
            {
                return;
            }
            let _ = self
                .update_options(
                    (remote, host_id, aside_sid),
                    session_id,
                    selection,
                    dirs,
                    &updating,
                )
                .await;
        }
    }

    /// What holds the option updates of a session apart. None when it was deleted.
    pub(crate) async fn option_updates(&self, session_id: &str) -> Option<Arc<Mutex<()>>> {
        let sessions = self.sessions.lock().await;
        let session = sessions.get(session_id)?;
        Some(Arc::clone(&session.option_updates))
    }

    /// Sends the Aside session its options and folders. Until Aside confirms them, the next turn sends
    /// them again: an answer that got lost does not say what Aside has.
    pub(crate) async fn update_options(
        &self,
        aside: (&RemoteControlClient, &str, &str),
        session_id: &str,
        selection: &SessionSelection,
        dirs: &[String],
        _updating: &MutexGuard<'_, ()>,
    ) -> Result<(), AsideError> {
        if let Some(live) = self.sessions.lock().await.get_mut(session_id) {
            live.options_unconfirmed = true;
        }
        self.persist_session(session_id).await?;
        let (remote, host_id, aside_session_id) = aside;
        remote
            .update_session(host_id, aside_session_id, selection, Some(dirs))
            .await?;
        if let Some(live) = self.sessions.lock().await.get_mut(session_id) {
            live.options_unconfirmed = false;
            live.committed_dirs = Some(dirs.to_vec());
            if let Some(committed) = live.committed_selection.as_mut() {
                committed.clone_from(selection);
            }
        }
        self.persist_session(session_id).await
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
    /// succeeded, so a failure is tried again. The CLI would open a closed Aside for it, so such an
    /// entry waits until Aside runs, or until the next turn of its session.
    pub(crate) async fn sweep_orphaned_sessions(&self) {
        let orphans = || self.state.list_orphaned_active_sessions();
        let mut left = orphans().unwrap_or_default();
        let remote = TransportMode::RemoteControl.as_str();
        if left.iter().any(|entry| entry.transport != remote)
            && !status::can_stop(&self.config).await
        {
            left.retain(|entry| entry.transport == remote);
        }
        for entry in left {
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
pub async fn run_server<R, W>(config: AsideAcpConfig, reader: R, writer: W) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    run_server_with_timeouts(config, reader, writer, SERVER_TIMEOUTS).await
}

async fn run_server_with_timeouts<R, W>(
    config: AsideAcpConfig,
    reader: R,
    mut writer: W,
    timeouts: ServerTimeouts,
) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Value>();
    let ctx = Arc::new(ServerContext::new(config, writer_tx));
    let mut scrubber = Scrubber::new(ctx.open_prompts.clone());
    let mut writer_task = tokio::spawn(async move {
        loop {
            let received = writer_rx.recv().await;
            let ended = received.is_none();
            let messages = match received {
                Some(msg) => scrubber.pass(msg),
                None => scrubber.rest(),
            };
            for msg in messages {
                if let Ok(mut line) = serde_json::to_string(&msg) {
                    line.push('\n');
                    let write = async {
                        writer.write_all(line.as_bytes()).await?;
                        writer.flush().await
                    };
                    tokio::time::timeout(timeouts.writer_io, write).await??;
                }
            }
            if ended {
                return Ok::<_, std::io::Error>(());
            }
        }
    });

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
            if let Some(tx) = ctx.take_request(&key).await {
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

    ctx.shutdown(timeouts.eof_cancel).await;
    drop(ctx);
    // Tokio stdout can leave a blocking write behind. Report timeout to main, which exits
    // without waiting for the runtime's blocking pool.
    match tokio::time::timeout(timeouts.eof_writer_drain, &mut writer_task).await {
        Ok(result) => result?,
        Err(elapsed) => {
            writer_task.abort();
            Err(elapsed.into())
        }
    }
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
    if let Some(id) = &id {
        ctx.open_prompts.note(id, &session_id);
    }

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
            if turn.prompts.is_closed() {
                // Its answer is complete. What it still asks Aside about ends for the new turn.
                let _ = turn.cancel_tx.send(true);
            } else {
                let cancelled = *turn.cancel_tx.borrow();
                if !cancelled {
                    turn.prompts.push(id, params);
                } else if let Some(req_id) = id {
                    ctx.send_error(
                        req_id,
                        &AsideError::invalid_selection(
                            "The running prompt of this session is ending; send this again after it.",
                        ),
                    );
                }
                return;
            }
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
    let transport = catalog.transport_mode;
    let session_id = format!("acp_{}", uuid::Uuid::new_v4().simple());

    let (project_id, mut working_dirs) =
        if let (Some(remote), Some(hid)) = (&ctx.remote, host_id.as_deref()) {
            remote.resolve_cwd_binding(hid, &cwd).await
        } else if !cwd.is_empty() {
            (None, vec![cwd.clone()])
        } else {
            (None, Vec::new())
        };
    add_directories(&mut working_dirs, &params);

    let live = LiveSession {
        acp_session_id: session_id.clone(),
        aside_session_id: None,
        cwd,
        project_id,
        working_dirs,
        committed_dirs: None,
        selection: selection.clone(),
        committed_selection: None,
        options_unconfirmed: false,
        told_goat_tools: false,
        effort_before_proactive: None,
        transport,
        remote_host_id: host_id,
        recent_summary: Vec::new(),
        option_updates: Arc::default(),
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
        "modes": AsideCatalog::build_modes(&selection, transport),
        "configOptions": catalog.build_config_options(&selection, transport)
    });
    if let Some(req_id) = id {
        ctx.send_response(req_id, result);
    }
    commands::advertise(ctx, session_id, skills);
}

/// Adds the folders a request names beside its cwd.
fn add_directories(working_dirs: &mut Vec<String>, params: &Value) {
    let extra = params
        .get("additionalDirectories")
        .and_then(Value::as_array);
    for dir in extra.into_iter().flatten() {
        let dir = dir.as_str().map(str::trim).unwrap_or_default();
        if !dir.is_empty() && !working_dirs.iter().any(|known| known == dir) {
            working_dirs.push(dir.to_owned());
        }
    }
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
            let committed_dirs = rec.committed_dirs.or_else(|| {
                rec.aside_session_id
                    .as_ref()
                    .map(|_| rec.working_dirs.clone())
            });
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
                committed_dirs,
                selection: sel,
                committed_selection: committed,
                options_unconfirmed: rec.options_unconfirmed,
                told_goat_tools: rec.told_goat_tools,
                effort_before_proactive: rec.effort_before_proactive,
                transport: bound_transport,
                remote_host_id: rec.remote_host_id,
                recent_summary: rec.recent_summary,
                option_updates: Arc::default(),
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

    let (selection, transport) = {
        let mut sessions = ctx.sessions.lock().await;
        // A turn may have changed a session that is already live.
        let live = sessions.entry(session_id.clone()).or_insert(sess);
        // The next turn tells Aside about folders it does not know yet.
        add_directories(&mut live.working_dirs, &params);
        (live.selection.clone(), live.transport)
    };
    if let Err(err) = ctx.persist_session(&session_id).await {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &err);
        }
        return;
    }

    let result = json!({
        "sessionId": session_id,
        "modes": AsideCatalog::build_modes(&selection, transport),
        "configOptions": catalog.build_config_options(&selection, transport)
    });
    if let Some(req_id) = id {
        ctx.send_response(req_id, result);
    }
    commands::advertise(ctx, session_id, skills);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config(dir: &std::path::Path) -> AsideAcpConfig {
        AsideAcpConfig {
            aside_bin: "nonexistent-aside-cli".into(),
            api_token: None,
            api_url: crate::config::DEFAULT_ASIDE_API_URL.to_owned(),
            account: None,
            profile: None,
            host: None,
            caller_agent: "other".to_owned(),
            state_dir: dir.join("state"),
            models_config_path: dir.join("models.toml"),
            aside_home: None,
            local_app: None,
            goat_mcp_url: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn wedged_stdout_pipe_does_not_deadlock_server_shutdown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let request = b"{\"id\":1,\"method\":\"initialize\"}\n";
        for (write, drain) in [(1, 5), (5, 1)] {
            let (out, _unread) = tokio::io::duplex(16);
            let timeouts = ServerTimeouts {
                writer_io: Duration::from_secs(write),
                eof_writer_drain: Duration::from_secs(drain),
                ..SERVER_TIMEOUTS
            };
            let server =
                run_server_with_timeouts(test_config(dir.path()), &request[..], out, timeouts);
            let err = tokio::time::timeout(Duration::from_secs(3), server)
                .await
                .expect("bounded shutdown")
                .expect_err("blocked stdout");
            assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        }
    }

    #[tokio::test]
    async fn shutdown_releases_pending_and_refuses_late_client_requests() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ctx = ServerContext::new(test_config(dir.path()), tx);
        let ask = || ctx.send_client_request("session/request_permission", json!({}));
        tokio::time::timeout(Duration::from_secs(2), async {
            let (reply, ()) = tokio::join!(ask(), async {
                rx.recv().await.expect("registered request");
                ctx.shutdown(Duration::from_secs(1)).await;
            });
            assert!(reply.is_none());
            assert!(ask().await.is_none());
            assert!(rx.try_recv().is_err());
        })
        .await
        .expect("neither request waits for a disconnected client");
    }
}
