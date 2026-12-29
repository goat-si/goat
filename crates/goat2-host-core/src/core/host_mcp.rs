//! MCP grants, Code Mode probes, reply inboxes and mailboxes, cell recovery, MCP servers and
//! telemetry, and the keyed-record store, held once as `Inner.mcp` (PART_HOT W4 A4).

use super::*;
use goat2_host_ports::mcp::aside_turns::{AsideTurnLease, AsideTurns};

/// MCP state, held once as `Inner.mcp` (PART_HOT W4 A4). The fields and their five locks
/// (`tokens`, `turn_code_task_counts`, `reply_inbox`, `keys`, `keys_refusal`) are private to
/// this module: only the grant, turn counter and reply inbox methods below and [Host::keys] take
/// them. The rest of the crate goes through the accessors.
pub struct McpState {
    mcp_url: OnceLock<String>,
    agent_mcp_url: OnceLock<String>,
    tokens: Mutex<HashMap<String, McpGrant>>,
    aside_turns: Arc<AsideTurns>,
    /// Opt-in Remote MCP Connect (`mcp.trygoat.ai`) controller and outbound WS bridge.
    remote_mcp: Arc<remote_mcp_tunnel::RemoteMcpController>,
    /// 2-layer capability probe & frozen `tools/list` decisions per `(thread_id, process_generation)`.
    code_mode_probes: Arc<crate::mcp::code_mode::CodeModeProbeStore>,
    /// Per-turn shared `goat.task` counters enforcing `CODE_TASKS_PER_TURN_MAX` (8).
    turn_code_task_counts: Mutex<HashMap<ThreadId, Arc<std::sync::atomic::AtomicU32>>>,
    /// Outside MCP clients' reply inboxes (lane goat2_mcp_reply_delivery S3), on the clock started at
    /// [Self::reply_inbox_clock]; its delivery ids carry an epoch chosen at each start.
    reply_inbox: Mutex<crate::api::ReplyInbox>,
    reply_inbox_clock: Instant,
    /// Durable per-session external MCP bidirectional mailboxes (`<data_dir>/external_mailboxes.sqlite`).
    external_mailboxes: Arc<external_mailbox::ExternalMailboxStore>,
    /// Live hydration and FIFO recovery for `goat_run` and `goat_screen_run` timeline rows.
    cell_recovery: crate::mcp::cell_recover::CellRecovery,
    /// External MCP server secret store (`<dataDir>/secrets`, W4-3), or why opening it failed.
    mcp_servers: Result<Arc<crate::mcp_servers::McpServerStore>, String>,
    /// The MCP OAuth broker and gateway (W4-5); None when its sealed store did not open.
    oauth: Option<Arc<goat2_host_mcp::oauth::McpOAuthBroker>>,
    connectors: Option<Arc<goat2_host_ports::connectors::ConnectorService>>,
    /// The thread boards (`<dataDir>/threads/<owner>/board/`), opened lazily per board.
    board: Arc<goat2_host_ports::board::HostBoardRuntime>,
    /// Per-server MCP telemetry (PERF-P0-09): sessions' servers, tool calls, and on request the
    /// servers' processes. Read-only; shown in the diagnostics snapshot.
    mcp_telemetry: Arc<crate::diagnostics::McpTelemetry>,
    /// The keyed-record store (`<dataDir>/mcp-keys/`), opened on first use and shared by the
    /// MCP router and the host's commands.
    keys: Mutex<Option<crate::mcp::keys::KeysHandle>>,
    /// The last reason the keys store was refused, so the host reports each reason once.
    keys_refusal: Mutex<Option<String>>,
    /// Threads whose cells may hold an answer that stays out of files ([Self::mark_private_cells]).
    private_cells: Mutex<std::collections::HashSet<ThreadId>>,
    /// Host-managed asynchronous background processes (`process.run` / `read` / `list` / `stop`).
    bg_processes: Arc<goat2_host_terminal::bg_process::BgProcessManager>,
    /// Outbound webhooks (B-07), fed board alerts by its listener on [Self::board]'s effect hub.
    outbound: Arc<crate::gateway::outbound_webhooks::OutboundWebhooks>,
}

