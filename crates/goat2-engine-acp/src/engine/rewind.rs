//! ACP v2 `session/rewind`, active background work tracking, custom-agent option-write
//! `session_busy` retries, bare-to-absolute MCP command fallback on session open, and
//! `thread/read` subagent `cwd` backfill without clobbering reasoning effort.

use std::path::Path;

use agent_client_protocol::v1::schema::{McpServer, McpServerStdio};
use serde_json::{Value, json};

use super::*;
use crate::registry::command_path::{host_environment, host_platform, resolve_executable};

/// Maximum retries for early option writes (`session/set_mode`, `session/set_model`,
/// `session/set_config_option`) when a custom ACP agent briefly answers `session_busy`.
const SESSION_BUSY_MAX_RETRIES: usize = 3;
const SESSION_BUSY_BACKOFFS_MS: [u64; SESSION_BUSY_MAX_RETRIES] = [100, 250, 500];

/// Bounded drain timeout for ACP `session/close` during graceful teardown (fits inside the host's
/// 3 s `ENGINE_SHUTDOWN_BUDGET` alongside child teardown while strictly under the 5 s ceiling).
pub(crate) const SESSION_CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Active background work entry exposed by an ACP session (subagents, background tasks,
/// outliving commands, and v2 `state.background` entries).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundWorkItem {
    pub id: String,
    pub kind: String,
    pub label: Option<String>,
    pub child_session_id: Option<String>,
}

/// Result of calling ACP v2 `session/rewind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewindOutcome {
    /// Agent rewound cleanly to the requested cursor; post-cursor children/descendants were pruned.
    Rewound {
        pruned_children: Vec<String>,
        active_background_work: Vec<BackgroundWorkItem>,
    },
    /// Agent rejected the cursor with `-32602` (`Invalid params`), triggering a full replay via
    /// `session/resume` with `replayFrom: { type: "start" }`.
    ReplayedFromStart {
        session_id: String,
        active_background_work: Vec<BackgroundWorkItem>,
    },
}

/// True when an ACP JSON-RPC error indicates a transient `session_busy` condition on an early
/// session option write (`session/set_mode`, `session/set_model`, `session/set_config_option`).
pub(crate) fn is_session_busy_error(error: &agent_client_protocol::Error) -> bool {
    let code = i32::from(error.code);
    if matches!(
        code,
        -32601 | quota::GATEWAY_INCOMPATIBLE_MODEL_CODE | quota::GATEWAY_UNAUTHORIZED_CODE
    ) {
        return false;
    }
    let matches_text = |text: &str| {
        let lower = text.to_ascii_lowercase();
        lower.contains("session_busy")
            || lower.contains("session is busy")
            || lower.contains("session busy")
    };
    matches_text(&error.message)
        || error
            .data
            .as_ref()
            .is_some_and(|data| matches_text(&data.to_string()))
}

/// True when a `session/new`, `session/load`, or `session/resume` error indicates the agent
/// refused a bare (non-absolute) MCP server stdio command path.
pub(crate) fn is_mcp_command_path_refusal(error: &agent_client_protocol::Error) -> bool {
    let code = i32::from(error.code);
    if matches!(
        code,
        -32000 | quota::GATEWAY_INCOMPATIBLE_MODEL_CODE | quota::GATEWAY_UNAUTHORIZED_CODE
    ) {
        return false;
    }
    let text = match &error.data {
        Some(data) => format!("{} {data}", error.message),
        None => error.message.clone(),
    }
    .to_ascii_lowercase();
    let mentions_mcp =
        text.contains("mcp") || text.contains("mcpservers") || text.contains("command");
    let mentions_path_issue = text.contains("absolute path")
        || text.contains("must be absolute")
        || text.contains("not absolute")
        || text.contains("relative path")
        || text.contains("not found in path")
        || text.contains("executable not found")
        || text.contains("enoent")
        || text.contains("cannot find")
        || text.contains("no such file");
    mentions_mcp && mentions_path_issue
}

