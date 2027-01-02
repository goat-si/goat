//! Argument types and decoders of the extra MCP paths (pull requests, review findings, computer
//! use, queues, SSH), moved from goat2-host `mcp/extra_dispatch.rs` (PART_HOT Wave 2
//! W2-ports). The router validates with them; the host handlers decode with them.

use goat2_contracts::{InputId, ThreadId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::SurfaceResult;

// ------------------------------------------------------------------ Typed Input Structs

/// `pull_request.link` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestLinkArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `pull_request.watch` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestWatchArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `pull_request.unwatch` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestUnwatchArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `pull_request.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestListArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub states: Option<Vec<String>>,
    #[serde(default)]
    pub cursor: Option<String>,
    /// `linked` (default): pull requests linked to the caller's threads. `search`: a bounded
    /// cross-repository forge search (docs/design/forge-cross-repo-search.md).
    #[serde(default)]
    pub scope: Option<String>,
    /// Search only: `involved` (default), `authored`, `review-requested`, `assigned` or `all`.
    #[serde(default)]
    pub relation: Option<String>,
    /// Search only: free text, matched as one phrase.
    #[serde(default)]
    pub query: Option<String>,
    /// Search only: `owner/name` repositories (any of them).
    #[serde(default)]
    pub repositories: Option<Vec<String>>,
    /// Search only: organization logins (any of them).
    #[serde(default)]
    pub organizations: Option<Vec<String>>,
    /// Search only: forge host, default `github.com`.
    #[serde(default)]
    pub host: Option<String>,
    /// Search only: page size, default 20, at most 50.
    #[serde(default)]
    pub limit: Option<u8>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine. Named
    /// `machine` here because `host` is the forge host of `scope: "search"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

/// `pull_request.read` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReadArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub number: Option<u64>,
    #[serde(default)]
    pub repository: Option<String>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `pull_request.checks` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestChecksArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub number: Option<u64>,
    #[serde(default)]
    pub repository: Option<String>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `pull_request.activity` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestActivityArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub number: Option<u64>,
    #[serde(default)]
    pub repository: Option<String>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `review_findings.export` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewFindingsExportArgs {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

/// `computer_use.request` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputerUseRequestArgs {
    pub purpose: String,
    #[serde(default)]
    pub apps: Option<Vec<String>>,
    #[serde(default)]
    pub foreground: Option<bool>,
    #[serde(default)]
    pub minutes: Option<u64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `computer_use.update` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputerUseUpdateArgs {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub apps: Option<Vec<String>>,
    #[serde(default)]
    pub revoke_apps: Option<Vec<String>>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `browser.export_state` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserExportStateArgs {
    pub tab_id: String,
    #[serde(default)]
    pub consent_id: Option<String>,
    #[serde(default)]
    pub origins: Option<Vec<String>>,
    #[serde(default)]
    pub include_cookies: Option<bool>,
    #[serde(default)]
    pub include_storage: Option<bool>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

/// AEAD-sealed envelope shape accepted by `browser.import_state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserSealedStateEnvelopeArgs {
    pub schema_version: u32,
    pub key_id: String,
    pub origins: Vec<String>,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

/// `browser.import_state` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserImportStateArgs {
    pub tab_id: String,
    #[serde(default)]
    pub consent_id: Option<String>,
    #[serde(default)]
    pub origins: Option<Vec<String>>,
    #[serde(default)]
    pub include_cookies: Option<bool>,
    #[serde(default)]
    pub include_storage: Option<bool>,
    #[serde(default)]
    pub state_handle: Option<String>,
    #[serde(default)]
    pub sealed_state: Option<BrowserSealedStateEnvelopeArgs>,
    #[serde(default)]
    pub navigate_url: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    pub client_request_id: String,
}

/// `queue.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueListArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `queue.read` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueReadArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub queued_run_id: InputId,
}

/// `queue.edit` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueEditArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub queued_run_id: InputId,
    pub text: String,
    #[serde(default)]
    pub expected_queue_revision: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `queue.cancel` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueCancelArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub queued_run_id: InputId,
    #[serde(default)]
    pub expected_queue_revision: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `queue.reorder` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueReorderArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default)]
    pub queued_run_id: Option<InputId>,
    #[serde(default)]
    pub before_run_id: Option<InputId>,
    #[serde(default)]
    pub queued_run_ids: Option<Vec<InputId>>,
    #[serde(default)]
    pub expected_queue_revision: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `queue.resume` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueResumeArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default)]
    pub expected_queue_revision: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `queue.hold` / `thread.queue.hold` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueHoldArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// `true` (default when omitted) holds the queue; `false` releases the hold.
    #[serde(default)]
    pub held: Option<bool>,
    #[serde(default)]
    pub expected_queue_revision: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `goal.pause` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoalPauseArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `goal.resume` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoalResumeArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `thread.side_chat.create` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSideChatCreateArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `thread.pre_compact_fork` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadPreCompactForkArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub force: Option<bool>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `ssh.thread_launch` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshThreadLaunchArgs {
    pub host: String,
    pub cwd: String,
    pub title: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
    /// What this work is for (S1b), as on `thread.launch`: only a bot's thread may set it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "goat2_contracts::serde_util::present_nonnull"
    )]
    pub bot_work_kind: Option<goat2_contracts::BotWorkKindKnown>,
}