impl McpState {
    pub(super) fn new(
        remote_mcp: Arc<remote_mcp_tunnel::RemoteMcpController>,
        external_mailboxes: Arc<external_mailbox::ExternalMailboxStore>,
        mcp_servers: Result<Arc<crate::mcp_servers::McpServerStore>, String>,
        oauth: Option<Arc<goat2_host_mcp::oauth::McpOAuthBroker>>,
        connectors: Option<Arc<goat2_host_ports::connectors::ConnectorService>>,
        board: Arc<goat2_host_ports::board::HostBoardRuntime>,
    ) -> Self {
        let outbound = Arc::<crate::gateway::outbound_webhooks::OutboundWebhooks>::default();
        let tap = goat2_host_ports::board::OutboundBoardAlerts(Arc::clone(&outbound));
        board.effects().register(Arc::new(tap));
        Self {
            outbound,
            mcp_url: OnceLock::new(),
            agent_mcp_url: OnceLock::new(),
            tokens: Mutex::new(HashMap::new()),
            aside_turns: Arc::default(),
            remote_mcp,
            code_mode_probes: Arc::new(crate::mcp::code_mode::CodeModeProbeStore::new()),
            turn_code_task_counts: Mutex::new(HashMap::new()),
            reply_inbox: Mutex::new(crate::api::ReplyInbox::new(
                uuid::Uuid::new_v4().simple().to_string()[..16].to_owned(),
            )),
            reply_inbox_clock: Instant::now(),
            external_mailboxes,
            cell_recovery: Default::default(),
            private_cells: Default::default(),
            mcp_servers,
            oauth,
            connectors,
            board,
            mcp_telemetry: Arc::new(crate::diagnostics::McpTelemetry::new()),
            keys: Mutex::new(None),
            keys_refusal: Mutex::new(None),
            bg_processes: Arc::new(goat2_host_terminal::bg_process::BgProcessManager::new()),
        }
    }

    pub(super) fn bg_processes(&self) -> &Arc<goat2_host_terminal::bg_process::BgProcessManager> {
        &self.bg_processes
    }
    pub fn connectors(&self) -> Option<&Arc<goat2_host_ports::connectors::ConnectorService>> {
        self.connectors.as_ref()
    }
    pub fn board(&self) -> &Arc<goat2_host_ports::board::HostBoardRuntime> {
        &self.board
    }

    /// This host's MCP endpoint URL, set once when the server starts.
    pub(super) fn mcp_url(&self) -> &OnceLock<String> {
        &self.mcp_url
    }

    /// The MCP endpoint of agent sessions: the listener that serves only agents. Tests without one get the main one.
    pub(super) fn agent_mcp_url(&self) -> &str {
        let url = self.agent_mcp_url.get().or_else(|| self.mcp_url.get());
        url.map_or("", String::as_str)
    }

    pub(super) fn set_agent_mcp_url(&self, url: String) {
        let _ = self.agent_mcp_url.set(url);
    }

    /// Replaces the thread's MCP grants with `grant`, filed under `token`.
    pub(super) fn register_grant(&self, id: &ThreadId, token: String, grant: McpGrant) {
        let mut tokens = self.tokens.lock().expect("tokens");
        tokens.retain(|_, g| &g.thread_id != id);
        tokens.insert(token, grant);
    }

    /// Drops every MCP grant of the thread.
    pub(super) fn revoke_grants(&self, id: &ThreadId) {
        self.tokens
            .lock()
            .expect("tokens")
            .retain(|_, g| &g.thread_id != id);
        if let Some(oauth) = &self.oauth {
            oauth.revoke_thread(id.as_str());
        }
    }

    /// The grant filed under `token`, if any.
    pub fn grant(&self, token: &str) -> Option<McpGrant> {
        let tokens = self.tokens.lock().expect("tokens");
        // Scan all registered tokens without short-circuiting so map position does not leak via timing.
        let mut matched: Option<McpGrant> = None;
        for (expected, grant) in tokens.iter() {
            if crate::util::token_eq(token, expected) {
                matched = Some(grant.clone());
            }
        }
        matched
    }