fn is_bare_command(command: &Path) -> bool {
    let raw = command.to_string_lossy();
    !command.is_absolute() && !raw.is_empty() && !raw.contains(['/', '\\'])
}

/// Resolve any bare stdio MCP server command names to host-resolved absolute paths.
/// Returns `Some(updated)` only when at least one bare command actually resolved.
pub(crate) fn resolve_bare_mcp_server_commands_with(
    servers: &[McpServer],
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Option<Vec<McpServer>> {
    let mut changed = false;
    let mut out = Vec::with_capacity(servers.len());
    for server in servers {
        match server {
            McpServer::Stdio(stdio) if is_bare_command(&stdio.command) => {
                let raw = stdio.command.to_string_lossy();
                if let Some(resolved) = resolve(&raw).filter(|p| p.is_absolute()) {
                    changed = true;
                    let mut next = McpServerStdio::new(stdio.name.clone(), resolved)
                        .args(stdio.args.clone())
                        .env(stdio.env.clone());
                    if let Some(meta) = stdio.meta.clone() {
                        next = next.meta(meta);
                    }
                    out.push(McpServer::Stdio(next));
                } else {
                    out.push(server.clone());
                }
            }
            other => out.push(other.clone()),
        }
    }
    changed.then_some(out)
}

/// Host-environment wrapper for [`resolve_bare_mcp_server_commands_with`].
pub(crate) fn resolve_bare_mcp_server_commands(servers: &[McpServer]) -> Option<Vec<McpServer>> {
    let env = host_environment();
    let platform = host_platform();
    resolve_bare_mcp_server_commands_with(servers, |cmd| resolve_executable(cmd, platform, &env))
}

/// Apply a rewind cursor to `state`: prune child sessions and descendants whose first
/// `subagent_update` occurred strictly after the cursor anchor, and drop later cursor entries.
/// Safe to call on both `session_rewound` notification and `session/rewind` success response.
pub(super) fn apply_rewind_cursor_locked(state: &mut State, cursor_id: &str) -> Vec<String> {
    let target_seq = state.cursor_sequences.get(cursor_id).copied().unwrap_or(0);
    state.cursor_sequences.retain(|_, seq| *seq <= target_seq);
    if let Some(turn) = state.turn.as_mut() {
        turn.consumed_prompt_message_id = None;
        turn.consumed_prompt_without_id = false;
    }
    state.subagents.prune_after_cursor(target_seq)
}

impl Shared {
    /// Send an option-write RPC (`session/set_mode`, `session/set_model`,
    /// `session/set_config_option`), retrying with bounded backoff on transient `session_busy`.
    pub(super) async fn request_option_write(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, agent_client_protocol::Error> {
        let mut attempt = 0usize;
        loop {
            match self.request(method, params.clone(), timeout).await {
                Ok(value) => return Ok(value),
                Err(error)
                    if is_session_busy_error(&error)
                        && attempt < SESSION_BUSY_MAX_RETRIES
                        && !self.closing.load(Ordering::SeqCst)
                        && !self.exited.load(Ordering::SeqCst) =>
                {
                    let delay = Duration::from_millis(SESSION_BUSY_BACKOFFS_MS[attempt]);
                    attempt += 1;
                    tokio::time::sleep(delay).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Expose the session's active background work list (running subagents, native background
    /// command tasks, outliving commands, and v2 `state.background` items).
    pub(super) fn active_background_work(&self) -> Vec<BackgroundWorkItem> {
        let mut state = self.state();
        let mut items = Vec::new();
        for (id, title, child_session_id) in state.subagents.running_summary() {
            items.push(BackgroundWorkItem {
                id,
                kind: "subagent".into(),
                label: title,
                child_session_id,
            });
        }
        if let Some(turn) = state.turn.as_ref() {
            for task_id in &turn.background_command_tasks {
                items.push(BackgroundWorkItem {
                    id: task_id.clone(),
                    kind: "background_command".into(),
                    label: None,
                    child_session_id: None,
                });
            }
        }
        if state
            .outliving_commands
            .any_live(std::time::Instant::now(), self.background_command_hold)
        {
            for id in state.outliving_commands.live_ids() {
                if !items.iter().any(|item| item.id == id) {
                    items.push(BackgroundWorkItem {
                        id,
                        kind: "background_command".into(),
                        label: None,
                        child_session_id: None,
                    });
                }
            }
        }
        for bg in &state.v2_background_work {
            if !items.iter().any(|item| item.id == bg.id) {
                items.push(bg.clone());
            }
        }
        items
    }

    /// Execute ACP v2 `session/rewind` to `cursor_id`:
    /// - On success: prunes child sessions and descendants whose first `subagent_update` occurred
    ///   strictly after the rewind cursor (permitting reuse of pruned IDs) and returns the active
    ///   background work list.
    /// - On `-32602` (`Invalid params`): triggers full replay via `session/resume` with
    ///   `replayFrom: { "type": "start" }` using v2 activation-on-success semantics.
    pub(super) async fn rewind_session(
        self: &Arc<Self>,
        cursor_id: &str,
    ) -> Result<RewindOutcome, EngineError> {
        let session_id = self.session_id();
        if session_id.is_empty() {
            return Err(EngineError::Unavailable("no active ACP session".into()));
        }
        let params = json!({
            "sessionId": session_id,
            "cursorId": cursor_id,
        });
        match self
            .request("session/rewind", params, self.timeouts.request)
            .await
        {
            Ok(_) => {
                let pruned_children = {
                    let mut state = self.state();
                    apply_rewind_cursor_locked(&mut state, cursor_id)
                };
                Ok(RewindOutcome::Rewound {
                    pruned_children,
                    active_background_work: self.active_background_work(),
                })
            }
            Err(error) if error.code == agent_client_protocol::ErrorCode::INVALID_PARAMS => {
                self.resume_with_full_replay(&session_id).await?;
                Ok(RewindOutcome::ReplayedFromStart {
                    session_id,
                    active_background_work: self.active_background_work(),
                })
            }
            Err(error) => Err(EngineError::Transport(format!("session/rewind: {error}"))),
        }
    }

    /// Re-sync a session via ACP v2 `session/resume` with `replayFrom: { type: "start" }`,
    /// preserving the session's `mcpServers` and `additionalDirectories`, dropping pre-marker
    /// historical replay frames, and activating/flushing strictly on response.
    pub(super) async fn resume_with_full_replay(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Result<SessionSetup, EngineError> {
        {
            let mut state = self.state();
            let was_active = state.v2_resume.is_activated();
            state
                .v2_resume
                .begin_full_replay(session_id.to_owned(), was_active);
        }
        let mut guard = v2_resume::ResumeInFlightGuard::arm(self);
        let servers = self
            .setup_mcp_servers
            .lock()
            .expect("setup mcp servers")
            .clone();
        let dirs = self
            .setup_additional_directories
            .lock()
            .expect("setup additional directories")
            .clone();
        let request = ResumeSessionRequest::new(session_id.to_owned(), self.cwd.clone())
            .additional_directories(dirs)
            .mcp_servers(servers);
        let mut params = json_or_null(&request);
        if let Some(obj) = params.as_object_mut() {
            obj.insert("replayFrom".into(), json!({ "type": "start" }));
        }
        let result = self
            .request("session/resume", params, self.timeouts.session_load)
            .await;
        guard.disarm();
        match result {
            Ok(value) => {
                let should_drain = {
                    let mut state = self.state();
                    state.cursor_sequences.clear();
                    state.subagents.prune_after_cursor(0);
                    state.v2_resume.begin_success_drain()
                };
                if should_drain {
                    self.drain_v2_resume_held();
                }
                Ok(SessionSetup::from_value(&value, Some(session_id)).unwrap_or_default())
            }
            Err(error) => {
                self.finish_v2_resume_failure();
                Err(EngineError::Transport(format!(
                    "session/resume full replay: {error}"
                )))
            }
        }
    }

    /// Backfill a subagent's working directory from `thread/read` without clobbering any
    /// already-recorded `reasoning_effort`.
    pub(super) async fn backfill_subagent_cwd(
        &self,
        child_session_id: &str,
    ) -> Result<Option<String>, EngineError> {
        let response = self
            .request(
                "thread/read",
                json!({
                    "threadId": child_session_id,
                    "includeTurns": false,
                }),
                self.timeouts.request,
            )
            .await
            .map_err(|e| EngineError::Transport(format!("thread/read: {e}")))?;
        let mut state = self.state();
        Ok(state
            .subagents
            .backfill_from_thread_read(child_session_id, &response))
    }

    /// Attach ACP v2 `idempotencyKey` keyed by `prompt_seq` to `session/prompt` params: retries
    /// (`again == true`) of the same `prompt_seq` reuse the key and enable accepting a fresh
    /// `messageId`, whereas steers (new `prompt_seq`) always receive a distinct key.
    pub(super) fn attach_v2_prompt_idempotency_key(
        &self,
        turn_id: &str,
        prompt_seq: u64,
        again: bool,
        params: &mut Value,
    ) {
        if self.init.get().is_none_or(|init| init.protocol_version < 2) {
            return;
        }
        let key = {
            let mut state = self.state();
            state
                .turn
                .as_mut()
                .filter(|turn| turn.turn_id == turn_id)
                .map(|turn| {
                    if again
                        && let Some((seq, existing)) = turn.prompt_idempotency_key.as_ref()
                        && *seq == prompt_seq
                    {
                        turn.accept_fresh_message_id = true;
                        existing.clone()
                    } else {
                        turn.accept_fresh_message_id = false;
                        let fresh = uuid::Uuid::new_v4().to_string();
                        turn.prompt_idempotency_key = Some((prompt_seq, fresh.clone()));
                        fresh
                    }
                })
        };
        if let Some(key) = key
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("idempotencyKey".into(), json!(key));
        }
    }
}

/// Extract `(cwd, reasoning_effort)` from a `thread/read` response object.
pub(crate) fn parse_thread_read_metadata(response: &Value) -> (Option<String>, Option<String>) {
    let thread = response.get("thread").unwrap_or(response);
    let cwd = text_field(thread, "cwd").or_else(|| text_field(response, "cwd"));
    let effort = text_field(thread, "reasoningEffort")
        .or_else(|| text_field(thread, "reasoning_effort"))
        .or_else(|| text_field(response, "reasoningEffort"))
        .or_else(|| text_field(response, "reasoning_effort"));
    (cwd, effort)
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::super::test_support::*;
    use super::*;

    pub(in crate::engine) async fn mock_conn<F, Fut>(
        handler: F,
    ) -> (Conn, tokio::task::JoinHandle<()>)
    where
        F: Fn(String, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value, agent_client_protocol::Error>> + Send + 'static,
    {
        use futures::{SinkExt, StreamExt};
        let (c2s_tx, mut c2s_rx) = futures::channel::mpsc::unbounded::<String>();
        let (mut s2c_tx, s2c_rx) = futures::channel::mpsc::unbounded::<String>();
        let handler = Arc::new(handler);
        let server = tokio::spawn(async move {
            while let Some(line) = c2s_rx.next().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let Some(id) = msg.get("id").cloned() else {
                    continue;
                };
                let method = msg
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let reply = match handler(method, params).await {
                    Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    Err(err) => json!({"jsonrpc": "2.0", "id": id, "error": err}),
                };
                let _ = s2c_tx.send(reply.to_string()).await;
            }
        });
        let incoming = s2c_rx.map(Ok::<String, std::io::Error>);
        let outgoing =
            c2s_tx.sink_map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe));
        let transport = Lines::new(Box::pin(outgoing), Box::pin(incoming));
        let (conn_tx, conn_rx) = oneshot::channel();
        tokio::spawn(async move {
            let _ = agent_client_protocol::Builder::new(Client)
                .connect_with(transport, async move |cx: Conn| {
                    let _ = conn_tx.send(cx.clone());
                    cx.incoming_closed().await;
                    Ok(())
                })
                .await;
        });
        (conn_rx.await.expect("mock conn"), server)
    }

    #[tokio::test]
    async fn rewind_prunes_post_cursor_children_and_descendants_allows_reuse_and_handles_invalid_cursor()
     {
        let (shared, _events) = test_shared_with(
            None,
            Some(InitializeInfo {
                protocol_version: 2,
                session_rewind: true,
                ..Default::default()
            }),
        );
        let resume_params = Arc::new(Mutex::new(None::<Value>));
        let resume_params_seen = Arc::clone(&resume_params);
        let (conn, _driver) = mock_conn(move |method, params| {
            let resume_params = Arc::clone(&resume_params_seen);
            async move {
                match method.as_str() {
                    "session/rewind" if params["cursorId"] == "bad-cursor" => {
                        Err(agent_client_protocol::Error::invalid_params())
                    }
                    "session/resume" => {
                        *resume_params.lock().unwrap() = Some(params);
                        Ok(json!({"sessionId": "sess-1"}))
                    }
                    _ => Ok(json!({})),
                }
            }
        })
        .await;
        let _ = shared.conn.set(conn);
        *shared.setup_mcp_servers.lock().unwrap() =
            vec![McpServer::Stdio(McpServerStdio::new("goat", "/bin/bridge"))];
        *shared.setup_additional_directories.lock().unwrap() = vec![PathBuf::from("/extra/dir")];
        {
            let mut state = shared.state();
            state.turn = Some(active_turn(2, "work"));
            state.subagents.set_session("sess-1");
            state.v2_resume.mark_activated();
        }
        shared.on_notification("session/update", json!({"sessionId": "sess-1", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-keep", "title": "Keeper", "state": {"state": "running"}}}));
        shared.on_notification("session/update", json!({"sessionId": "sess-1", "cursorId": "c-1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "checkpoint"}}}));
        shared.on_notification("session/update", json!({"sessionId": "sess-1", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-prune", "title": "Pruned", "state": {"state": "running"}}}));
        shared.on_notification("session/update", json!({"sessionId": "child-prune", "update": {"sessionUpdate": "subagent_update", "sessionId": "grandchild-prune", "parentSessionId": "child-prune", "title": "Grandchild", "state": {"state": "running"}}}));
        // Re-referencing cursor c-1 later must NOT move its anchor sequence forward!
        shared.on_notification("session/update", json!({"sessionId": "sess-1", "cursorId": "c-1", "update": {"sessionUpdate": "cursor_update"}}));
        shared.on_notification("session/update", json!({"sessionId": "sess-1", "update": {"sessionUpdate": "session_info_update", "background": [{"id": "bg-1", "kind": "command", "label": "cargo test"}]}}));

        let keep_seq = shared
            .state()
            .subagents
            .child_first_update_seq("child-keep")
            .expect("keep");
        let pruned_seq = shared
            .state()
            .subagents
            .child_first_update_seq("child-prune")
            .expect("prune");
        let session = AcpSession {
            shared: Arc::clone(&shared),
        };
        let RewindOutcome::Rewound {
            pruned_children,
            active_background_work,
        } = session.rewind_session("c-1").await.expect("rewind")
        else {
            panic!("expected Rewound");
        };
        assert_eq!(pruned_children, vec!["child-prune", "grandchild-prune"]);
        assert!(active_background_work.iter().any(|w| w.id == "bg-1"));
        assert_eq!(
            shared
                .state()
                .subagents
                .child_first_update_seq("child-keep"),
            Some(keep_seq)
        );
        assert_eq!(
            shared
                .state()
                .subagents
                .child_first_update_seq("child-prune"),
            None
        );
        assert_eq!(
            shared
                .state()
                .subagents
                .child_first_update_seq("grandchild-prune"),
            None
        );

        shared.on_notification("session/update", json!({"sessionId": "sess-1", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-prune", "title": "Reused", "state": {"state": "running"}}}));
        assert!(
            shared
                .state()
                .subagents
                .child_first_update_seq("child-prune")
                .unwrap()
                > pruned_seq
        );
        // Inbound `session_rewound` notification prunes immediately.
        shared.on_notification("session/update", json!({"sessionId": "sess-1", "update": {"sessionUpdate": "session_rewound", "cursorId": "c-1"}}));
        assert_eq!(
            shared
                .state()
                .subagents
                .child_first_update_seq("child-prune"),
            None
        );

        let replayed = session
            .rewind_session("bad-cursor")
            .await
            .expect("full replay");
        assert!(matches!(replayed, RewindOutcome::ReplayedFromStart { .. }));
        let sent = resume_params
            .lock()
            .unwrap()
            .clone()
            .expect("resume params");
        assert_eq!(sent["replayFrom"], json!({"type": "start"}));
        assert_eq!(sent["mcpServers"][0]["name"], json!("goat"));
        assert_eq!(sent["additionalDirectories"][0], json!("/extra/dir"));
    }

    #[tokio::test]
    async fn graceful_teardown_sends_session_close_when_supported_and_force_stop_skips_it() {
        for force in [false, true] {
            let (shared, _events) = test_shared_with(
                None,
                Some(InitializeInfo {
                    protocol_version: 2,
                    session_close: true,
                    ..Default::default()
                }),
            );
            let closed = Arc::new(AtomicUsize::new(0));
            let closed_seen = Arc::clone(&closed);
            let (conn, _driver) = mock_conn(move |method, params| {
                let closed = Arc::clone(&closed_seen);
                async move {
                    if method == "session/close" && params["sessionId"] == "sess-1" {
                        closed.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok(json!({}))
                }
            })
            .await;
            let _ = shared.conn.set(conn);
            if force {
                shared.force_stop("force".into()).await;
                assert_eq!(closed.load(Ordering::SeqCst), 0);
            } else {
                shared.stop("shutdown".into()).await;
                assert_eq!(closed.load(Ordering::SeqCst), 1);
            }
        }
        // Concurrent Force stop interrupts a wedged `session/close` drain immediately.
        let (shared, _events) = test_shared_with(
            None,
            Some(InitializeInfo {
                protocol_version: 2,
                session_close: true,
                ..Default::default()
            }),
        );
        let (entered_tx, entered_rx) = oneshot::channel();
        let entered_tx = Arc::new(Mutex::new(Some(entered_tx)));
        let (conn, _driver) = mock_conn(move |method, _| {
            let entered_tx = Arc::clone(&entered_tx);
            async move {
                if method == "session/close" {
                    if let Some(tx) = entered_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    std::future::pending::<Result<Value, agent_client_protocol::Error>>().await
                } else {
                    Ok(json!({}))
                }
            }
        })
        .await;
        let _ = shared.conn.set(conn);
        let s1 = Arc::clone(&shared);
        let graceful = tokio::spawn(async move { s1.stop("shutdown".into()).await });
        entered_rx.await.expect("close started");
        tokio::time::timeout(
            Duration::from_millis(250),
            shared.force_stop("force".into()),
        )
        .await
        .expect("force_stop must interrupt wedged session/close immediately");
        graceful.await.expect("graceful exited");
    }

    #[tokio::test]
    async fn custom_agent_interop_mcp_fallback_session_busy_exit_code_and_thread_read_backfill() {
        assert!(is_mcp_command_path_refusal(
            &agent_client_protocol::Error::new(
                -32602,
                "Invalid mcpServers command: executable path must be an absolute path"
            )
        ));
        assert!(!is_mcp_command_path_refusal(
            &agent_client_protocol::Error::new(
                quota::GATEWAY_INCOMPATIBLE_MODEL_CODE,
                "mcpServers command absolute path"
            )
        ));
        let expected_npx = if cfg!(windows) {
            PathBuf::from(r"C:\tools\npx.cmd")
        } else {
            PathBuf::from("/usr/local/bin/npx")
        };
        let resolved = resolve_bare_mcp_server_commands_with(
            &[McpServer::Stdio(
                McpServerStdio::new("fs", "npx").args(vec!["-y".into()]),
            )],
            |cmd| (cmd == "npx").then(|| expected_npx.clone()),
        )
        .expect("resolved");
        let McpServer::Stdio(stdio) = &resolved[0] else {
            panic!("expected stdio")
        };
        assert_eq!(stdio.command, expected_npx);

        let (shared, _events) = test_shared_with(
            None,
            Some(InitializeInfo {
                protocol_version: 2,
                ..Default::default()
            }),
        );
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_seen = Arc::clone(&attempts);
        let (conn, _driver) = mock_conn(move |method, _| {
            let attempts = Arc::clone(&attempts_seen);
            async move {
                match method.as_str() {
                    "session/set_config_option" if attempts.fetch_add(1, Ordering::SeqCst) == 0 => {
                        Err(agent_client_protocol::Error::new(-32001, "session_busy"))
                    }
                    "thread/read" => Ok(json!({"thread": {"id": "child-1", "cwd": "/workspace/sub", "reasoningEffort": null}})),
                    _ => Ok(json!({"configOptions": []})),
                }
            }
        }).await;
        let _ = shared.conn.set(conn);
        shared
            .request_option_write(
                "session/set_config_option",
                json!({"sessionId": "sess-1", "configId": "mode", "value": "code"}),
                Duration::from_secs(5),
            )
            .await
            .expect("retried");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(
            crate::items::command_exit_code(Some(&json!({"metadata": {"exit": 42}}))),
            Some(42)
        );
        assert_eq!(
            crate::items::command_exit_code(Some(&json!({"exitCode": 0, "metadata": {"exit": 9}}))),
            Some(0)
        );

        shared
            .state()
            .subagents
            .set_subagent_reasoning_effort("child-1", "high");
        let session = AcpSession {
            shared: Arc::clone(&shared),
        };
        assert_eq!(
            session
                .backfill_subagent_cwd("child-1")
                .await
                .unwrap()
                .as_deref(),
            Some("/workspace/sub")
        );
        assert_eq!(
            shared
                .state()
                .subagents
                .subagent_reasoning_effort("child-1"),
            Some("high")
        );

        // Per-prompt_seq idempotencyKey: retry reuses key, steer gets a distinct key.
        let turn = active_turn(2, "first");
        let tid = turn.turn_id.clone();
        shared.state().turn = Some(turn);
        let mut p1 = json!({});
        shared.attach_v2_prompt_idempotency_key(&tid, 1, false, &mut p1);
        let mut p1_retry = json!({});
        shared.attach_v2_prompt_idempotency_key(&tid, 1, true, &mut p1_retry);
        let mut p2_steer = json!({});
        shared.attach_v2_prompt_idempotency_key(&tid, 2, false, &mut p2_steer);
        assert!(p1["idempotencyKey"].is_string());
        assert_eq!(p1["idempotencyKey"], p1_retry["idempotencyKey"]);
        assert_ne!(p1["idempotencyKey"], p2_steer["idempotencyKey"]);
    }
}
