//! Host-backed MCP handlers and validation/dispatch routing for pull requests,
//! review findings, computer use, thread queues, SSH compatibility aliases, and
//! additional core paths (`decision.request`, `task.read`, `task.cancel`,
//! `thread.search`, `thread.unwatch`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use goat2_contracts::limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ApprovalDecision, ApprovalOption, ComputerUseApp, InputSource, ItemCompleted, ItemId, LogEvent,
    ProviderRequestKind, PullRequestState, PullRequestSummary, RequestId, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RequestResolved, ReviewDecision,
    ReviewEntryInput, ReviewFinding, ReviewFindingsRecordMcpInput, ReviewFindingsRecordMcpResult,
    ReviewId, ReviewOutcome, ReviewRecordedDecision, ReviewRecordedEntry, ReviewRecordedOutcome,
    ReviewSeverity, RunId, RuntimeMode, ThreadCard, ThreadId, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{
    self, Caller, ErrorCode, Handoff, MachineStatusArgs, McpHost, NextCall, SurfaceError,
    SurfaceResult, ThreadLaunchArgs, WsHost,
};
use crate::core::Host;
use crate::cua::approvals::{AppAnswer, is_excluded};
use crate::cua::desk::{
    always_allowed_apps_in, answer_of, person_started_in, request_id as cua_app_request_id,
    revoke_request_base as cua_revoke_request_base,
};
use crate::cua::engine::ApprovalDesk;
use crate::cua::manifest::app_key;
use crate::forge::host::ForgeHostError;

const PR_LINKS_FILE: &str = "pr-links.json";
const REVIEW_FINDINGS_DIR: &str = "review-findings";
const MAX_APPLIED_REVIEW_REQUESTS: usize = 256;
const MAX_CUA_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1_000;
const MAX_CUA_MINUTES: u64 = 24 * 60;
const PR_LIST_PAGE_SIZE: usize = 50;
const REVIEW_ROLE_PROMPT_PREFIX: &str = "Act as the review sub-agent for this task.";

// The typed argument structs, `check_decode` and `decode_arg` (and `is_approval_gated_write_path` below) live in
// goat2-host-ports (PART_HOT Wave 2 W2-ports): the router validates with them and the host handlers decode
// with them. This path keeps resolving them.
pub use goat2_host_ports::mcp::extra_dispatch::*;

#[path = "extra_dispatch_pr_search.rs"]
mod pr_search;
// The router half (`validate`, `dispatch`) lives in goat2-host-mcp (PART_HOT Wave 2 W2-mcp).
// goat2-host re-exports it beside this half at `goat2_host::mcp::extra_dispatch` (PART_HOT Wave 2 W2-core).