    pub fn aside_turns(&self) -> &AsideTurns {
        &self.aside_turns
    }

    /// Notes a turn that is about to start with the thread's grant, when the thread's account `shares` it.
    pub(super) fn begin_aside_turn(
        &self,
        id: &ThreadId,
        run: &RunId,
        shares: impl FnOnce(&str) -> bool,
    ) -> Option<AsideTurnLease> {
        let tokens = self.tokens.lock().expect("tokens");
        let grant = tokens.values().find(|grant| &grant.thread_id == id)?;
        let shared = grant.provider_instance_id.as_deref().is_some_and(shares);
        shared.then(|| self.aside_turns.begin(run, grant.clone()))
    }

    /// The Remote MCP Connect controller.
    pub fn remote_mcp(&self) -> &Arc<remote_mcp_tunnel::RemoteMcpController> {
        &self.remote_mcp
    }

    /// Code Mode capability probes and frozen `tools/list` decisions.
    pub fn code_mode_probes(&self) -> &Arc<crate::mcp::code_mode::CodeModeProbeStore> {
        &self.code_mode_probes
    }

    /// The thread's shared `goat.task` counter for its current turn.
    pub fn turn_code_task_count(&self, thread_id: &ThreadId) -> Arc<std::sync::atomic::AtomicU32> {
        self.turn_code_task_counts
            .lock()
            .expect("turn_code_task_counts")
            .entry(thread_id.clone())
            .or_insert_with(|| std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)))
            .clone()
    }

    /// Forgets the thread's `goat.task` counter (its run finished).
    pub(super) fn end_turn_code_tasks(&self, id: &ThreadId) {
        self.turn_code_task_counts
            .lock()
            .expect("turn_code_task_counts")
            .remove(id);
    }

    /// Runs `f` on the outside MCP clients' reply inboxes while holding their lock (a poisoned
    /// lock is taken over, as every caller did).
    pub fn with_reply_inbox<R>(&self, f: impl FnOnce(&mut crate::api::ReplyInbox) -> R) -> R {
        let mut inbox = self.reply_inbox.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut inbox)
    }

    /// From now until this host stops, no cell answer of the thread goes to a file
    /// ([crate::api::McpHost::mark_private_cells]).
    pub fn mark_private_cells(&self, thread: &ThreadId) {
        self.private_cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(thread.clone());
    }

    pub fn has_private_cells(&self, thread: &ThreadId) -> bool {
        self.private_cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(thread)
    }

    /// The clock the reply inboxes run on.
    pub fn reply_inbox_clock(&self) -> &Instant {
        &self.reply_inbox_clock
    }

    /// Durable external MCP mailboxes.
    pub fn external_mailboxes(&self) -> &Arc<external_mailbox::ExternalMailboxStore> {
        &self.external_mailboxes
    }

    /// Live hydration and recovery of code and screen cell rows.
    pub fn cell_recovery(&self) -> &crate::mcp::cell_recover::CellRecovery {
        &self.cell_recovery
    }

    /// The external MCP server store, or why it could not be opened.
    pub fn mcp_servers(&self) -> &Result<Arc<crate::mcp_servers::McpServerStore>, String> {
        &self.mcp_servers
    }

    /// The MCP OAuth broker, when it opened.
    pub fn oauth(&self) -> Option<&Arc<goat2_host_mcp::oauth::McpOAuthBroker>> {
        self.oauth.as_ref()
    }

    /// The gateway session of a thread: the gateway shares the host MCP endpoint's origin.
    pub(crate) fn gateway_session<'a>(
        &'a self,
        thread_id: &'a ThreadId,
        spec_url: &'a str,
    ) -> goat2_host_mcp::oauth::GatewaySession<'a> {
        let mcp_url = if spec_url.is_empty() {
            self.agent_mcp_url()
        } else {
            spec_url
        };
        goat2_host_mcp::oauth::GatewaySession {
            thread_id: thread_id.as_str(),
            mcp_url,
        }
    }

    /// Per-server MCP telemetry.
    pub(super) fn mcp_telemetry(&self) -> &Arc<crate::diagnostics::McpTelemetry> {
        &self.mcp_telemetry
    }
}

