//! The MCP-side arguments and grants of the host API (split from api.rs, PART_HOT Wave 0b).

mod bot;
mod machines_and_jobs;
mod tasks_and_requests;
mod threads;
mod workspace_and_providers;

use super::*;

pub use self::bot::*;
pub use self::machines_and_jobs::*;
pub use self::tasks_and_requests::*;
pub use self::threads::*;
pub use self::workspace_and_providers::*;

// ---------------------------------------------------------------- MCP

/// What an authenticated MCP bearer token stands for (per-thread token or external client token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpGrant {
    pub thread_id: ThreadId,
    pub process_generation: u64,
    pub host_generation: u64,
    /// Model selected when this grant was issued, if known.
    pub model_id: Option<String>,
    /// Bound when this process starts; only drivers with trustworthy approval identity may run cells.
    pub screen_capable: bool,
    /// Provider driver slug when known (e.g. `"antigravity"`, `"acpRegistry"`, `"codex"`),
    /// used to apply tighter outbound MCP payload caps for ACP/Antigravity callers and Code Mode
    /// capability probing.
    pub driver_kind: Option<String>,
    /// Provider instance identifier bound to this thread when the token was issued.
    pub provider_instance_id: Option<String>,
    /// Per-provider Code Mode setting (`auto` or `off`, default `auto`).
    pub code_mode_setting: goat2_contracts::ProviderCodeMode,
    /// What MCP `tools/list` shows this caller: [HostSettings::agent_tool_listing](goat2_contracts::HostSettings::agent_tool_listing)
    /// when the token was issued for an agent GOAT runs (fixed for that agent process, like Code
    /// Mode); `Core` for outside clients. Every tool stays callable by name either way.
    pub agent_tool_listing: goat2_contracts::AgentToolListing,
    /// External MCP client token grant when authenticated outside a GOAT thread (`None` for thread tokens).
    pub client: Option<crate::auth::ClientTokenGrant>,
    /// Set when an outside client acts as this thread for one Aside turn: what has to hold at each use of the grant.
    pub aside_turn: Option<AsideTurnRef>,
}

/// The Aside turn a thread's grant was handed out for, and the client token that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsideTurnRef {
    pub lease_id: u64,
    pub run_id: RunId,
    pub client_token_id: String,
}

/// What a call that named an Aside turn may act as.
#[derive(Debug)]
pub enum AsideTurnMatch {
    /// The turn's thread.
    Thread(Box<McpGrant>),
    /// The turn runs, but this client may not act as its thread. It stays an outside client.
    NotAllowed,
    /// No turn with this id runs now.
    NotRunning,
}

/// The cells `tools/list` shows Aside. The rest of its list is the one of every outside client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsideToolList {
    pub code_mode: bool,
}

impl McpGrant {
    /// Build an MCP grant for an authenticated external client token outside any GOAT thread.
    pub fn outside_client(client: crate::auth::ClientTokenGrant) -> Self {
        Self {
            thread_id: ThreadId::from(format!("client:{}", client.token_id)),
            process_generation: 0,
            host_generation: 0,
            model_id: None,
            screen_capable: false,
            driver_kind: None,
            provider_instance_id: None,
            code_mode_setting: goat2_contracts::ProviderCodeMode::Off,
            agent_tool_listing: goat2_contracts::AgentToolListing::Core,
            client: Some(client),
            aside_turn: None,
        }
    }
}

/// Ephemeral per-call context of an in-flight call (read or write) inside a `goat_run` code cell
/// propagated strictly via `tokio::task_local!` (`ACTIVE_CODE_CELL_CALL`) so approval gates
/// (`control::gate`, `grants`) can embed `CodeCellApprovalMeta` directly into `RequestOpened` and
/// restrict approval scope to 1-call-only `(lineage_id, step_index, fingerprint)`.
#[derive(Clone)]
pub struct ActiveCodeCellCall {
    pub cell_id: String,
    pub lineage_id: String,
    pub step_index: u32,
    pub path: String,
    pub fingerprint: String,
    pub call_line: Option<u32>,
    pub args_summary: Option<String>,
    pub completed_steps: Vec<goat2_contracts::CodeCellCompletedStep>,
    pub redacted_script: Arc<String>,
}

/// The caller of an MCP tool: the run active in the token's thread at call time.
/// Server-issued; never taken from tool arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub process_generation: u64,
    pub kind: ThreadKind,
}

/// `thread.start` / `goat_thread_start` input: lane C's [goat2_contracts::ThreadStartMcpInput]
/// (C5-41, v1 task.create). [thread_start_input] and [thread_start_target] build one with every
/// optional field absent, for struct-update syntax.
pub use goat2_contracts::{ThreadStartMcpInput, ThreadStartMcpOptions, ThreadStartMcpTarget};

/// A `thread.start` input with only the task set.
pub fn thread_start_input(task: impl Into<String>) -> ThreadStartMcpInput {
    ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        task: task.into(),
        title: None,
        cwd: None,
        model: None,
        target: None,
        runtime_mode: None,
        role: None,
        continue_from: None,
        isolation: None,
        mode: None,
        timeout_ms: None,
        client_request_id: None,
        machine: None,
        bot_work_kind: None,
        attachments: None,
    }
}

/// A `thread.start` target with every field absent.
pub fn thread_start_target() -> ThreadStartMcpTarget {
    ThreadStartMcpTarget {
        provider_instance_id: None,
        driver: None,
        model: None,
        options: None,
    }
}
