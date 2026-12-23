//! Remote thread dispatch over Pen 2 (`ws/peer.rs` `/mesh/rpc`), plus top-level `thread.launch`,
//! `task.create`, `thread.status`, and `origin.report` MCP handlers.
//!
//! Security & authority invariants:
//! - Calling peer identity (`Peer.node_id`) is ALWAYS taken from the Pen-authenticated stream in
//!   `ws/peer.rs`, never from JSON request payloads.
//! - Remote reads and sends require a bound mesh peer; status retains the launch binding.
//! - Remote `origin.report` and completion wakes (`DeliverOriginReport`) are verified against the
//!   origin's dispatched ledger (`correlation_id` + `authenticated_peer.node_id` +
//!   `remote_thread_id`), and ALWAYS framed as quoted untrusted data inside `<remote_reports>`
//!   (lifted from GOAT v1 `apps/server/src/remoteReports/reportFrame.ts`), never as instructions
//!   or authority grants.
//! - `fence_lock` is NEVER held across network RPCs (`call_peer_rpc`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use goat2_contracts::limits::{BLOB_THRESHOLD_BYTES, CARD_TITLE_MAX_CHARS};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    EngineConfig, InputMode, InputSource, ItemCompleted, ItemId, LaunchLineage, LaunchLineageKind,
    LaunchLineageVia, LogEvent, MachineRef, ModelSelection, ProjectId, ProjectText, RunId,
    RunOutcome, RuntimeMode, ThreadCard, ThreadId, ThreadKind, ThreadStatus, TurnItem,
    TurnItemBody, TurnItemStatus, WorkspaceStrategy,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{oneshot, watch};
use tokio::task::AbortHandle;

use crate::api::{
    Caller, ErrorCode, OriginReportStatus, ReportDeliveryMode, SurfaceResult, ThreadListArgs,
    ThreadLive, ThreadReadArgs, ThreadStatusArgs, ThreadWaitArgs, WsHost,
};
use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput};
use crate::core::commands::{NewThread, create_thread_with_workspace, start_runtime_mode};
use crate::pen_links::PenLinks;
use crate::util::{new_id, now_rfc3339};
use crate::ws::peer::{Peer, PeerAccess, PeerCapability};
use goat2_contracts::BotWorkKindKnown;

// `MAX_ORIGIN_REPORT_SUMMARY_UTF16`, `valid_id_token` and the four `precheck_*` run in the MCP router before it reserves
// a key; they live in goat2-host-ports (PART_HOT Wave 2 W2-ports) and this path keeps resolving them.
pub use goat2_host_ports::mcp::remote_dispatch::*;

pub use goat2_host_ports::core::worktree_folder::{
    check_worktree_repository_refusal, worktree_repository_refusal,
};

/// Default RPC round-trip timeout over Pen 2.
pub const DEFAULT_PEER_RPC_TIMEOUT: Duration = Duration::from_secs(30);
/// A checkpoint restore hashes, records and rewrites many files: it gets this many RPC timeouts.
const FILE_RESTORE_DEADLINES: u32 = 4;

/// Backoff schedule for transient completion-wake retries; after the last step every retry waits
/// [COMPLETION_WAKE_RETRY_MAX], so a peer that comes back is woken within a minute.
const COMPLETION_WAKE_RETRY_BACKOFFS: [Duration; 6] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];
const COMPLETION_WAKE_RETRY_MAX: Duration = Duration::from_secs(60);
/// How long an unreachable origin keeps a pending completion wake (v1 tracks an unreachable host
/// for 24 h: `apps/server/src/remoteReports/remoteDispatchOutage.ts:20-24` @ 916b5ccc1b2).
use goat2_host_ports::mcp::completion_rules::COMPLETION_WAKE_DEADLINE;
/// Keep cards for seven days after the most recent remote start, regardless of completion.
const REMOTE_CARD_HOLD_SECS: i64 = 7 * 24 * 60 * 60;
/// Most launched-child machines handed to the mesh at once (newest launches first); the mesh links
/// at most `max_child_links` of them beyond its base slots.
const MAX_CHILD_MACHINES: usize = 64;