impl Host {
    pub fn bg_processes(&self) -> &Arc<goat2_host_terminal::bg_process::BgProcessManager> {
        self.inner.mcp.bg_processes()
    }

    /// The host's thread boards: store, service and effect hub.
    pub fn board(&self) -> &Arc<goat2_host_ports::board::HostBoardRuntime> {
        self.inner.mcp.board()
    }

    /// This host's outbound webhooks (B-07); empty until the server starts them.
    pub fn outbound_webhooks(&self) -> &crate::gateway::outbound_webhooks::OutboundWebhooks {
        &self.inner.mcp.outbound
    }

    /// Starts them on this host's data dir and returns their subscription API, guarded by `token`.
    pub fn start_outbound_webhooks(&self, token: String) -> Result<axum::Router, String> {
        let data_dir = &self.inner.opts.data_dir;
        let outbound = self
            .outbound_webhooks()
            .start(data_dir, self.approval_values())?;
        Ok(crate::gateway::outbound_webhooks::router(outbound, token))
    }

    /// The host's keyed-record store: MCP keyed outcomes and the [crate::mcp::keys::KeyDomain]s
    /// (one file, one privacy check, one prune), opened on first use and kept for this host
    /// start; an open that failed is tried again on the next use.
    pub fn keys(&self) -> crate::mcp::keys::KeysHandle {
        use crate::mcp::keys::{Keys, KeysHandle, open_handle_explained};
        let mut cached = self.inner.mcp.keys.lock().expect("keys");
        // A store that could not be opened (no data dir yet, a passing filesystem error) is
        // tried again on the next use; until then keyed calls are refused (review P2).
        if let Some(handle) = cached
            .as_ref()
            .filter(|h| !matches!(h.0, Keys::Unavailable))
        {
            if let Some(store) = handle.durable() {
                store.ensure_pruning();
            }
            return handle.clone();
        }
        let (handle, refusal): (KeysHandle, _) =
            open_handle_explained(Some(self.inner.opts.data_dir.clone()));
        self.report_keys_refusal(refusal);
        *cached = Some(handle.clone());
        handle
    }

    /// Reports a refused keys store in the host's diagnostics log, once per reason (the store
    /// is tried again on every keyed call): keyed calls are refused until the person acts.
    fn report_keys_refusal(&self, refusal: Option<String>) {
        let mut last = self.inner.mcp.keys_refusal.lock().expect("keys refusal");
        let Some(reason) = refusal else {
            *last = None;
            return;
        };
        if last.as_deref() == Some(reason.as_str()) {
            return;
        }
        if let Some(diag) = self.diagnostics() {
            diag.host_log().record(
                crate::diagnostics::HostLogLevel::Warn,
                "mcp_keys",
                "keyed MCP calls are refused: the keyed-outcome store could not be opened privately",
                Some(serde_json::json!({ "reason": reason })),
            );
        }
        *last = Some(reason);
    }
}

#[cfg(test)]
#[path = "host_board_tests.rs"]
mod host_board_tests;
/// R2 P1: a keys store that is no longer private is refused, and the host says so once in its
/// diagnostics log with what the person can do (Windows: the permissions are what is checked).
/// Mounted here (file not moved) so it can close the private `keys` cache.
#[cfg(all(test, windows))]
#[path = "keys_status_tests.rs"]
mod keys_status_tests;
#[cfg(test)]
#[path = "mcp_oauth_reconcile_tests.rs"]
mod mcp_oauth_reconcile_tests;

#[cfg(any(test, feature = "test-support"))]
impl super::Host {
    pub fn test_upsert_mcp_server(
        &self,
        name: &str,
        input: goat2_contracts::McpServerInput,
    ) -> Result<(), String> {
        self.inner
            .mcp
            .mcp_servers()
            .as_ref()
            .map_err(|error| error.to_string())?
            .upsert(&self.inner.settings, name, input)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
#[path = "outbound_webhooks_tests.rs"]
mod outbound_webhooks_tests;