/// Box one async extra-dispatch handler on the heap so `handle_host` does not accumulate all
/// ~30 handler state machines on the caller's stack in debug builds.
#[inline(never)]
fn handle_host_boxed<'a>(
    host: &'a Host,
    caller: &'a Caller,
    path: &str,
    args: Value,
) -> Option<std::pin::Pin<Box<dyn std::future::Future<Output = SurfaceResult> + Send + 'a>>> {
    match path {
        "html.preview" => Some(Box::pin(handle_html_preview(host, caller, args))),
        "pull_request.link" => Some(Box::pin(handle_pr_link(host, caller, args))),
        "pull_request.list" => Some(Box::pin(handle_pr_list(host, caller, args))),
        "pull_request.watch" => Some(Box::pin(handle_pr_watch(host, caller, args))),
        "pull_request.unwatch" => Some(Box::pin(handle_pr_unwatch(host, caller, args))),
        "pull_request.read" => Some(Box::pin(handle_pr_detail(
            host,
            caller,
            args,
            PrDetailMode::Read,
        ))),
        "pull_request.checks" => Some(Box::pin(handle_pr_detail(
            host,
            caller,
            args,
            PrDetailMode::Checks,
        ))),
        "pull_request.activity" => Some(Box::pin(handle_pr_detail(
            host,
            caller,
            args,
            PrDetailMode::Activity,
        ))),
        "pull_request.create" => Some(Box::pin(pr_create::handle(host, caller, args))),
        "pull_request.action" => Some(Box::pin(handle_pr_action(host, caller, args))),
        "review_findings.record" => {
            Some(Box::pin(handle_review_findings_record(host, caller, args)))
        }
        "review_findings.export" => {
            Some(Box::pin(handle_review_findings_export(host, caller, args)))
        }
        "computer_use.request" => Some(Box::pin(handle_computer_use_request(host, caller, args))),
        "computer_use.update" => Some(Box::pin(handle_computer_use_update(host, caller, args))),
        "queue.hold" => Some(Box::pin(handle_queue_hold(host, caller, args))),
        "queue.edit" => Some(Box::pin(handle_queue_edit(host, caller, args))),
        "queue.cancel" => Some(Box::pin(handle_queue_cancel(host, caller, args))),
        "queue.reorder" => Some(Box::pin(handle_queue_reorder(host, caller, args))),
        "queue.resume" => Some(Box::pin(handle_queue_resume(host, caller, args))),
        "goal.pause" => Some(Box::pin(handle_goal_pause(host, caller, args))),
        "goal.resume" => Some(Box::pin(handle_goal_resume(host, caller, args))),
        "thread.side_chat.create" => {
            Some(Box::pin(handle_thread_side_chat_create(host, caller, args)))
        }
        "thread.pre_compact_fork" => {
            Some(Box::pin(handle_thread_pre_compact_fork(host, caller, args)))
        }
        "process.run" => Some(Box::pin(handle_process_run(host, caller, args))),
        "process.stop" => Some(Box::pin(handle_process_stop(host, caller, args))),
        "ssh.thread_launch" => Some(Box::pin(handle_ssh_thread_launch(host, caller, args))),
        "ssh.host_list" => Some(Box::pin(handle_ssh_host_list(host, caller, args))),
        "ssh.host_status" => Some(Box::pin(handle_ssh_host_status(host, caller, args))),
        "ssh.host_prepare" => Some(Box::pin(handle_ssh_host_prepare(host, caller, args))),
        "ssh.host_add" => Some(Box::pin(super::ssh_connect::handle_host_add(
            host, caller, args,
        ))),
        "ssh.host_forget" => Some(Box::pin(super::ssh_connect::handle_host_forget(
            host, caller, args,
        ))),
        "docs.search" => Some(Box::pin(super::docs::handle_search(host, caller, args))),
        "docs.read" => Some(Box::pin(super::docs::handle_read(host, caller, args))),
        "environment.read" => Some(Box::pin(super::environment::handle_read(
            host, caller, args,
        ))),
        p if goat2_host_ports::mcp::cloud::handles(p) => {
            let owned = p.to_owned();
            Some(Box::pin(async move {
                cloud::handle(host, caller, &owned, args).await
            }))
        }
        p if p.starts_with("server.") => {
            let owned = p.to_owned();
            Some(Box::pin(async move {
                server::handle(host, caller, &owned, args).await
            }))
        }
        p if board::handles(p) => {
            let owned = p.to_owned();
            Some(Box::pin(async move {
                board::handle(host, caller, &owned, args).await
            }))
        }
        p if goat2_host_ports::mcp::provider_lifecycle::handles(p) => {
            let owned = p.to_owned();
            Some(Box::pin(async move {
                super::provider_lifecycle::handle_host(host, caller, &owned, args)
                    .await
                    .unwrap_or_else(|| {
                        SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "not_supported",
                            format!("{owned} is not supported on this host"),
                            false,
                        )
                    })
            }))
        }
        p if goat2_host_ports::mcp::pen_pairing::handles(p) => {
            let owned = p.to_owned();
            Some(Box::pin(async move {
                super::pen_pairing::handle_host(host, caller, &owned, args)
                    .await
                    .unwrap_or_else(|| {
                        SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "not_supported",
                            format!("{owned} is not supported on this host"),
                            false,
                        )
                    })
            }))
        }
        _ => None,
    }
}

/// Real host-backed execution for all `pull_request.*`, `review_findings.*`,
/// `computer_use.*`, `queue.*`, and `ssh.*` MCP paths.
pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    if let Some(remote) = queue::queue_with_host(host, caller, path, &args).await {
        return Some(remote);
    }
    match path {
        "queue.list" => Some(handle_queue_list(host, caller, args)),
        "queue.read" => Some(handle_queue_read(host, caller, args)),
        "process.list" => Some(handle_process_list(host, caller, args)),
        "process.read" => Some(handle_process_read(host, caller, args)),
        _ => match handle_host_boxed(host, caller, path, args) {
            Some(fut) => Some(fut.await),
            None => None,
        },
    }
}

