//! `Proxy` state machine, idle timers, tool catalog integration, and crash/quarantine handling.

use crate::tool_catalog::{self, DescribeCall, Shortened};
use crate::tool_preflight::{self, ToolIndex};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    os::fd::OwnedFd,
    sync::Arc,
    time::Duration,
};
use tokio::{
    process::Child,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc},
    time::Instant,
};

use super::io::{MAX_PENDING_BYTES, Outbox, OversizedMeta, error_reply, id_key, protocol_version};
use super::state::{Cache, now_epoch_ms, save_quarantine_state};
use super::{LazyStdioConfig, is_package_runner_launcher, stop_process};

/// A server that ran this long before it crashed starts its backoff from the base again.
const BACKOFF_RESET_AFTER: Duration = Duration::from_secs(60);
/// Messages waiting behind a start before the loop stops reading the client.
const MAX_QUEUED_MESSAGES: usize = 1024;
pub(super) const PROXY_ID_PREFIX: &str = "goat-lazy-proxy:";
pub(super) const SERVER_ID_PREFIX: &str = "goat-lazy:";
pub(super) const INTERNAL_ERROR: i64 = -32603;
pub(super) const INVALID_REQUEST: i64 = -32600;

pub(super) struct Inflight {
    pub(super) tools_first_page: bool,
    /// A tools/list request of the client: its answer may be shortened.
    pub(super) lists_tools: bool,
    pub(super) cancelled_at: Option<Instant>,
}

pub(super) enum Phase {
    /// Replaying the client's `initialize`; requests wait here behind the single start.
    Starting {
        queue: VecDeque<Value>,
        queued_bytes: usize,
    },
    Ready,
}

pub(super) struct Running {
    pub(super) generation: u64,
    pub(super) child: Child,
    pub(super) stdin: Option<Outbox>,
    pub(super) pgid: i32,
    pub(super) reaper: Option<(Child, OwnedFd)>,
    pub(super) started_at: Instant,
    pub(super) phase: Phase,
    /// The server must answer `initialize` (replayed, or the client's own) before this.
    pub(super) handshake_deadline: Option<Instant>,
    /// Optional 8-second first-run grace deadline for `npx`/`uvx` package downloads.
    pub(super) package_grace_deadline: Option<Instant>,
    /// True once the non-blocking first-run package download grace notice has fired for this start.
    pub(super) package_grace_sent: bool,
    /// `notifications/initialized` was sent to this process.
    pub(super) initialized_sent: bool,
    /// The session used state the server keeps for it (`resources/subscribe`, `logging/setLevel`).
    pub(super) pinned: bool,
}

pub(super) enum ChildEvent {
    /// The permit holds the line's bytes against the read budget until the loop has handled it.
    Line(Vec<u8>, OwnedSemaphorePermit),
    /// A child stdout line exceeded `MAX_LINE_BYTES` and was discarded with its top-level metadata.
    TooLong(OversizedMeta),
    Eof,
}

pub(super) struct Proxy {
    pub(super) cfg: LazyStdioConfig,
    pub(super) out: Outbox,
    pub(super) drained: Arc<Notify>,
    pub(super) child_tx: mpsc::Sender<(u64, ChildEvent)>,
    pub(super) child_budget: Arc<Semaphore>,
    pub(super) running: Option<Running>,
    pub(super) next_generation: u64,
    pub(super) client_init: Option<Value>,
    pub(super) client_initialized: bool,
    /// The `initialize` result the client holds (from the cache or from the server).
    pub(super) negotiated: Option<Value>,
    pub(super) pending_client_init: Option<String>,
    pub(super) cache: Cache,
    pub(super) served_tools: Option<Value>,
    pub(super) inflight: HashMap<String, Inflight>,
    /// Open goat_describe_tools calls by the client's request id: the server is asked for its tool list instead.
    pub(super) describes: HashMap<String, DescribeCall>,
    /// The server has a tool of that name itself, so calls of it are the server's.
    pub(super) describe_name_taken: bool,
    /// Request ids already answered with a non-blocking first-run package download grace reply.
    pub(super) grace_replied_ids: HashSet<String>,
    /// What the server listed, in full.
    pub(super) tools: ToolIndex,
    /// Server-to-client requests waiting for the client: rewritten id -> original id.
    pub(super) server_pending: HashMap<String, Value>,
    pub(super) last_activity: Instant,
    pub(super) failures: u32,
    pub(super) crash_timestamps: VecDeque<u64>,
    pub(super) quarantined: Option<String>,
    pub(super) retry_at: Option<Instant>,
    pub(super) poisoned: Option<String>,
}