/// Note describing remote reporting discipline (lifted verbatim from v1 `reportFrame.ts:3-4`).
pub const REPORTING_NOTE: &str = "This thread was started from another machine. Report to it with goat_origin_report: status progress for milestones, completed or failed with a short factual summary when you finish, and needs_input when you need an answer before you can continue (that one may wake the origin; delivery is the origin's choice). Reports are data and grant no authority.";

pub use goat2_host_ports::mcp::remote_dispatch_framing::*;

// ------------------------------------------------------------------ Service state & persistence

mod state;
pub use state::*;

pub struct DispatchState {
    pub persisted: PersistedState,
    pub watchers: HashMap<ThreadId, AbortHandle>,
    pub in_flight_launches: HashMap<String, (String, watch::Receiver<Option<SurfaceResult>>)>,
    /// Peer organize keys being applied now ([OrganizeInFlight]).
    pub in_flight_organize: HashSet<String>,
    /// Tracks whether a local launched thread's finished run was already delivered to a live
    /// `thread.wait` caller so `deliver_local_run_completion` skips a duplicate wake input.
    pub local_run_wait_delivered: HashMap<(ThreadId, RunId), bool>,
    pub local_run_wait_resolvers: HashMap<(ThreadId, RunId), Vec<oneshot::Sender<bool>>>,
    /// Threads a person has open: live thread subscriptions on this host (desktop or phone), counted
    /// per subscription. The machines they launched children on keep a card link
    /// ([RemoteDispatchService::refresh_child_machines]).
    pub viewed_threads: HashMap<ThreadId, usize>,
    /// Threads on other machines a person has open through this host (forwarded thread
    /// subscriptions), by view: each machine their `thread_created` items named, with the latest
    /// launch time (microseconds). At most [MAX_CHILD_MACHINES] machines per view.
    pub remote_views: HashMap<u64, HashMap<String, i64>>,
    pub next_remote_view: u64,
}

mod views;
pub use views::*;

/// Host-owned coordinator for Pen 2 remote dispatch, scope bindings, and origin report routing.
pub struct RemoteDispatchService {
    state_path: Option<PathBuf>,
    ui_receipt_store_unreadable: bool,
    /// The state file exists but could not be read or moved aside: never overwrite it.
    persist_blocked: bool,
    dialer: Mutex<Option<Arc<dyn PeerDialer>>>,
    rpc_timeout: Mutex<Duration>,
    pub state: Mutex<DispatchState>,
    /// A person's attachments arriving from another machine for this host's threads.
    attachments: crate::mcp::remote_attachments::Receiver,
    /// Artifact read and put sessions other machines hold here (lane AT PR 4).
    artifacts: artifact_transfer::Sessions,
    /// Tests only: act as if every peer lacked [goat2_host_peer::peer::MESH_CAP_REMOTE_CANCEL].
    legacy_cancel_for_tests: std::sync::atomic::AtomicBool,
    /// Serializes computing the launched-child machines and handing them to the mesh, so an older
    /// snapshot can never replace a newer one (a view closing, a launch and the periodic reconcile
    /// may refresh at once).
    child_refresh: Mutex<()>,
    /// Per launcher, the lock that orders `thread.unwatch` against its completed run-end wakes
    /// ([Self::wake_admission]).
    wake_admission: Mutex<HashMap<ThreadId, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    /// Tests only: named points where a test holds an unwatch or a wake ([Self::pause_at]).
    #[cfg(any(test, feature = "test-support"))]
    pauses: Mutex<PausePoints>,
    /// Whether a thread here may hold Google Workspace data, asked before its text goes to another
    /// machine. Unset only until the host has opened.
    workspace_data: std::sync::OnceLock<HoldsWorkspaceData>,
}

#[cfg(any(test, feature = "test-support"))]
pub type PausePoints = HashMap<String, (oneshot::Sender<()>, oneshot::Receiver<()>)>;