// ------------------------------------------------------------------ Extra-Write Approval Gate

#[derive(Debug, Clone)]
struct ExtraWritePolicy {
    scope: String,
    allow_session: bool,
    summary: String,
    detail: String,
    handoff_title: String,
}

mod write_policy;
pub(crate) use write_policy::*;
mod cloud;

// ------------------------------------------------------------------ Shared Helpers

fn file_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    goat2_host_kit::durable_fs::write_file_atomic(path, &bytes)
}

fn mcp_command_key(caller: &Caller, path: &str, id: &str) -> String {
    format!(
        "mcp_{}",
        crate::util::stable_id(&[caller.thread_id.as_str(), path, id])
    )
}

/// Resolve and authorize `opt_tid` (or the caller's own thread if omitted).
/// Allows the caller's own thread, a direct child, or a thread launched by the caller
/// (including persisted `card.launched_by` lineage across host restarts).
fn resolve_thread_target(
    host: &Host,
    caller: &Caller,
    opt_tid: Option<&ThreadId>,
) -> Result<ThreadCard, Box<SurfaceError>> {
    let tid = opt_tid.unwrap_or(&caller.thread_id);
    if tid == &caller.thread_id {
        return host.store().card(tid).ok_or_else(|| {
            Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "thread_not_found",
                format!("Thread '{tid}' was not found."),
                false,
            ))
        });
    }
    host.own_child_or_launch(caller, tid)
        .map_err(|result| match *result {
            SurfaceResult::Error { error } => Box::new(error),
            _ => unreachable!("ownership checks only return errors"),
        })
}

/// A queue write's target check before its approval: a thread on another machine (`host` naming a
/// peer, `threadId` required) is checked there; one here as [resolve_thread_target] checks it.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type
fn check_queue_target(
    host: &Host,
    caller: &Caller,
    thread: Option<&ThreadId>,
    on: Option<&str>,
) -> Result<(), SurfaceResult> {
    match crate::mcp::remote_dispatch::resolve_target_host(host, on)? {
        Some(_) if thread.is_some() => Ok(()),
        Some(_) => Err(invalid_params(
            "threadId is required for a queue on another machine",
        )),
        None => resolve_thread_target(host, caller, thread)
            .map(|_| ())
            .map_err(|err| SurfaceResult::from(*err)),
    }
}

fn owned_thread_ids(host: &Host, caller: &Caller) -> Vec<ThreadId> {
    let mut ids = vec![caller.thread_id.clone()];
    for card in host.store().cards() {
        if card.id == caller.thread_id {
            continue;
        }
        if host.is_owned_child_or_launch(&caller.thread_id, &card) {
            ids.push(card.id);
        }
    }
    ids
}

fn forge_error_to_surface(err: ForgeHostError) -> SurfaceResult {
    match err {
        ForgeHostError::InvalidRequest(msg) => invalid_params(msg),
        ForgeHostError::Precondition(msg) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "precondition_failed",
            msg,
            false,
        ),
        ForgeHostError::RetryablePrecondition(msg) => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "precondition_failed",
            msg,
            true,
        ),
        ForgeHostError::NotFound(msg) => {
            SurfaceResult::err(ErrorCode::NotFound, "pull_request_not_found", msg, false)
        }
        ForgeHostError::NotAllowed(msg) => {
            SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", msg, false)
        }
        ForgeHostError::Unavailable(msg) | ForgeHostError::Disabled(msg) => {
            SurfaceResult::err(ErrorCode::Unavailable, "forge_unavailable", msg, true)
        }
        ForgeHostError::RateLimited { .. } => SurfaceResult::err(
            ErrorCode::ResourceExhausted,
            "forge_rate_limited",
            "forge rate limit reached",
            true,
        ),
        ForgeHostError::Busy(msg) => {
            SurfaceResult::err(ErrorCode::ResourceExhausted, "forge_busy", msg, true)
        }
        ForgeHostError::Timeout(msg) => {
            SurfaceResult::err(ErrorCode::Timeout, "forge_timeout", msg, true)
        }
        ForgeHostError::Partial { message, .. } => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "partial_checkout",
            message,
            false,
        ),
        ForgeHostError::PartialRerunUnknown { accepted_runs } => SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "{accepted_runs} workflow runs were accepted before the outcome became unknown. Check the pull request before trying again."
            ),
            false,
        ),
        ForgeHostError::Failed(msg) => {
            SurfaceResult::err(ErrorCode::Internal, "forge_failed", msg, false)
        }
    }
}

