use super::*;

mod channel_tools;
mod code_mode;
mod host_parity;
mod operation;
mod pr_create;
mod registry_contract;
mod slack_tiers;
mod status_batch;
mod tasks_protocol;
mod tool_listing;
mod vault_fence;
use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId, ThreadKind};
use goat2_host_ports::mcp::goat_apps;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Fake {
    calls: AtomicUsize,
    screen_calls: std::sync::Mutex<Vec<(api::Caller, goat2_contracts::ScreenRunRequest)>>,
    caller_calls: AtomicUsize,
    routes: std::sync::Mutex<Vec<&'static str>>,
    /// The reads of a thread named "batch-..." that reached the host: caller, thread and host.
    status_reads: std::sync::Mutex<Vec<(String, String, Option<String>)>>,
    create_result: std::sync::Mutex<Option<SurfaceResult>>,
    deny_create: std::sync::atomic::AtomicBool,
    provider_searches: std::sync::Mutex<Vec<Option<String>>>,
    /// MCP calls the router holds as busy now ([McpHost::call_busy]), and that count as seen
    /// inside each provider.list.
    busy: Arc<AtomicUsize>,
    busy_in_provider_list: std::sync::Mutex<Vec<usize>>,
    remove_outcome: std::sync::atomic::AtomicUsize,
    merge_source: std::sync::Mutex<Option<ThreadId>>,
    /// queued_run.start calls that reached the host.
    starts: AtomicUsize,
    /// Some: keyed outcomes are kept under this dir (as the host's data dir).
    dir: Option<std::path::PathBuf>,
    /// Some: the host's own keyed store, asked on every keyed call (as Host::keys).
    keys: std::sync::Mutex<Option<keys::KeysHandle>>,
    /// thread.start settles its own key (as a P5-M operation producer would).
    settles_own: bool,
    gate: tokio::sync::Notify,
    deny_organize: std::sync::atomic::AtomicBool,
    deny_workspace_write: std::sync::atomic::AtomicBool,
    control_write_needs_human: std::sync::atomic::AtomicBool,
    control_write_auth_calls: AtomicUsize,
    parent_is_worker: std::sync::atomic::AtomicBool,
    /// The callers' run is their second one.
    later_run: std::sync::atomic::AtomicBool,
    block_organize: std::sync::atomic::AtomicBool,
    organize_started: tokio::sync::Notify,
    handoffs: std::sync::Mutex<HashMap<String, api::HandoffObservation>>,
    large_write_receipt: std::sync::atomic::AtomicBool,
    large_read_response: std::sync::atomic::AtomicBool,
    history_read_delay_ms: std::sync::atomic::AtomicU64,
    history_in_flight: AtomicUsize,
    history_max_in_flight: AtomicUsize,
    /// The Pool brain refuses the bot (as a stale or unconfirmed fence would).
    brain_fenced: std::sync::atomic::AtomicBool,
    /// Paths the router asked the brain fence for.
    brain_asks: std::sync::Mutex<Vec<String>>,
    /// Some(n): the brain fence passes n more bot asks, then refuses (the brain moved mid-call).
    brain_passes_left: std::sync::Mutex<Option<usize>>,
    /// The brain deadline the host gives a gated bot call.
    brain_deadline_given: std::sync::Mutex<Option<goat2_host_ports::brain_deadline::BrainDeadline>>,
    /// The call deadline terminal.write saw inside its handler.
    terminal_saw_deadline:
        std::sync::Mutex<Vec<Option<goat2_host_ports::brain_deadline::BrainDeadline>>>,
    /// Optional outside-client token grants accepted by `Fake::grant`.
    outside_tokens: std::sync::Mutex<HashMap<String, crate::auth::ClientTokenGrant>>,
    /// Outside-client token IDs revoked after initial admission.
    revoked_outside_tokens: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Optional canned response for `thread_replies_read`.
    replies_read_response: std::sync::Mutex<Option<SurfaceResult>>,
    /// Path and arguments of each result that was screened.
    screened: std::sync::Mutex<Vec<(String, Value)>>,
    /// Senders created by `thread_replies_watch`, so tests can emit updates and verify drop cleanup.
    replies_watch_senders: std::sync::Mutex<Vec<tokio::sync::mpsc::Sender<()>>>,
    /// What the host's Slack connection turns on (default: not connected).
    slack_gate: std::sync::Mutex<goat2_contracts::SlackToolGate>,
    /// `slack.*` paths that reached the host.
    slack_calls: std::sync::Mutex<Vec<String>>,
    /// What the host's Discord connections turn on (default: none connected).
    discord_gate: std::sync::Mutex<goat2_contracts::DiscordToolGate>,
    /// `discord.*` paths that reached the host.
    discord_calls: std::sync::Mutex<Vec<String>>,
    channel_selection: AtomicUsize,
    deny_channel_action: std::sync::atomic::AtomicBool,
    /// What the host's Telegram connections turn on (default: none connected).
    telegram_gate: std::sync::Mutex<goat2_contracts::TelegramToolGate>,
    /// `telegram.*` paths that reached the host.
    telegram_calls: std::sync::Mutex<Vec<String>>,
    /// Computer use, agent browser access and agent device access are all off on this host.
    screen_surfaces_off: std::sync::atomic::AtomicBool,
    /// Times the media gate asked for the asset service (each one may probe the media CLIs).
    media_gate_lookups: AtomicUsize,
    /// Optional task-protocol hooks for `tasks/*` tests.
    task_read_responses: std::sync::Mutex<HashMap<(String, String), SurfaceResult>>,
    task_list_responses: std::sync::Mutex<HashMap<String, SurfaceResult>>,
    task_cancel_responses: std::sync::Mutex<HashMap<(String, String), SurfaceResult>>,
    task_cancel_calls: std::sync::Mutex<Vec<(String, String)>>,
    plan_mode_threads: std::sync::Mutex<std::collections::HashSet<String>>,
    caller_plan_mode_threads: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl Fake {
    async fn track_history_read(&self) {
        let cur = self.history_in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.history_max_in_flight.fetch_max(cur, Ordering::SeqCst);
        let delay = self.history_read_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
        self.history_in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

include!("tests/fake_control.rs");
include!("tests/fake_sessions.rs");
include!("tests/http_dispatch.rs");
include!("tests/registry_examples.rs");
include!("tests/registry_schema.rs");
include!("tests/canonical_routes.rs");
include!("tests/keyed_outcomes.rs");
include!("tests/control_writes.rs");
include!("tests/thread_writes.rs");
include!("tests/result_limits.rs");
include!("tests/discovery.rs");
include!("tests/provider_limits.rs");
include!("tests/brain_and_mailbox.rs");
include!("tests/resources.rs");