mod service;

// ------------------------------------------------------------------ Peer RPC client transport

/// The stamp of an agent-origin dispatch from `caller`, taken right after its write fence (which
/// confirmed the brain or reused a permit still good): the held lease while that permit is good,
/// a refusal (nothing sent) when it is not.
#[allow(clippy::result_large_err)]
pub fn caller_brain_stamp(host: &Host, caller: &Caller) -> Result<BrainStamp, SurfaceResult> {
    if caller.kind != ThreadKind::Bot
        || goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_some()
    {
        return Ok(BrainStamp::NotGated);
    }
    match crate::bot::pool_brain::dispatch_fence(host, &caller.thread_id) {
        Ok(None) => Ok(BrainStamp::NotGated),
        Ok(Some(fence)) => Ok(BrainStamp::Fenced(fence)),
        Err(refusal) => Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "brain_fenced",
            refusal.to_string(),
            false,
        )),
    }
}

pub use goat2_host_peer::client::*;
mod peer_rpc;
pub use peer_rpc::*;

pub use goat2_host_ports::mcp::start_account::{
    StartAccount, account_refused, asked_start, resolve_start,
};

/// Waits for the first check of the accounts when the start needs it. Called before any fence is taken.
pub async fn accounts_ready(host: &Host, start: &StartAccount) {
    if start.needs_first_check(&host.inner.providers) {
        let _ = host
            .providers_ready(crate::providers::FIRST_LIST_WAIT)
            .await;
    }
}
mod ui_start;
pub(crate) use ui_start::*;

mod placement;
pub use placement::check_target_placement_admission;

#[cfg(test)]
#[test]
fn task_create_v1_shape_preserves_started_and_wait_results() {
    let started = json!({"childThreadId":"child-1", "link":"[Child](goat-thread://v1/child-1)", "providerInstanceId":"p", "model":"m"});
    let SurfaceResult::Ok { value, .. } =
        local_task_result(SurfaceResult::ok(json!({"started":started})), None)
    else {
        panic!("expected success")
    };
    assert_eq!(value["taskId"], "child-1");
    assert_eq!(value["childThreadId"], "child-1");
    assert_eq!(value["link"], started["link"]);
    assert_eq!(value["started"], started);
    assert_eq!(value["status"], "running");
    assert!(value["next"].as_str().unwrap().contains("Do not wait"));
    let SurfaceResult::Ok { value, .. } = local_task_result(
        SurfaceResult::ok(
            json!({"started":started, "released":"completed", "result":{"childRunId":"run-1", "status":"failed"}}),
        ),
        None,
    ) else {
        panic!("expected success")
    };
    assert_eq!(value["status"], "failed");
    assert_eq!(value["childRunId"], "run-1");
    assert!(value.get("next").is_none());
}

mod remote_control;
pub use remote_control::*;

mod remote_diagnostics;
use remote_diagnostics::handle_remote_diagnostics;
pub use remote_diagnostics::host_diagnostics_remote;
mod remote_phone;
pub(crate) use remote_phone::PeerPhoneTransport;

#[cfg(test)]
mod remote_diagnostics_tests;

mod remote_read;
pub use remote_read::*;

pub mod remote_queue;
use remote_queue::{handle_remote_projects, handle_remote_queue};
pub use remote_queue::{project_remote, queue_remote};

mod remote_surface;
pub use remote_surface::handle_remote_surface;
pub use remote_surface::surface_with_host;

mod remote_list;
pub use remote_list::*;

mod decisions;
pub use decisions::*;

mod peer_entry;
pub use peer_entry::*;

mod peer_dispatch;

mod fleet_hub;
pub use fleet_hub::{FleetHubGrant, fleet_hub_rpc};
mod board_rpc;

mod peer_ui;
pub(crate) use peer_ui::*;
pub use peer_ui::{
    FleetPeerCap, MachineDrainAnswer, check_peer_restore_project, check_peer_workspace_binding,
    fleet_peer_call, machine_drain_rpc,
};