mod pr_links;
pub(crate) use pr_links::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPrLink {
    thread_id: ThreadId,
    cwd: PathBuf,
    summary: PullRequestSummary,
    linked_at: String,
}

mod pr_action;
mod pr_create;
use pr_action::*;

// ------------------------------------------------------------------ Review Findings

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedReviewLedger {
    task_id: String,
    entries: Vec<ReviewRecordedEntry>,
    #[serde(default)]
    applied_requests: BTreeMap<String, Vec<ReviewEntryInput>>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    applied_request_order: VecDeque<String>,
    /// Entry id -> what its command evidence proved when it was recorded. Host-private.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    proofs: BTreeMap<String, ReviewProof>,
}

mod review_findings;
pub(crate) use review_findings::*;

mod cua_approvals;
use cua_approvals::*;

mod html_preview;
use html_preview::*;

#[cfg(test)]
#[test]
fn html_preview_budget_keeps_metadata_with_large_diagnostics() {
    use crate::html_render::browser_capture::{BrowserCapture, ConsoleMessage};
    let capture = BrowserCapture {
        png: String::new(),
        content_height: 5000,
        captured_height: 4000,
        console_message_count: 20,
        console_messages: (0..20)
            .map(|_| ConsoleMessage {
                level: "error".into(),
                text: "\\\"😀".repeat(500),
            })
            .collect(),
    };
    let missing: Vec<_> = (0..50)
        .map(|i| format!("/missing/{i}/{}", "x".repeat(300)))
        .collect();
    let value = preview_value(320, &capture, &missing);
    assert!(value.to_string().len() <= 5500);
    assert_eq!(value["contentHeight"], 5000);
    assert_eq!(value["width"], 320);
    assert_eq!(value["consoleMessageCount"], 20);
    assert!(!value["missingImages"].as_array().unwrap().is_empty());
    assert!(value["missingImagesOmitted"].as_u64().unwrap() > 0);
    let out = super::outbound::tool_result_with_cap(
        SurfaceResult::Ok {
            value,
            meta: None,
            images: vec![crate::screen::app_port::AppImage {
                image_ref: "html-preview".into(),
                mime_type: "image/png",
                bytes: vec![137, 80, 78, 71],
            }],
        },
        8192,
    )
    .unwrap();
    let content = serde_json::to_value(&out.content).unwrap();
    let parsed: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["value"]["width"], 320);
    assert_eq!(parsed["value"]["contentHeight"], 5000);
    assert_eq!(parsed["value"]["consoleMessageCount"], 20);
    assert!(parsed["value"]["missingImages"].is_array());
    assert_eq!(content[1]["type"], "image");
}

mod computer_use;
use computer_use::*;

mod queue;
use crate::core::queue_ops::{
    invalid_params, queue_effect, queue_view, validate_queue_reorder_args,
};
pub(crate) use queue::queue_with_host;
use queue::*;

mod goal_side_compact;
use goal_side_compact::*;

mod process;
use process::*;

mod server;

mod ssh;
pub(crate) use ssh::*;

mod board;

// ------------------------------------------------------------------ Tests

/// Host builders and thread starters for the tests below and for the extra_dispatch tests that drive the
/// MCP router (goat2-host-mcp's `Service`), which stay in goat2-host as `mcp::extra_dispatch::tests`
/// (PART_HOT Wave 2 W2-core).
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod process_and_async_ask_tests;

#[cfg(test)]
#[path = "extra_dispatch_pr_action_tests.rs"]
mod pr_action_tests;

#[cfg(test)]
#[path = "extra_dispatch_pr_watch_hold_tests.rs"]
mod pr_watch_hold_tests;

#[cfg(test)]
#[path = "extra_dispatch_pr_cwd_tests.rs"]
mod pr_cwd_tests;

#[cfg(test)]
#[path = "extra_dispatch_pr_create_tests.rs"]
mod pr_create_tests;

#[cfg(test)]
mod ssh_approval_tests;

#[cfg(test)]
mod cloud_tests;