/// `ssh.host_list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostListArgs {}

/// `ssh.host_status` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostStatusArgs {
    pub host: String,
}

/// `ssh.host_add` (and `connection.add_ssh`) arguments: an SSH alias or an address. There is no
/// `trustToken`: an agent never approves a host key, so an argument naming one is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostAddArgs {
    pub host: String,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    pub client_request_id: String,
}

/// `ssh.host_forget` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostForgetArgs {
    pub alias: String,
    pub client_request_id: String,
}

/// `ssh.host_prepare` arguments.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostPrepareArgs {
    pub host: String,
    #[serde(default)]
    pub archive: Option<String>,
    #[serde(default)]
    pub binary: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub data_dir: Option<String>,
    #[serde(default)]
    pub join_code: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub force_upgrade: Option<bool>,
    pub client_request_id: String,
}

impl std::fmt::Debug for SshHostPrepareArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshHostPrepareArgs")
            .field("host", &self.host)
            .field("archive", &self.archive)
            .field("binary", &self.binary)
            .field("sha256", &self.sha256)
            .field("base_url", &self.base_url)
            .field("version", &self.version)
            .field("data_dir", &self.data_dir)
            .field("join_code", &self.join_code.as_ref().map(|_| "[REDACTED]"))
            .field("port", &self.port)
            .field("force_upgrade", &self.force_upgrade)
            .field("client_request_id", &self.client_request_id)
            .finish()
    }
}

// ------------------------------------------------------------------ Background Processes

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessRunArgs {
    /// Shell command to execute asynchronously in the host.
    pub command: String,
    /// Optional working directory (defaults to the calling thread's workspace cwd; relative paths
    /// resolve against it).
    #[serde(default)]
    pub cwd: Option<String>,
    /// Short human-readable description shown in thread status and wake notices.
    #[serde(default)]
    pub label: Option<String>,
    /// Optional short synchronous wait window before detaching (0..=30000 ms; default 0).
    #[serde(default)]
    pub wait_ms: Option<u64>,
    /// Maximum runtime before the host terminates the process (completion: default 30m / max 2h;
    /// monitor: default 5m / max 30m).
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// `"completion"` (default): single wake on exit/timeout; `"monitor"`: coalesced wakes on
    /// matching stdout lines plus terminal exit wake.
    #[serde(default)]
    pub mode: crate::process_bg::ProcessMode,
    /// Optional substring filter for `monitor` mode; omitted matches every non-empty stdout line.
    #[serde(default)]
    pub match_pattern: Option<String>,
    /// `"followup"` (default) or `"steer"` (inject mid-turn if the thread is active).
    #[serde(default)]
    pub wake_mode: crate::process_bg::ProcessWakeMode,
    /// Idempotency key: retrying with the same key returns the existing process handle.
    pub client_request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessReadArgs {
    pub process_id: String,
    #[serde(default)]
    pub tail_bytes: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessListArgs {
    #[serde(default)]
    pub include_ended: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessStopArgs {
    pub process_id: String,
    pub client_request_id: String,
}

// ------------------------------------------------------------------ Project servers

// None of them can keep a server running: that is a person's choice in GOAT's window.

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerStartArgs {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub client_request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerListArgs {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerOpenArgs {
    pub server_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerLogsArgs {
    pub server_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_bytes: Option<u32>,
}

/// server.restart and server.stop.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerWriteArgs {
    pub server_id: String,
    pub client_request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerStopAllArgs {
    pub client_request_id: String,
}

// ------------------------------------------------------------------ Router Entrypoints

pub fn check_decode<T: DeserializeOwned>(args: &Value) -> Result<(), serde_json::Error> {
    serde_json::from_value::<T>(args.clone()).map(|_| ())
}

pub fn decode_arg<T: DeserializeOwned>(
    args: Value,
    entry: &Value,
) -> Result<T, Box<SurfaceResult>> {
    serde_json::from_value::<T>(args)
        .map_err(|err| Box::new(super::invalid(entry, err.to_string())))
}

/// Paths handled by `extra_dispatch` (or `task.cancel`) whose write capabilities must be gated
/// behind explicit person approval when the calling thread is in `RuntimeMode::ApprovalRequired`
/// (or `RuntimeMode::Unknown(_)`).
pub fn is_approval_gated_write_path(path: &str) -> bool {
    matches!(
        path,
        "pull_request.link"
            | "pull_request.action"
            | "pull_request.create"
            | "queue.edit"
            | "thread.queue.edit"
            | "queue.cancel"
            | "thread.queue.cancel"
            | "queue.reorder"
            | "thread.queue.reorder"
            | "queue.resume"
            | "queue.hold"
            | "thread.queue.hold"
            | "goal.pause"
            | "goal.resume"
            | "thread.side_chat.create"
            | "thread.pre_compact_fork"
            | "review_findings.record"
            | "task.cancel"
            | "ssh.host_prepare"
            | "process.run"
            | "process.stop"
            | "server.start"
            | "server.restart"
            | "server.stop"
            | "server.stop_all"
            | super::goat_apps::MANAGE
    ) || super::cloud::is_write(path)
}