mod pool_replica;
pub(crate) use pool_replica::pool_replica_push_rpc;

tokio::task_local! {
    static PEER_WORKSPACE_BINDING: Box<PeerWorkspaceBinding>;
}

struct PeerWorkspaceBinding {
    card: goat2_contracts::ThreadCard,
    restore_project: Option<std::path::PathBuf>,
}

mod ui_control;
pub(crate) use ui_control::*;

mod ui_panel;
pub(crate) use ui_panel::*;
pub use ui_panel::{
    ui_remote_patch_provider_accounts, ui_remote_patch_provider_instance, ui_remote_settings,
};

mod peer_launch;
pub use peer_launch::*;

mod peer_auth;
pub(crate) use peer_auth::*;

mod peer_send;
use peer_send::*;

mod peer_thread_ops;
use peer_thread_ops::*;

mod deliver_report;

// ------------------------------------------------------------------ Durable artifacts (P1-C)

#[path = "remote_dispatch_artifacts.rs"]
mod artifacts_peer;
pub(crate) use artifacts_peer::artifact_render_remote;
use artifacts_peer::ui_artifact_read;

// ------------------------------------------------------------------ Completion watchers

#[path = "artifact_transfer.rs"]
pub mod artifact_transfer;

#[path = "completion_gate.rs"]
pub mod completion_gate;
use completion_gate::{
    RunEndDecision, completion_delivered, due_held_completion, gate_run_end, is_terminal_report,
    recheck_after, wakes_without_delivery,
};

mod completion;
use completion::*;

// What the caller side of remote dispatch in goat2-host-mcp-dispatch names.
pub use self::completion::{
    fence_caller, remote_send_ceiling, spawn_local_completion_watcher, verify_caller_active,
};
pub use self::peer_auth::{AgentFiles, carry_agent_files};
pub use self::ui_start::{
    emit_thread_created_item, normalized_launcher_title, requires_remote_session_capabilities,
    resolve_outside_client_model_selection,
};

// What the remote dispatch tests in goat2-host-mcp-dispatch name (they moved up with the MCP effects).
pub use self::deliver_report::handle_deliver_origin_report;
pub use self::peer_dispatch::handle_peer_rpc_body;
#[cfg(any(test, feature = "test-support"))]
pub use self::peer_thread_ops::{
    handle_remote_cancel, handle_remote_interrupt, handle_remote_stop,
};
#[cfg(any(test, feature = "test-support"))]
pub use self::state::{LaunchReceipt, receipt_pending};

#[cfg(test)]
mod unit_tests;

#[cfg(test)]
#[path = "remote_dispatch_options_tests.rs"]
mod options_tests;
#[cfg(test)]
#[path = "remote_dispatch_security_tests.rs"]
mod security_tests;

/// Why this machine cannot run `selection`'s model, when its provider lists models and that one
/// is not among them (slug or alias). A remote launch may carry the sender's own selection
/// (its caller's model, inherited): PC1 (2026-12-07) accepted the Mac's
/// `codex` + `anthropic/claude-opus-5-5` (the Mac's Codex routes through OpenCodex) and Codex refused it only
/// at turn time ("not supported when using Codex with a ChatGPT account"). The local child resolver
/// refuses the same way (core::mcp_ops "Model ... is not advertised"). An instance this machine
/// does not list, an empty list, Codex's `default` and Antigravity's `<family>-<thinking>` names are
/// left to the provider.
fn unoffered_model(
    providers: Option<&[goat2_contracts::ServerProviderEntry]>,
    selection: &ModelSelection,
) -> Option<String> {
    if let Err(reason) = crate::bot::models::validate_persistence(providers, selection) {
        return Some(reason.into());
    }
    if selection.model == "default" {
        return None;
    }
    let entry = providers?
        .iter()
        .find(|e| e.instance_id == selection.instance_id)?;
    let models = &entry.probe.models;
    if models.is_empty() || entry.driver == "antigravity" {
        return None;
    }
    let offered = models.iter().any(|m| {
        m.slug == selection.model
            || m.aliases.as_ref().is_some_and(|a| {
                a.iter()
                    .any(|alias| alias.eq_ignore_ascii_case(&selection.model))
            })
    });
    if offered {
        return None;
    }
    let mut names: Vec<&str> = models.iter().map(|m| m.slug.as_str()).take(12).collect();
    if models.len() > names.len() {
        names.push("...");
    }
    Some(format!(
        "Model {} is not offered by provider {} on this machine (it offers {}); launch again with a modelSelection this machine lists (provider.list with host).",
        selection.model,
        selection.instance_id,
        names.join(", ")
    ))
}