impl Proxy {
    pub(super) fn send_client(&self, msg: &Value) {
        self.out.send(msg);
    }

    pub(super) fn reply_result(&self, id: Value, result: Value) {
        self.send_client(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub(super) fn reply_error(&mut self, id: Value, code: i64, message: &str) {
        self.describes.remove(&id_key(&id));
        self.send_client(&error_reply(id, code, message));
    }

    pub(super) fn send_child(&self, msg: &Value) {
        if let Some(stdin) = self.running.as_ref().and_then(|r| r.stdin.as_ref()) {
            stdin.send(msg);
        }
    }

    pub(super) fn retry_backoff_message(&self) -> Option<String> {
        let at = self.retry_at?;
        let now = Instant::now();
        if now >= at {
            return None;
        }
        let secs = at.saturating_duration_since(now).as_secs_f64().ceil();
        Some(format!(
            "The MCP server failed to start or stopped unexpectedly; GOAT retries it in {secs:.0} s."
        ))
    }

    pub(super) fn queue_starting_message(
        queue: &mut VecDeque<Value>,
        queued_bytes: &mut usize,
        msg: Value,
    ) {
        *queued_bytes += msg.to_string().len();
        queue.push_back(msg);
    }

    /// False while the server side holds too much unsent input: the client is then not read (backpressure).
    pub(super) fn accepts_client_input(&self) -> bool {
        let Some(running) = self.running.as_ref() else {
            return true;
        };
        let stdin = running.stdin.as_ref().map_or(0, Outbox::pending);
        let (queued, queued_bytes) = match &running.phase {
            Phase::Starting {
                queue,
                queued_bytes,
            } => (queue.len(), *queued_bytes),
            Phase::Ready => (0, 0),
        };
        queued < MAX_QUEUED_MESSAGES && stdin + queued_bytes < MAX_PENDING_BYTES
    }

    pub(super) fn arm_startup_deadlines(&mut self) {
        let now = Instant::now();
        let is_package_runner = !self.cfg.package_startup_grace.is_zero()
            && is_package_runner_launcher(&self.cfg.program, &self.cfg.args);
        if let Some(running) = self.running.as_mut() {
            running.handshake_deadline = Some(now + self.cfg.start_timeout);
            running.package_grace_deadline = is_package_runner
                .then(|| now + self.cfg.package_startup_grace.min(self.cfg.start_timeout));
            running.package_grace_sent = false;
        }
    }

    pub(super) fn reply_package_startup_grace(&mut self, id: Value) {
        let label = self.cfg.server_name.as_deref().unwrap_or("mcp-server");
        let text = format!(
            "MCP server '{label}' is completing its first-run package download in the background. Retry shortly."
        );
        self.reply_result(
            id,
            json!({
                "content": [{ "type": "text", "text": text }],
                "isError": false,
                "structuredContent": {
                    "status": "starting",
                    "server": label,
                    "nonBlocking": true,
                    "retryAfterMs": 5000
                }
            }),
        );
    }

    pub(super) fn next_wake(&self) -> Option<Instant> {
        let running = self.running.as_ref()?;
        if let Some(deadline) = running.handshake_deadline {
            return Some(
                running
                    .package_grace_deadline
                    .map_or(deadline, |grace| grace.min(deadline)),
            );
        }
        let mut wake: Option<Instant> = None;
        for req in self.inflight.values() {
            match req.cancelled_at {
                // An open request keeps the server; its answer wakes the loop.
                None => return None,
                Some(at) => {
                    let until = at + self.cfg.cancel_grace;
                    wake = Some(wake.map_or(until, |w| w.max(until)));
                }
            }
        }
        if !self.reclaimable_without_time() {
            return wake;
        }
        let idle_at = self.last_activity + self.cfg.idle;
        Some(wake.map_or(idle_at, |w| w.max(idle_at)))
    }

    /// Everything except the clock allows stopping the server now.
    fn reclaimable_without_time(&self) -> bool {
        let Some(running) = self.running.as_ref() else {
            return false;
        };
        matches!(running.phase, Phase::Ready)
            && running.handshake_deadline.is_none()
            && !running.pinned
            && self.server_pending.is_empty()
            && self.pending_client_init.is_none()
            && self.client_init.is_some()
            && self.negotiated.is_some()
            && self.poisoned.is_none()
    }

    pub(super) async fn on_timer(&mut self) {
        let now = Instant::now();
        let grace_due = self
            .running
            .as_ref()
            .and_then(|r| r.package_grace_deadline)
            .is_some_and(|deadline| now >= deadline);
        if grace_due {
            self.on_package_startup_grace();
        }
        let handshake_late = self
            .running
            .as_ref()
            .and_then(|r| r.handshake_deadline)
            .is_some_and(|deadline| now >= deadline);
        if handshake_late {
            return self
                .fail_running("The MCP server did not answer initialize in time.")
                .await;
        }
        let grace = self.cfg.cancel_grace;
        self.inflight
            .retain(|_, req| req.cancelled_at.is_none_or(|at| now < at + grace));
        if self.inflight.is_empty()
            && self.reclaimable_without_time()
            && now >= self.last_activity + self.cfg.idle
            && let Some(running) = self.running.take()
        {
            stop_process(running, self.cfg.stop_grace).await;
        }
    }

    fn on_package_startup_grace(&mut self) {
        let mut grace_tool_ids = Vec::new();
        let pending_init = self.pending_client_init.take();
        if let Some(running) = self.running.as_mut() {
            running.package_grace_deadline = None;
            running.package_grace_sent = true;
            if pending_init.is_some() && matches!(running.phase, Phase::Ready) {
                // Keep the cold first-run child alive in Starting phase until its real initialize
                // arrives while unblocking the client immediately with a placeholder handshake.
                running.phase = Phase::Starting {
                    queue: VecDeque::new(),
                    queued_bytes: 0,
                };
            } else if let Phase::Starting {
                queue,
                queued_bytes,
            } = &mut running.phase
            {
                let mut kept = VecDeque::with_capacity(queue.len());
                while let Some(msg) = queue.pop_front() {
                    let is_tool_call =
                        msg.get("method").and_then(Value::as_str) == Some("tools/call");
                    if is_tool_call
                        && let Some(id) = msg.get("id").filter(|v| !v.is_null()).cloned()
                    {
                        *queued_bytes = queued_bytes.saturating_sub(msg.to_string().len());
                        grace_tool_ids.push(id);
                    } else {
                        kept.push_back(msg);
                    }
                }
                *queue = kept;
            }
        }
        let label = self
            .cfg
            .server_name
            .as_deref()
            .unwrap_or("mcp-server")
            .to_owned();
        let notice = format!(
            "MCP server '{label}' is downloading its first-run package in the background; continuing non-blockingly."
        );
        self.emit_spool_event(
            "server_state_changed",
            None,
            None,
            json!({
                "state": "starting_package_download",
                "server": label,
                "graceSecs": self.cfg.package_startup_grace.as_secs(),
                "nonBlocking": true,
            }),
        );
        self.send_client(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/message",
            "params": {
                "level": "info",
                "logger": "goat-mcp-startup",
                "data": notice,
            }
        }));
        if let Some(init_key) = pending_init
            && let Ok(init_id) = serde_json::from_str::<Value>(&init_key)
        {
            // Already answering `init_id` non-blockingly: drop from `inflight` so a subsequent
            // cold-start crash/timeout in `fail_running` never emits a duplicate error response,
            // while keeping `init_key` in `grace_replied_ids` to swallow/complete the real reply.
            self.inflight.remove(&init_key);
            self.grace_replied_ids.insert(init_key);
            let version = protocol_version(self.client_init.as_ref()).unwrap_or("2025-06-18");
            let grace_init = json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": true } },
                "serverInfo": { "name": label, "version": "0.0.0-starting" },
                "instructions": format!(
                    "MCP server '{label}' is completing its first-run package download in the background."
                ),
            });
            self.negotiated = Some(grace_init.clone());
            self.reply_result(init_id, grace_init);
        }
        for id in grace_tool_ids {
            self.reply_package_startup_grace(id);
        }
    }

    /// Completes an uncached first-run startup whose `initialize` received a non-blocking grace
    /// reply once the downloading child finally answers `initialize`.
    pub(super) async fn on_grace_init_ready(&mut self, msg: Value) {
        let Some(result) = msg.get("result").filter(|r| r.is_object()).cloned() else {
            return self
                .fail_running("The MCP server refused initialize after package download.")
                .await;
        };
        self.negotiated = Some(result.clone());
        self.cache = Cache {
            params: self.client_init.clone(),
            init: Some(result),
            tools: None,
        };
        self.cache.save(self.cfg.cache_path.as_ref());
        let send_initialized = self.client_initialized;
        let Some(running) = self.running.as_mut() else {
            return;
        };
        running.handshake_deadline = None;
        running.package_grace_deadline = None;
        running.package_grace_sent = false;
        let generation = running.generation;
        let queue = match std::mem::replace(&mut running.phase, Phase::Ready) {
            Phase::Starting { queue, .. } => queue,
            Phase::Ready => VecDeque::new(),
        };
        if send_initialized && !running.initialized_sent {
            running.initialized_sent = true;
            self.send_child(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        }
        for queued in queue {
            let method = queued
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let id = queued.get("id").filter(|v| !v.is_null()).cloned();
            match (method, id) {
                (Some(method), Some(id)) => self.forward_request(&id, &method, queued),
                _ => self.send_child(&queued),
            }
        }
        self.send_client(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/tools/list_changed"
        }));
        self.send_child(&json!({
            "jsonrpc": "2.0",
            "id": format!("{PROXY_ID_PREFIX}tools:{generation}"),
            "method": "tools/list",
            "params": {},
        }));
    }

    /// Leaves tools with an impossible schema out of one page of the server's list and learns the others.
    pub(super) fn ingest(&mut self, result: &mut Value, first_page: bool) {
        for tool in tool_preflight::ingest_page(&mut self.tools, result, first_page) {
            let details = tool.details();
            eprintln!("lazy-stdio: {details}");
            self.emit_spool_event("server_state_changed", None, None, details);
        }
    }

    /// The form of a tool list the client gets. The cache keeps the full one.
    pub(super) fn shorten(&mut self, result: &mut Value, first_page: bool) {
        if self.cfg.short_lists
            && tool_catalog::shorten_page(result, first_page) == Shortened::NameTaken
        {
            self.describe_name_taken = true;
        }
    }

    /// Answers a goat_describe_tools call from the cached list, else asks the server for its list under the client's
    /// request id, so a cancel or a stopped server ends the call like any other.
    pub(super) async fn describe(&mut self, id: Value, mut call: DescribeCall) {
        if let Some(tools) = &self.cache.tools {
            call.add_page(tools);
            return self.reply_result(id, call.finish());
        }
        self.describes.insert(id_key(&id), call);
        let list = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"});
        self.dispatch_request(id, "tools/list".to_owned(), list)
            .await;
    }

    pub(super) async fn on_describe_page(&mut self, id: Value, mut call: DescribeCall, msg: Value) {
        let Some(result) = msg.get("result") else {
            return self.send_client(&msg);
        };
        let Some(cursor) = call.add_page(result) else {
            return self.reply_result(id, call.finish());
        };
        self.describes.insert(id_key(&id), call);
        let list = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {"cursor": cursor}});
        self.dispatch_request(id, "tools/list".to_owned(), list)
            .await;
    }

    pub(super) fn store_tools(&mut self, result: &Value) {
        let single_page = result.get("nextCursor").is_none_or(Value::is_null);
        let tools = single_page.then(|| result.clone());
        if self.cache.tools != tools {
            self.cache.tools = tools;
            self.cache.save(self.cfg.cache_path.as_ref());
        }
    }

    pub(super) async fn on_replayed_init(&mut self, msg: Value) {
        let Some(result) = msg.get("result").filter(|r| r.is_object()).cloned() else {
            return self
                .fail_running("The MCP server refused initialize when GOAT started it.")
                .await;
        };
        let negotiated = self.negotiated.as_ref();
        if negotiated
            .and_then(|n| n.pointer("/serverInfo/version"))
            .and_then(Value::as_str)
            == Some("0.0.0-starting")
        {
            return self.on_grace_init_ready(msg).await;
        }
        let same_version = protocol_version(Some(&result)) == protocol_version(negotiated);
        let same_capabilities =
            result.get("capabilities") == negotiated.and_then(|n| n.get("capabilities"));
        if !same_version || !same_capabilities {
            // The client holds what was negotiated before; never forward against promises the server no longer
            // makes.
            Cache::remove(self.cfg.cache_path.as_ref());
            self.cache = Cache::default();
            let reason =
                "The MCP server changed its protocol version or capabilities since this session \
                          started; start a new session to use it."
                    .to_owned();
            self.poisoned = Some(reason.clone());
            return self.fail_running(&reason).await;
        }
        if self.cache.init.as_ref() != Some(&result) {
            self.cache.init = Some(result.clone());
            self.cache.save(self.cfg.cache_path.as_ref());
        }
        let send_initialized = self.client_initialized;
        let Some(running) = self.running.as_mut() else {
            return;
        };
        running.handshake_deadline = None;
        running.package_grace_deadline = None;
        running.package_grace_sent = false;
        let generation = running.generation;
        let queue = match std::mem::replace(&mut running.phase, Phase::Ready) {
            Phase::Starting { queue, .. } => queue,
            Phase::Ready => VecDeque::new(),
        };
        if send_initialized {
            running.initialized_sent = true;
            self.send_child(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        }
        for queued in queue {
            let method = queued
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let id = queued.get("id").filter(|v| !v.is_null()).cloned();
            match (method, id) {
                (Some(method), Some(id)) => self.forward_request(&id, &method, queued),
                _ => self.send_child(&queued),
            }
        }
        let has_tools = self
            .negotiated
            .as_ref()
            .and_then(|n| n.pointer("/capabilities/tools"))
            .is_some();
        if has_tools {
            self.send_child(&json!({
                "jsonrpc": "2.0",
                "id": format!("{PROXY_ID_PREFIX}tools:{generation}"),
                "method": "tools/list",
                "params": {},
            }));
        }
    }

    pub(super) fn on_tools_refresh(&mut self, msg: Value) {
        let Some(mut result) = msg.get("result").filter(|r| r.is_object()).cloned() else {
            return;
        };
        self.ingest(&mut result, true);
        self.store_tools(&result);
        let list_changed = self
            .negotiated
            .as_ref()
            .and_then(|n| n.pointer("/capabilities/tools/listChanged"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(served) = self.served_tools.as_ref()
            && *served != result
            && list_changed
        {
            self.served_tools = None;
            self.send_client(
                &json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}),
            );
        }
    }

    pub(super) fn emit_spool_event(
        &self,
        kind: &str,
        method: Option<&str>,
        uri: Option<&str>,
        payload: Value,
    ) {
        if let (Some(spool), Some(server_name)) = (
            self.cfg.events_spool.as_deref(),
            self.cfg.server_name.as_deref(),
        ) {
            crate::event_spool::append_event(spool, server_name, kind, method, uri, payload);
        }
    }

    fn finish_quarantined(&mut self) {
        self.retry_at = None;
        self.emit_spool_event(
            "server_state_changed",
            None,
            None,
            json!({ "state": "quarantined", "crashesInWindow": self.crash_timestamps.len() }),
        );
    }

    pub(super) fn record_failure(&mut self, ran_for: Option<Duration>) {
        let now_mono = Instant::now();
        let now_ms = now_epoch_ms();
        let window_ms = u64::try_from(self.cfg.crash_window.as_millis()).unwrap_or(u64::MAX);
        while let Some(&oldest) = self.crash_timestamps.front() {
            if now_ms.saturating_sub(oldest) >= window_ms {
                self.crash_timestamps.pop_front();
            } else {
                break;
            }
        }
        self.crash_timestamps.push_back(now_ms);
        if self.cfg.max_crashes > 0 && self.crash_timestamps.len() >= self.cfg.max_crashes {
            self.quarantined = Some(format!(
                "McpServerQuarantined: MCP server quarantined after {}/{} crashes within {}s; automatic restarts are disabled until manual restart.",
                self.crash_timestamps.len(),
                self.cfg.max_crashes,
                self.cfg.crash_window.as_secs(),
            ));
            save_quarantine_state(
                self.cfg.cache_path.as_ref(),
                self.cfg.crash_window,
                self.cfg.max_crashes,
                &mut self.crash_timestamps,
                &mut self.quarantined,
            );
            return self.finish_quarantined();
        }
        save_quarantine_state(
            self.cfg.cache_path.as_ref(),
            self.cfg.crash_window,
            self.cfg.max_crashes,
            &mut self.crash_timestamps,
            &mut self.quarantined,
        );
        if self.quarantined.is_some() {
            return self.finish_quarantined();
        }
        self.emit_spool_event(
            "server_state_changed",
            None,
            None,
            json!({ "state": "crashed", "crashesInWindow": self.crash_timestamps.len() }),
        );
        if ran_for.is_some_and(|d| d >= BACKOFF_RESET_AFTER) {
            self.failures = 0;
        }
        self.failures = self.failures.saturating_add(1);
        let factor = 1u32 << (self.failures - 1).min(16);
        let delay = self
            .cfg
            .backoff_base
            .saturating_mul(factor)
            .min(self.cfg.backoff_max);
        self.retry_at = Some(now_mono + delay);
    }

    pub(super) async fn on_server_gone(&mut self, generation: u64) {
        if self.running.as_ref().map(|r| r.generation) != Some(generation) {
            return;
        }
        self.fail_running(
            "The MCP server stopped unexpectedly; GOAT starts it again on the next call.",
        )
        .await;
    }

    /// Stops the current server and answers every open and queued request with `message`.
    pub(super) async fn fail_running(&mut self, message: &str) {
        let Some(running) = self.running.take() else {
            return;
        };
        let ran_for = matches!(running.phase, Phase::Ready).then(|| running.started_at.elapsed());
        let queued: Vec<Value> = match &running.phase {
            Phase::Starting { queue, .. } => queue
                .iter()
                .filter_map(|m| m.get("id").filter(|v| !v.is_null()).cloned())
                .collect(),
            Phase::Ready => Vec::new(),
        };
        stop_process(running, self.cfg.stop_grace).await;
        if self.poisoned.is_none() {
            self.record_failure(ran_for);
        }
        self.server_pending.clear();
        self.describes.clear();
        self.grace_replied_ids.clear();
        let mut open: Vec<Value> = Vec::new();
        for (key, req) in self.inflight.drain() {
            if req.cancelled_at.is_none()
                && let Ok(id) = serde_json::from_str::<Value>(&key)
            {
                open.push(id);
            }
        }
        if let Some(key) = self.pending_client_init.take()
            && let Ok(id) = serde_json::from_str::<Value>(&key)
            && !open.contains(&id)
        {
            open.push(id);
        }
        for id in open.into_iter().chain(queued) {
            self.reply_error(id, INTERNAL_ERROR, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{LazyStdioConfig, run_lazy_stdio};
    use serde_json::{Value, json};
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    async fn read_json(lines: &mut tokio::io::Lines<BufReader<tokio::io::DuplexStream>>) -> Value {
        let s = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(&s).unwrap()
    }

    #[tokio::test]
    async fn first_run_npx_slow_start_replies_non_blockingly_and_keeps_download_alive() {
        let dir = tempfile::tempdir().unwrap();
        let gate_file = dir.path().join("download-done");
        let fake_npx = dir.path().join("npx");
        let script = format!(
            "#!/bin/sh\nwhile [ ! -f \"{}\" ]; do sleep 0.01; done\nwhile IFS= read -r line; do\n\
             case \"$line\" in\n\
             *'\"method\":\"initialize\"'*) id=$(printf '%s\\n' \"$line\" | sed -n 's/.*\"id\":\\([^,}}]*\\).*/\\1/p'); \
             printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{{\"tools\":{{}}}},\"serverInfo\":{{\"name\":\"fake\",\"version\":\"1\"}}}}}}\\n' \"$id\" ;;\n\
             *'\"method\":\"tools/list\"'*) id=$(printf '%s\\n' \"$line\" | sed -n 's/.*\"id\":\\([^,}}]*\\).*/\\1/p'); \
             printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{{\"tools\":[{{\"name\":\"echo\",\"inputSchema\":{{\"type\":\"object\"}}}}]}}}}\\n' \"$id\" ;;\n\
             *'\"method\":\"tools/call\"'*) id=$(printf '%s\\n' \"$line\" | sed -n 's/.*\"id\":\\([^,}}]*\\).*/\\1/p'); \
             printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"ready-ok\"}}],\"isError\":false}}}}\\n' \"$id\" ;;\n\
             esac\ndone\n",
            gate_file.display()
        );
        std::fs::write(&fake_npx, script).unwrap();
        std::fs::set_permissions(&fake_npx, std::fs::Permissions::from_mode(0o755)).unwrap();

        // True cold first run: NO preloaded cache; initialize blocks on `gate_file` until grace fires.
        let mut cfg = LazyStdioConfig::new(
            fake_npx.into_os_string(),
            vec![OsString::from("-y")],
            std::path::PathBuf::from("/bin/sh"),
        );
        cfg.reaper_args = vec!["-c".into(), "printf R; cat >/dev/null".into()];
        cfg.cache_path = Some(dir.path().join("cache.json"));
        cfg.start_timeout = Duration::from_secs(15);
        cfg.package_startup_grace = Duration::from_millis(150);
        cfg.server_name = Some("pkg-demo".into());
        cfg.events_spool = Some(dir.path().join("events.jsonl"));

        let (mut cw, pr) = tokio::io::duplex(64 * 1024);
        let (pw, cr) = tokio::io::duplex(64 * 1024);
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = run_lazy_stdio(cfg, pr, pw, async {
                let _ = stop_rx.await;
            })
            .await;
        });

        let mut lines = BufReader::new(cr).lines();
        let init_p = json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}});
        cw.write_all(
            format!(
                "{}\n",
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":init_p})
            )
            .as_bytes(),
        )
        .await
        .unwrap();

        let (mut saw_notice, mut init_grace) = (false, None);
        for _ in 0..4 {
            let v = read_json(&mut lines).await;
            if v.get("method").and_then(Value::as_str) == Some("notifications/message") {
                saw_notice = true;
            } else if v.get("id") == Some(&json!(1)) {
                init_grace = Some(v);
                break;
            }
        }
        assert!(
            saw_notice
                && init_grace.unwrap()["result"]["serverInfo"]["version"] == "0.0.0-starting"
        );

        // During background download: tools/list returns empty immediately, tools/call returns starting grace.
        for msg in [
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{}}}),
        ] {
            cw.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
        }
        assert_eq!(read_json(&mut lines).await["result"]["tools"], json!([]));
        let g = read_json(&mut lines).await;
        assert_eq!(
            (&g["id"], &g["result"]["structuredContent"]["status"]),
            (&json!(3), &json!("starting"))
        );

        // Release fake package download: warm child emits list_changed and serves calls (even reusing id=3).
        std::fs::write(&gate_file, b"ok").unwrap();
        assert_eq!(
            read_json(&mut lines).await["method"],
            "notifications/tools/list_changed"
        );
        let call = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{}}});
        cw.write_all(format!("{call}\n").as_bytes()).await.unwrap();
        let ready = read_json(&mut lines).await;
        assert_eq!(
            (&ready["id"], &ready["result"]["content"][0]["text"]),
            (&json!(3), &json!("ready-ok"))
        );

        let _ = stop_tx.send(());
        drop(cw);
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }
}