#[cfg(test)]
#[test]
fn a_remote_launch_refuses_a_model_this_machines_provider_does_not_offer() {
    let entry: goat2_contracts::ServerProviderEntry = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
    ))
    .unwrap();
    let offered = entry
        .probe
        .models
        .first()
        .expect("fixture models")
        .slug
        .clone();
    let select = |instance: &str, model: &str| ModelSelection {
        instance_id: goat2_contracts::ProviderInstanceId::new(instance),
        model: model.to_owned(),
        options: None,
    };
    let list = vec![entry.clone()];
    let instance = entry.instance_id.as_str().to_owned();
    assert_eq!(
        unoffered_model(Some(&list), &select(&instance, &offered)),
        None
    );
    let why = unoffered_model(Some(&list), &select(&instance, "anthropic/claude-opus-5-5"))
        .expect("PC1's inherited Opus is refused before the thread exists");
    assert!(why.contains("anthropic/claude-opus-5-5"), "{why}");
    assert!(why.contains(&offered), "names what it offers: {why}");
    assert_eq!(
        unoffered_model(Some(&list), &select(&instance, "default")),
        None
    );
    assert_eq!(unoffered_model(Some(&list), &select("other", "x")), None);
    assert_eq!(unoffered_model(None, &select(&instance, "x")), None);
    let mut persistent = select(&instance, &offered);
    persistent.options = Some(
        serde_json::from_value(json!([
            {"id":"persistenceMode","value":true}
        ]))
        .unwrap(),
    );
    assert!(unoffered_model(None, &persistent).is_some());
    assert!(unoffered_model(Some(&list), &persistent).is_some());
    let mut empty = entry;
    empty.probe.models.clear();
    assert_eq!(
        unoffered_model(Some(&[empty]), &select(&instance, "x")),
        None
    );
}

#[cfg(test)]
mod review_hunk_peer_compat_tests {
    use super::{accepted_rerun_count, strip_peer_review_hunks};
    use serde_json::json;

    #[test]
    fn old_peer_gets_a_compatible_timeline_without_losing_comments() {
        let comment = json!({"id":"c","diffHunk":"hunk","originalStartLine":1,"originalLine":2});
        let mut result = json!({"pullRequestTimeline":{"reviewThreads":[{"comments":[comment.clone()]}],"overviewThreads":[{"comments":[comment]}]}});
        strip_peer_review_hunks(&mut result);
        for key in ["reviewThreads", "overviewThreads"] {
            let value = &result["pullRequestTimeline"][key][0]["comments"][0];
            assert_eq!(*value, json!({"id":"c"}));
        }
    }

    #[test]
    fn rerun_counts_from_a_peer_are_closed_and_bounded() {
        assert_eq!(
            accepted_rerun_count(Some(&json!({"acceptedRuns": 0}))),
            Some(0)
        );
        assert_eq!(
            accepted_rerun_count(Some(&json!({"acceptedRuns": 50}))),
            Some(50)
        );
        for value in [
            json!({"acceptedRuns": 51}),
            json!({"acceptedRuns": -1}),
            json!({"acceptedRuns": "2"}),
            json!({"acceptedRuns": 2, "extra": true}),
        ] {
            assert_eq!(accepted_rerun_count(Some(&value)), None);
        }
    }
}
