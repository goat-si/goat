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
    ApprovalDecision, ApprovalOption, ComputerUseApp, InputId, InputSource, ItemCompleted, ItemId,
    LogEvent, ProviderRequestKind, PullRequestState, PullRequestSummary, RequestId, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RequestResolved, ReviewDecision,
    ReviewEntryInput, ReviewFinding, ReviewFindingsRecordMcpInput, ReviewFindingsRecordMcpResult,
    ReviewId, ReviewOutcome, ReviewRecordedDecision, ReviewRecordedEntry, ReviewRecordedOutcome,
    ReviewSeverity, RunId, RuntimeMode, ThreadCard, ThreadId, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{
    self, Caller, Command, ErrorCode, Handoff, MachineStatusArgs, McpHost, NextCall, SurfaceError,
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

/// `queue.list` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueListArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
}

/// `queue.read` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueReadArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    pub queued_run_id: InputId,
}

/// `queue.edit` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueEditArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    pub queued_run_id: InputId,
    pub text: String,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `queue.cancel` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueCancelArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    pub queued_run_id: InputId,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `queue.reorder` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueReorderArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub queued_run_id: Option<InputId>,
    #[serde(default)]
    pub before_run_id: Option<InputId>,
    #[serde(default)]
    pub queued_run_ids: Option<Vec<InputId>>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `queue.resume` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueResumeArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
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

/// `remote_update.status` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteUpdateStatusArgs {
    #[serde(default)]
    pub target: Option<String>,
}

/// `remote_update.pre_stage` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteUpdatePreStageArgs {
    pub target: String,
    pub version: String,
    pub transfer_mode: crate::remote_update::TransferMode,
    pub staged_path: PathBuf,
    pub checksum_sha256: String,
    pub client_request_id: String,
}

/// `remote_update.apply_staged_restart` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteUpdateApplyStagedRestartArgs {
    pub target: String,
    pub expected_version: String,
    pub client_request_id: String,
}

/// `remote_update.rollback` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteUpdateRollbackArgs {
    pub target: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub client_request_id: String,
}

// ------------------------------------------------------------------ Router Entrypoints

fn check_decode<T: DeserializeOwned>(args: &Value) -> Result<(), serde_json::Error> {
    serde_json::from_value::<T>(args.clone()).map(|_| ())
}

fn decode_arg<T: DeserializeOwned>(args: Value, entry: &Value) -> Result<T, Box<SurfaceResult>> {
    serde_json::from_value::<T>(args)
        .map_err(|err| Box::new(super::invalid(entry, err.to_string())))
}

/// Validate arguments for all extra paths (Subagent A's 5 core paths + Subagent B's 20 paths).
/// Returns `None` if `path` is not handled by `extra_dispatch`.
pub(super) fn validate(path: &str, args: &Value) -> Option<Result<(), serde_json::Error>> {
    match path {
        "html.preview" => Some(check_decode::<crate::html_render::preview::PreviewArgs>(
            args,
        )),
        // Core extra paths
        "decision.request" => Some(check_decode::<api::DecisionRequestArgs>(args)),
        "task.read" => Some(check_decode::<api::TaskReadArgs>(args)),
        "task.cancel" => Some(check_decode::<api::TaskCancelArgs>(args)),
        "thread.search" => Some(check_decode::<api::ThreadSearchArgs>(args)),
        "thread.unwatch" => Some(check_decode::<api::ThreadUnwatchArgs>(args)),
        // Pull requests
        "pull_request.link" => Some(check_decode::<PullRequestLinkArgs>(args)),
        "pull_request.list" => Some(check_decode::<PullRequestListArgs>(args)),
        "pull_request.watch" => Some(check_decode::<PullRequestWatchArgs>(args)),
        "pull_request.unwatch" => Some(check_decode::<PullRequestUnwatchArgs>(args)),
        "pull_request.read" => Some(check_decode::<PullRequestReadArgs>(args)),
        "pull_request.checks" => Some(check_decode::<PullRequestChecksArgs>(args)),
        "pull_request.activity" => Some(check_decode::<PullRequestActivityArgs>(args)),
        // Review findings
        "review_findings.record" => Some(check_decode::<ReviewFindingsRecordMcpInput>(args)),
        "review_findings.export" => Some(check_decode::<ReviewFindingsExportArgs>(args)),
        // Computer use
        "computer_use.request" => Some(check_decode::<ComputerUseRequestArgs>(args)),
        "computer_use.update" => Some(check_decode::<ComputerUseUpdateArgs>(args)),
        // Queue
        "queue.list" => Some(check_decode::<QueueListArgs>(args)),
        "queue.read" => Some(check_decode::<QueueReadArgs>(args)),
        "queue.edit" => Some(check_decode::<QueueEditArgs>(args)),
        "queue.cancel" => Some(check_decode::<QueueCancelArgs>(args)),
        "queue.reorder" => Some(check_decode::<QueueReorderArgs>(args)),
        "queue.resume" => Some(check_decode::<QueueResumeArgs>(args)),
        // SSH compatibility
        "ssh.thread_launch" => Some(check_decode::<SshThreadLaunchArgs>(args)),
        "ssh.host_list" => Some(check_decode::<SshHostListArgs>(args)),
        "ssh.host_status" => Some(check_decode::<SshHostStatusArgs>(args)),
        "ssh.host_prepare" => Some(check_decode::<SshHostPrepareArgs>(args)),
        // Docs and environment inspection
        "docs.search" => Some(check_decode::<super::docs::DocsSearchArgs>(args)),
        "docs.read" => Some(check_decode::<super::docs::DocsReadArgs>(args)),
        "environment.read" => Some(check_decode::<super::environment::EnvironmentReadArgs>(
            args,
        )),
        // Remote update orchestration
        "remote_update.status" => Some(check_decode::<RemoteUpdateStatusArgs>(args)),
        "remote_update.pre_stage" => Some(check_decode::<RemoteUpdatePreStageArgs>(args)),
        "remote_update.apply_staged_restart" => {
            Some(check_decode::<RemoteUpdateApplyStagedRestartArgs>(args))
        }
        "remote_update.rollback" => Some(check_decode::<RemoteUpdateRollbackArgs>(args)),
        _ => None,
    }
}

/// Dispatch extra paths from `mcp::Service`. Returns `None` if `path` is not handled here.
pub(super) async fn dispatch(
    service: &super::Service,
    caller: &Caller,
    path: &str,
    args: Value,
    e: &Value,
) -> Option<SurfaceResult> {
    let host = service.host.as_ref();
    match path {
        "decision.request" => {
            let decoded = match decode_arg::<api::DecisionRequestArgs>(args, e) {
                Ok(v) => v,
                Err(res) => return Some(*res),
            };
            Some(host.decision_request(caller, decoded).await)
        }
        "task.read" => {
            let decoded = match decode_arg::<api::TaskReadArgs>(args, e) {
                Ok(v) => v,
                Err(res) => return Some(*res),
            };
            Some(host.task_read(caller, decoded).await)
        }
        "task.cancel" => {
            let decoded = match decode_arg::<api::TaskCancelArgs>(args, e) {
                Ok(v) => v,
                Err(res) => return Some(*res),
            };
            Some(host.task_cancel(caller, decoded).await)
        }
        "thread.search" => {
            let decoded = match decode_arg::<api::ThreadSearchArgs>(args, e) {
                Ok(v) => v,
                Err(res) => return Some(*res),
            };
            Some(host.thread_search(caller, decoded).await)
        }
        "thread.unwatch" => {
            let decoded = match decode_arg::<api::ThreadUnwatchArgs>(args, e) {
                Ok(v) => v,
                Err(res) => return Some(*res),
            };
            Some(host.thread_unwatch(caller, decoded).await)
        }
        "pull_request.link"
        | "html.preview"
        | "pull_request.list"
        | "pull_request.watch"
        | "pull_request.unwatch"
        | "pull_request.read"
        | "pull_request.checks"
        | "pull_request.activity"
        | "review_findings.record"
        | "review_findings.export"
        | "computer_use.request"
        | "computer_use.update"
        | "queue.list"
        | "queue.read"
        | "queue.edit"
        | "queue.cancel"
        | "queue.reorder"
        | "queue.resume"
        | "ssh.thread_launch"
        | "ssh.host_list"
        | "ssh.host_status"
        | "ssh.host_prepare"
        | "docs.search"
        | "docs.read"
        | "environment.read"
        | "remote_update.status"
        | "remote_update.pre_stage"
        | "remote_update.apply_staged_restart"
        | "remote_update.rollback" => {
            if let Some(Err(err)) = validate(path, &args) {
                return Some(super::invalid(e, err.to_string()));
            }
            Some(match host.dispatch_extra(caller, path, args).await {
                Some(result) => result,
                None => SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("{path} is not supported on this host"),
                    false,
                ),
            })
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
    match path {
        "html.preview" => Some(handle_html_preview(host, caller, args).await),
        "pull_request.link" => Some(handle_pr_link(host, caller, args).await),
        "pull_request.list" => Some(handle_pr_list(host, caller, args).await),
        "pull_request.watch" => Some(handle_pr_watch(host, caller, args).await),
        "pull_request.unwatch" => Some(handle_pr_unwatch(host, caller, args).await),
        "pull_request.read" => Some(handle_pr_detail(host, caller, args, PrDetailMode::Read).await),
        "pull_request.checks" => {
            Some(handle_pr_detail(host, caller, args, PrDetailMode::Checks).await)
        }
        "pull_request.activity" => {
            Some(handle_pr_detail(host, caller, args, PrDetailMode::Activity).await)
        }
        "review_findings.record" => Some(handle_review_findings_record(host, caller, args).await),
        "review_findings.export" => Some(handle_review_findings_export(host, caller, args).await),
        "computer_use.request" => Some(handle_computer_use_request(host, caller, args).await),
        "computer_use.update" => Some(handle_computer_use_update(host, caller, args).await),
        "queue.list" => Some(handle_queue_list(host, caller, args)),
        "queue.read" => Some(handle_queue_read(host, caller, args)),
        "queue.edit" => Some(handle_queue_edit(host, caller, args).await),
        "queue.cancel" => Some(handle_queue_cancel(host, caller, args).await),
        "queue.reorder" => Some(handle_queue_reorder(host, caller, args).await),
        "queue.resume" => Some(handle_queue_resume(host, caller, args).await),
        "ssh.thread_launch" => Some(handle_ssh_thread_launch(host, caller, args).await),
        "ssh.host_list" => Some(handle_ssh_host_list(host, caller, args).await),
        "ssh.host_status" => Some(handle_ssh_host_status(host, caller, args).await),
        "ssh.host_prepare" => Some(handle_ssh_host_prepare(host, caller, args).await),
        "docs.search" => Some(super::docs::handle_search(host, caller, args).await),
        "docs.read" => Some(super::docs::handle_read(host, caller, args).await),
        "environment.read" => Some(super::environment::handle_read(host, caller, args).await),
        "remote_update.status" => Some(handle_remote_update_status(host, caller, args).await),
        "remote_update.pre_stage" => Some(handle_remote_update_pre_stage(host, caller, args).await),
        "remote_update.apply_staged_restart" => {
            Some(handle_remote_update_apply_staged_restart(host, caller, args).await)
        }
        "remote_update.rollback" => Some(handle_remote_update_rollback(host, caller, args).await),
        _ => None,
    }
}

// ------------------------------------------------------------------ Extra-Write Approval Gate

/// Paths handled by `extra_dispatch` (or `task.cancel`) whose write capabilities must be gated
/// behind explicit person approval when the calling thread is in `RuntimeMode::ApprovalRequired`
/// (or `RuntimeMode::Unknown(_)`).
pub(crate) fn is_approval_gated_write_path(path: &str) -> bool {
    matches!(
        path,
        "pull_request.link"
            | "queue.edit"
            | "queue.cancel"
            | "queue.reorder"
            | "queue.resume"
            | "review_findings.record"
            | "task.cancel"
            | "ssh.host_prepare"
    )
}

#[derive(Debug, Clone)]
struct ExtraWritePolicy {
    scope: String,
    allow_session: bool,
    summary: String,
    detail: String,
    handoff_title: String,
}

impl ExtraWritePolicy {
    fn for_path(path: &str) -> Option<Self> {
        match path {
            "pull_request.link" => Some(Self {
                scope: "pr.open".to_owned(),
                allow_session: true,
                summary: "Allow this agent to link a pull request?".to_owned(),
                detail: "The agent wants to run pull_request.link to link a pull request to a thread."
                    .to_owned(),
                handoff_title: "This needs a person's pr.open approval for pull_request.link. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "queue.edit" | "queue.cancel" | "queue.reorder" | "queue.resume" => Some(Self {
                scope: "threads.launch".to_owned(),
                allow_session: true,
                summary: "Allow this agent to modify queued runs?".to_owned(),
                detail: format!(
                    "The agent wants to run {path} to modify queued inputs on a thread."
                ),
                handoff_title: format!(
                    "This needs a person's threads.launch approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            }),
            "task.cancel" => Some(Self {
                scope: "threads.launch".to_owned(),
                allow_session: true,
                summary: "Allow this agent to cancel a delegated task?".to_owned(),
                detail: "The agent wants to run task.cancel to cancel a child or launched task."
                    .to_owned(),
                handoff_title: "This needs a person's threads.launch approval for task.cancel. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "review_findings.record" => Some(Self {
                scope: "review_findings.record".to_owned(),
                allow_session: true,
                summary: "Allow this agent to record review findings?".to_owned(),
                detail: "The agent wants to run review_findings.record to record review findings on a review task."
                    .to_owned(),
                handoff_title: "This needs a person's review_findings.record approval for review_findings.record. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "ssh.host_prepare" => Some(Self {
                scope: "threads.remote".to_owned(),
                allow_session: false,
                summary: "Allow this agent to bootstrap a remote SSH host?".to_owned(),
                detail: "The agent wants to run ssh.host_prepare to install or start goat2-host over key-only SSH."
                    .to_owned(),
                handoff_title: "This needs a person's threads.remote approval for ssh.host_prepare. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            _ => None,
        }
    }
}

fn extra_write_attempt_of(base: &RequestId, id: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        let digits = rest.strip_prefix('_')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok().filter(|&n| n > 0)
    }
}

fn extra_write_attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExtraWriteStanding {
    Allowed,
    Declined,
    Pending(RequestId),
    Ask(RequestId),
}

fn extra_write_person_runs<'a>(events: impl IntoIterator<Item = &'a LogEvent>) -> HashSet<RunId> {
    let mut inputs = HashSet::new();
    let mut runs = HashSet::new();
    for event in events {
        match event {
            LogEvent::InputAccepted(input) if input.from == InputSource::User => {
                inputs.insert(input.input_id.clone());
            }
            LogEvent::RunStarted(started)
                if !started.input_ids.is_empty()
                    && started.input_ids.iter().all(|i| inputs.contains(i)) =>
            {
                runs.insert(started.run_id.clone());
            }
            _ => {}
        }
    }
    runs
}

fn extra_write_standing_in(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    policy: &ExtraWritePolicy,
) -> ExtraWriteStanding {
    let person = extra_write_person_runs(events.iter().copied());
    let mut requests: HashMap<RequestId, RunId> = HashMap::new();
    let mut resolved_ids: HashSet<RequestId> = HashSet::new();
    let mut always = false;
    let mut latest: Option<(u32, ExtraWriteStanding)> = None;
    let base = crate::control::gate::request_id_for_scope(thread, run, &policy.scope);

    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && crate::grants::is_grant_request(&opened.request_id) =>
            {
                if resolved_ids.contains(&opened.request_id) {
                    continue;
                }
                let Some(opened_run) = &opened.run_id else {
                    continue;
                };
                if extra_write_attempt_of(
                    &crate::control::gate::request_id_for_scope(thread, opened_run, &policy.scope),
                    &opened.request_id,
                )
                .is_some()
                {
                    requests
                        .entry(opened.request_id.clone())
                        .or_insert_with(|| opened_run.clone());
                }
                if let Some(n) = extra_write_attempt_of(&base, &opened.request_id)
                    && latest.as_ref().is_none_or(|(m, _)| n > *m)
                {
                    latest = Some((n, ExtraWriteStanding::Pending(opened.request_id.clone())));
                }
            }
            LogEvent::RequestResolved(resolved) => {
                let Some(opened_run) = requests.remove(&resolved.request_id) else {
                    continue;
                };
                resolved_ids.insert(resolved.request_id.clone());
                if policy.allow_session
                    && resolved.outcome == RequestOutcome::AcceptForSession
                    && person.contains(&opened_run)
                {
                    always = true;
                }
                if let Some(n) = extra_write_attempt_of(&base, &resolved.request_id)
                    && latest.as_ref().is_some_and(|(m, _)| *m == n)
                {
                    let state = match resolved.outcome {
                        RequestOutcome::Accept => ExtraWriteStanding::Allowed,
                        RequestOutcome::AcceptForSession if policy.allow_session => {
                            ExtraWriteStanding::Allowed
                        }
                        RequestOutcome::Decline => ExtraWriteStanding::Declined,
                        _ => ExtraWriteStanding::Ask(extra_write_attempt_id(
                            &base,
                            n.saturating_add(1),
                        )),
                    };
                    latest = Some((n, state));
                }
            }
            _ => {}
        }
    }

    if policy.allow_session && always && person.contains(run) {
        return ExtraWriteStanding::Allowed;
    }
    match latest {
        Some((_, state)) => state,
        None => ExtraWriteStanding::Ask(base),
    }
}

fn extra_write_caller_live(host: &Host, caller: &Caller) -> bool {
    !host.is_shutting_down()
        && host.runtime_of(&caller.thread_id).is_some_and(|rt| {
            rt.active_run.as_ref() == Some(&caller.run_id)
                && rt.process_generation == caller.process_generation
                && !rt.stopping
                && rt.fenced.is_none()
        })
}

#[allow(clippy::result_large_err)]
fn extra_write_check_preconditions(
    host: &Host,
    caller: &Caller,
) -> Result<RuntimeMode, SurfaceResult> {
    if !extra_write_caller_live(host, caller) {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "no_active_run",
            "the calling run has ended, so nothing was written",
            false,
        ));
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return Err(SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        ));
    };
    if card.archived_at.is_some() {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "thread_archived",
            "the calling thread is archived",
            false,
        ));
    }
    if crate::core::is_plan_mode_card(&card) {
        return Err(crate::core::plan_mode_read_only_error("Write action"));
    }
    Ok(card.engine.runtime_mode)
}

fn extra_write_standing_or_open(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    policy: &ExtraWritePolicy,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
) -> Result<ExtraWriteStanding, ()> {
    let lines = host.store().read_after(thread, 0).map_err(|_| ())?;
    let events: Vec<&LogEvent> = lines.iter().map(|l| &l.event).collect();
    let standing = extra_write_standing_in(&events, thread, run, policy);
    let ExtraWriteStanding::Ask(id) = standing else {
        return Ok(standing);
    };
    let code_cell_approval =
        active_code_cell.map(|ctx| Box::new(host.code_cell_approval_for_request(thread, &id, ctx)));
    let offer_session = code_cell_approval.is_none()
        && policy.allow_session
        && extra_write_person_runs(events.iter().copied()).contains(run);
    let choices = if offer_session {
        "Approve: this run only. Always allow: this thread from now on, in runs a person starts, until revoked. Decline: not in this run."
    } else if !policy.allow_session || code_cell_approval.is_some() {
        "Approve: this exact single call only. Decline: not in this run."
    } else {
        "No person started this run, so an approval counts for this run only. Decline: not in this run."
    };
    let reason = format!("{} {choices}", policy.detail);
    let mut options = vec![ApprovalOption {
        decision: ApprovalDecision::Accept,
        label: "Approve".to_owned(),
        warning: None,
    }];
    if offer_session {
        options.push(ApprovalOption {
            decision: ApprovalDecision::AcceptForSession,
            label: "Always allow".to_owned(),
            warning: None,
        });
    }
    options.push(ApprovalOption {
        decision: ApprovalDecision::Decline,
        label: "Decline".to_owned(),
        warning: None,
    });
    let now = crate::util::now_rfc3339();
    let item = TurnItem {
        id: ItemId::new(id.to_string()),
        thread_id: thread.clone(),
        run_id: Some(run.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Waiting,
        title: Some(policy.summary.clone()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: TurnItemBody::ApprovalRequest {
            request_id: id.clone(),
            request_kind: ProviderRequestKind::Permission,
            prompt: Some(policy.summary.clone()),
            reason: Some(reason.clone()),
            options: Some(options),
        },
    };
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: None,
        computer_use_app: None,
        request_id: id.clone(),
        run_id: Some(run.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary: policy.summary.clone(),
        context: Some(reason),
        options: None,
        recommended: None,
        item: Some(Box::new(item)),
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval,
    };
    host.append(thread, vec![LogEvent::RequestOpened(opened)])
        .map_err(|e| {
            tracing::warn!(
                target: "goat2_host::mcp::extra_dispatch",
                "extra write approval request not opened: {e}"
            );
        })?;
    Ok(ExtraWriteStanding::Pending(id))
}

#[allow(clippy::result_large_err)]
async fn enforce_extra_write_approval(
    host: &Host,
    caller: &Caller,
    path: &str,
) -> Result<(), SurfaceResult> {
    let Some(mut policy) = ExtraWritePolicy::for_path(path) else {
        return Ok(());
    };
    let active_code_cell = crate::mcp::code_run::current_active_code_cell();
    if let Some(ref ctx) = active_code_cell {
        policy.scope = format!(
            "{}:codecell:{}:{}:{}",
            policy.scope, ctx.lineage_id, ctx.step_index, ctx.fingerprint
        );
        policy.allow_session = false;
    }

    let fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    let runtime_mode = extra_write_check_preconditions(host, caller)?;
    let mode = match runtime_mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        other => other,
    };
    if !matches!(mode, RuntimeMode::ApprovalRequired) {
        drop(fenced);
        return Ok(());
    }

    let cloned_host = host.clone();
    let thread = caller.thread_id.clone();
    let run = caller.run_id.clone();
    let policy_for_task = policy.clone();
    let active_for_task = active_code_cell.clone();
    let (fenced, standing) = tokio::task::spawn_blocking(move || {
        let standing = extra_write_standing_or_open(
            &cloned_host,
            &thread,
            &run,
            &policy_for_task,
            active_for_task.as_ref(),
        );
        (fenced, standing)
    })
    .await
    .map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            "The write approval could not be checked; nothing ran. Try again.",
            true,
        )
    })?;
    drop(fenced);
    let standing = standing.map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            "The write approval could not be checked; nothing ran. Try again.",
            true,
        )
    })?;

    match standing {
        ExtraWriteStanding::Allowed => Ok(()),
        ExtraWriteStanding::Declined => Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            format!(
                "A person declined {} for this run. Ask again in a later run.",
                policy.scope
            ),
            false,
        )),
        ExtraWriteStanding::Pending(id) | ExtraWriteStanding::Ask(id) => {
            Err(SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    kind: "approval".to_owned(),
                    title: policy.handoff_title,
                    state: "pending".to_owned(),
                    expires_at: None,
                    target_path: path.to_owned(),
                },
                next: Some(NextCall {
                    after: "approval".to_owned(),
                    path: path.to_owned(),
                    args: None,
                }),
                cell_abort: None,
            })
        }
    }
}

/// Direct `ApprovalRequired` capability gate for `Host::task_cancel` (called after argument and
/// ownership checks and before reserving a durable idempotency key).
#[allow(clippy::result_large_err)]
pub(crate) async fn authorize_task_cancel(
    host: &Host,
    caller: &Caller,
) -> Result<(), SurfaceResult> {
    enforce_extra_write_approval(host, caller, "task.cancel").await
}

#[allow(clippy::result_large_err)]
fn validate_queue_reorder_args(args: &QueueReorderArgs) -> Result<(), SurfaceResult> {
    if args.queued_run_id.is_some() == args.queued_run_ids.is_some() {
        return Err(invalid_params(
            "Provide either queuedRunId (with optional beforeRunId) or queuedRunIds.",
        ));
    }
    if args.before_run_id.is_some() && args.queued_run_id.is_none() {
        return Err(invalid_params(
            "beforeRunId can only be used with queuedRunId.",
        ));
    }
    if let Some(ref moving_id) = args.queued_run_id {
        if args.before_run_id.as_ref() == Some(moving_id) {
            return Err(invalid_params(
                "beforeRunId cannot be the same as queuedRunId.",
            ));
        }
    } else {
        let ids = args.queued_run_ids.as_deref().unwrap_or_default();
        if ids.is_empty() {
            return Err(invalid_params("queuedRunIds must not be empty."));
        }
        let mut seen = HashSet::with_capacity(ids.len());
        for id in ids {
            if !seen.insert(id) {
                return Err(invalid_params(format!(
                    "Duplicate queuedRunId '{id}' in queuedRunIds."
                )));
            }
        }
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
async fn validate_review_findings_record(
    host: &Host,
    caller: &Caller,
    input: &ReviewFindingsRecordMcpInput,
) -> Result<(ThreadCard, String), SurfaceResult> {
    let task_tid = ThreadId::new(input.task_id.0.trim());
    let task_card = resolve_thread_target(host, caller, Some(&task_tid))
        .map_err(|err| SurfaceResult::from(*err))?;
    let host_for_role = host.clone();
    let tid_for_role = task_card.id.clone();
    let is_review = match tokio::task::spawn_blocking(move || {
        is_review_task_thread(&host_for_role, &tid_for_role)
    })
    .await
    {
        Ok(Ok(flag)) => flag,
        Ok(Err(err)) => {
            return Err(SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to inspect task thread role: {err}"),
                true,
            ));
        }
        Err(err) => {
            return Err(SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                format!("Review role check failed: {err}"),
                true,
            ));
        }
    };
    if !is_review {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "not_a_review_task",
            "review_findings.record only accepts role='review' tasks.",
            false,
        ));
    }
    for entry in &input.entries {
        if let ReviewEntryInput::Decision(d) = entry
            && d.decision == ReviewDecision::Rebutted
            && matches!(d.severity, ReviewSeverity::Critical | ReviewSeverity::High)
            && d.evidence.is_none()
        {
            return Err(invalid_params(format!(
                "Rebutting critical or high severity finding '{}' requires non-null evidence.",
                d.finding_id.0
            )));
        }
    }
    let filename = safe_review_task_filename(task_card.id.as_str())
        .map_err(|err| SurfaceResult::from(*err))?;
    Ok((task_card, filename))
}

/// Pre-key validation + `ApprovalRequired` capability gate for the 7 extra-dispatch write paths.
/// Validates arguments and target ownership BEFORE opening any approval card so invalid calls
/// never trigger bogus approval prompts or consume idempotency keys.
#[allow(clippy::result_large_err)]
pub(crate) async fn authorize_extra_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Result<(), SurfaceResult> {
    match path {
        "pull_request.link" => {
            let decoded: PullRequestLinkArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
            if let Some(ref raw) = decoded.url {
                parse_pr_url(raw).map_err(invalid_params)?;
            }
        }
        "queue.edit" => {
            let decoded: QueueEditArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if decoded.text.trim().is_empty() {
                return Err(invalid_params("text must not be empty."));
            }
            resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
        }
        "queue.cancel" => {
            let decoded: QueueCancelArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
        }
        "queue.reorder" => {
            let decoded: QueueReorderArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if decoded.queued_run_id.is_some() == decoded.queued_run_ids.is_some() {
                return Err(invalid_params(
                    "Provide either queuedRunId (with optional beforeRunId) or queuedRunIds.",
                ));
            }
            if decoded.before_run_id.is_some() && decoded.queued_run_id.is_none() {
                return Err(invalid_params(
                    "beforeRunId can only be used with queuedRunId.",
                ));
            }
            resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
            validate_queue_reorder_args(&decoded)?;
        }
        "queue.resume" => {
            let decoded: QueueResumeArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
        }
        "review_findings.record" => {
            let decoded: ReviewFindingsRecordMcpInput = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            let _ = validate_review_findings_record(host, caller, &decoded).await?;
        }
        "task.cancel" => {
            let decoded: api::TaskCancelArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if let Some(raw) = decoded.reason.as_deref() {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(invalid_params("reason must not be blank"));
                }
                if trimmed.encode_utf16().count() > 2000 {
                    return Err(invalid_params("reason exceeds 2000 characters"));
                }
            }
            if let Some(ref req_id) = decoded.client_request_id
                && (req_id.trim().is_empty() || req_id.encode_utf16().count() > 256)
            {
                return Err(invalid_params(
                    "clientRequestId must be 1 to 256 non-blank characters",
                ));
            }
            let card = host
                .own_child_or_launch(caller, &decoded.task_id)
                .map_err(|e| *e)?;
            if card.id == caller.thread_id {
                return Err(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "not_your_child",
                    "a thread may only act on its own children",
                    false,
                ));
            }
        }
        _ => return Ok(()),
    }

    enforce_extra_write_approval(host, caller, path).await
}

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
    let tmp = path.with_extension(format!("json.tmp.{}", crate::util::new_id("w")));
    std::fs::write(&tmp, bytes)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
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
        ForgeHostError::NotFound(msg) => {
            SurfaceResult::err(ErrorCode::NotFound, "pull_request_not_found", msg, false)
        }
        ForgeHostError::Unavailable(msg) => {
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
        ForgeHostError::Failed(msg) => {
            SurfaceResult::err(ErrorCode::Internal, "forge_failed", msg, false)
        }
    }
}

// ------------------------------------------------------------------ Pull Requests

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedPrUrl {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
    pub canonical_url: String,
}

/// Parse a GitHub, GitLab, Gitea/Forgejo, or Bitbucket pull/merge request URL.
pub(crate) fn parse_pr_url(raw: &str) -> Result<ParsedPrUrl, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Pull request URL must not be empty.".to_owned());
    }
    let parsed =
        url::Url::parse(trimmed).map_err(|_| format!("Malformed pull request URL: {trimmed}"))?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return Err("Pull request URL must use http or https.".to_owned());
    }
    let host_only = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "Pull request URL is missing a host.".to_owned())?;
    let authority = match parsed.port() {
        Some(port) => format!("{host_only}:{port}"),
        None => host_only.to_owned(),
    };
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.filter(|seg| !seg.is_empty()).collect())
        .unwrap_or_default();

    // Check GitLab style: /<group>[/<subgroup>...]/<repo>/-/merge_requests/<num>
    let mut parsed_parts: Option<(&[&str], &str, &str)> = None;
    for i in 0..segments.len() {
        if segments[i] == "-"
            && i + 2 < segments.len()
            && segments[i + 1] == "merge_requests"
            && i >= 2
        {
            parsed_parts = Some((&segments[..i], "-/merge_requests", segments[i + 2]));
            break;
        }
    }
    // Check GitHub / Gitea / GitLab-short / Bitbucket style: /<owner>/<repo>/(pull|pulls|merge_requests|pull-requests)/<num>
    if parsed_parts.is_none() {
        for i in 2..segments.len() {
            if matches!(
                segments[i],
                "pull" | "pulls" | "merge_requests" | "pull-requests"
            ) && i + 1 < segments.len()
            {
                parsed_parts = Some((&segments[..i], segments[i], segments[i + 1]));
                break;
            }
        }
    }

    let (repo_segments, kind_segment, num_str) = parsed_parts.ok_or_else(|| {
        format!("URL does not match a supported pull/merge request path: {trimmed}")
    })?;
    if repo_segments.len() < 2
        || repo_segments
            .iter()
            .any(|seg| seg.is_empty() || *seg == "." || *seg == "..")
    {
        return Err("Pull request URL has an invalid repository path.".to_owned());
    }
    let num_u32 = num_str
        .parse::<u32>()
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or_else(|| format!("Pull request URL has an invalid pull request number: {num_str}"))?;
    let repository = repo_segments.join("/");
    let canonical_url = format!("{scheme}://{authority}/{repository}/{kind_segment}/{num_u32}");

    Ok(ParsedPrUrl {
        host: authority.to_ascii_lowercase(),
        repository,
        number: num_u32,
        canonical_url,
    })
}

fn parse_repo_and_number(
    repository: &str,
    number: u64,
) -> Result<(goat2_contracts::PullRequestRef, String), String> {
    let trimmed = repository.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Err("repository must not be empty.".to_owned());
    }
    let num = u32::try_from(number)
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or_else(|| "number must be a positive 32-bit integer.".to_owned())?;
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 || parts.iter().any(|s| *s == "." || *s == "..") {
        return Err("repository must be in 'owner/repo' (or 'host/owner/repo') format.".to_owned());
    }
    let (host, repo) = if parts.len() >= 3 && parts[0].contains('.') {
        (parts[0].to_ascii_lowercase(), parts[1..].join("/"))
    } else {
        ("github.com".to_owned(), parts.join("/"))
    };
    let canonical_url = format!("https://{host}/{repo}/pull/{num}");
    Ok((
        goat2_contracts::PullRequestRef {
            host,
            repository: repo,
            number: num,
        },
        canonical_url,
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPrLink {
    thread_id: ThreadId,
    cwd: PathBuf,
    summary: PullRequestSummary,
    linked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum PersistedPrLinksEntry {
    Many(Vec<PersistedPrLink>),
    One(Box<PersistedPrLink>),
}

fn pr_identity_key(summary: &PullRequestSummary) -> (String, String, u32) {
    (
        summary.host.to_ascii_lowercase(),
        summary.repository.to_ascii_lowercase(),
        summary.number.get(),
    )
}

fn load_pr_links(data_dir: &Path) -> std::io::Result<BTreeMap<String, Vec<PersistedPrLink>>> {
    let path = data_dir.join(PR_LINKS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let raw: BTreeMap<String, PersistedPrLinksEntry> = serde_json::from_str(&text)
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
            Ok(raw
                .into_iter()
                .map(|(tid, entry)| match entry {
                    PersistedPrLinksEntry::Many(list) => (tid, list),
                    PersistedPrLinksEntry::One(one) => (tid, vec![*one]),
                })
                .collect())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(err),
    }
}

fn save_pr_link(data_dir: &Path, entry: PersistedPrLink) -> std::io::Result<()> {
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut map = load_pr_links(data_dir)?;
    let key = pr_identity_key(&entry.summary);
    let list = map.entry(entry.thread_id.to_string()).or_default();
    if let Some(existing) = list
        .iter_mut()
        .find(|item| pr_identity_key(&item.summary) == key)
    {
        *existing = entry;
    } else {
        list.push(entry);
    }
    atomic_write_json(&data_dir.join(PR_LINKS_FILE), &map)
}

fn fallback_pr_summary(parsed: &ParsedPrUrl) -> PullRequestSummary {
    PullRequestSummary {
        host: parsed.host.clone(),
        repository: parsed.repository.clone(),
        number: parsed.number,
        url: parsed.canonical_url.clone(),
        state: PullRequestState::Open,
        title: format!("{}#{}", parsed.repository, parsed.number),
        head_branch: String::new(),
        base_branch: String::new(),
        is_draft: false,
        updated_at: None,
        synced_at: crate::util::now_rfc3339(),
        author: None,
        additions: None,
        deletions: None,
        changed_files: None,
        review_decision: None,
        checks_state: None,
        mergeability: None,
        rebase_required: None,
    }
}

fn primary_persisted_pr(list: &[PersistedPrLink]) -> Option<&PersistedPrLink> {
    list.iter()
        .rev()
        .find(|entry| entry.summary.state == PullRequestState::Open)
        .or_else(|| list.last())
}

async fn lookup_linked_pr(
    host: &Host,
    thread_id: &ThreadId,
) -> Result<Option<(PathBuf, PullRequestSummary)>, std::io::Error> {
    if let Some(linked) = host.forge().linked_thread_pr(thread_id) {
        return Ok(Some((linked.cwd, linked.summary)));
    }
    let data_dir = host.options().data_dir.clone();
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
        let links = load_pr_links(&data_dir)?;
        Ok(links
            .get(tid.as_str())
            .and_then(|list| primary_persisted_pr(list))
            .map(|entry| (entry.cwd.clone(), entry.summary.clone())))
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
}

async fn handle_pr_link(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestLinkArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let parsed_url = match args.url.as_deref() {
        Some(raw_url) => match parse_pr_url(raw_url) {
            Ok(p) => Some(p),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "pull_request.link").await {
        return res;
    }
    let cwd = match crate::worktree::wiring::resolve_existing_thread_cwd(&card) {
        Ok(path) => PathBuf::from(path),
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "worktree_missing",
                err.to_string(),
                false,
            );
        }
    };
    let data_dir = host.options().data_dir.clone();

    // Check run liveness before any forge network I/O, then release the fence across the
    // network round-trip so a Stop never blocks on forge latency; re-acquire the fence
    // below before committing the link.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let summary = if let Some(parsed) = parsed_url {
        let pr_ref = goat2_contracts::PullRequestRef {
            host: parsed.host.clone(),
            repository: parsed.repository.clone(),
            number: parsed.number,
        };
        let fetched = if cwd.is_absolute() && host.forge().serves_forge() {
            host.forge()
                .pull_request_get(cwd.clone(), pr_ref, false, false)
                .await
                .ok()
                .map(|(s, _)| s)
        } else {
            None
        };
        fetched.unwrap_or_else(|| fallback_pr_summary(&parsed))
    } else {
        match host
            .forge()
            .thread_pull_request(&card.id, Some(cwd.clone()), true)
            .await
        {
            Ok(status) => match status.pull_request {
                Some(summary) => summary,
                None => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "pull_request_not_found",
                        "No open pull request was found for this thread's branch; pass url explicitly to link one.",
                        false,
                    );
                }
            },
            Err(err) => return forge_error_to_surface(err),
        }
    };

    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    host.forge()
        .link_thread_pr(card.id.clone(), cwd.clone(), summary.clone());

    let persisted = PersistedPrLink {
        thread_id: card.id.clone(),
        cwd,
        summary: summary.clone(),
        linked_at: crate::util::now_rfc3339(),
    };
    let write_res = tokio::task::spawn_blocking(move || save_pr_link(&data_dir, persisted)).await;
    if let Err(err) = write_res.unwrap_or_else(|e| Err(std::io::Error::other(e.to_string()))) {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "storage_failed",
            format!("Failed to persist pull request link: {err}"),
            true,
        );
    }

    let url = summary.url.clone();
    SurfaceResult::ok(json!({
        "linked": true,
        "threadId": card.id,
        "pullRequest": summary,
        "url": url,
    }))
}

async fn handle_pr_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let offset = match args.cursor.as_deref() {
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(n) => n,
            Err(_) => return invalid_params("Invalid cursor."),
        },
        None => 0,
    };
    let target_threads = if let Some(ref tid) = args.thread_id {
        match resolve_thread_target(host, caller, Some(tid)) {
            Ok(card) => vec![card.id],
            Err(err) => return (*err).into(),
        }
    } else {
        owned_thread_ids(host, caller)
    };

    let state_filter: Option<HashSet<String>> = args.states.map(|states| {
        states
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    });

    let data_dir = host.options().data_dir.clone();
    let persisted_links = match tokio::task::spawn_blocking(move || {
        let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
        load_pr_links(&data_dir)
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
    {
        Ok(links) => links,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read pull request links: {err}"),
                true,
            );
        }
    };

    let mut rows: Vec<(String, String, Value)> = Vec::new();
    for tid in target_threads {
        let mut summaries: Vec<PullRequestSummary> = Vec::new();
        let mut seen_keys: HashSet<(String, String, u32)> = HashSet::new();

        for linked in host.forge().linked_thread_prs(&tid) {
            if seen_keys.insert(pr_identity_key(&linked.summary)) {
                summaries.push(linked.summary);
            }
        }
        if let Some(persisted) = persisted_links.get(tid.as_str()) {
            for entry in persisted {
                if seen_keys.insert(pr_identity_key(&entry.summary)) {
                    summaries.push(entry.summary.clone());
                }
            }
        }

        for summary in summaries {
            let state_str = serde_json::to_value(&summary.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_ascii_lowercase))
                .unwrap_or_default();
            if let Some(ref allowed) = state_filter
                && !allowed.is_empty()
                && !allowed.contains(&state_str)
            {
                continue;
            }
            let url = summary.url.clone();
            let pr = goat2_contracts::PullRequestRef {
                host: summary.host.clone(),
                repository: summary.repository.clone(),
                number: summary.number,
            };
            let watching = match crate::core::pr_watch::watching(host, &tid, &pr).await {
                Ok(watching) => watching,
                Err(err) => {
                    return SurfaceResult::err(
                        ErrorCode::Internal,
                        "storage_failed",
                        err.to_string(),
                        true,
                    );
                }
            };
            rows.push((
                tid.to_string(),
                url.clone(),
                json!({
                    "threadId": &tid,
                    "url": &url,
                    "host": &summary.host,
                    "repository": &summary.repository,
                    "number": summary.number,
                    "state": &summary.state,
                    "title": &summary.title,
                    "watching": watching,
                    "pullRequest": &summary,
                }),
            ));
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let total = rows.len();
    let page_items: Vec<Value> = rows
        .into_iter()
        .skip(offset)
        .take(PR_LIST_PAGE_SIZE)
        .map(|(_, _, v)| v)
        .collect();
    let next_offset = offset.saturating_add(page_items.len());
    let next_cursor = if next_offset < total {
        json!(next_offset.to_string())
    } else {
        Value::Null
    };

    SurfaceResult::ok(json!({
        "pullRequests": page_items,
        "items": page_items,
        "total": total,
        "nextCursor": next_cursor,
    }))
}

async fn handle_pr_watch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestWatchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => card,
        Err(err) => return (*err).into(),
    };
    if !crate::core::pr_watch::eligible(Some(&card)) {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "precondition_failed",
            format!(
                "Thread {} is settled or archived and cannot watch pull requests.",
                card.id
            ),
            false,
        );
    }
    // GOAT 1 PullRequestWatchService.ts:51: children leave watching to their parent.
    if card.parent.is_some()
        || host
            .store()
            .card(&caller.thread_id)
            .is_some_and(|caller_card| caller_card.parent.is_some())
    {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "precondition_failed",
            "This thread is a subagent, so it cannot watch pull requests. Its parent thread owns the pull request: finish your task and report back instead.",
            false,
        );
    }
    let linked = match lookup_linked_pr(host, &card.id).await {
        Ok(linked) => linked,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                err.to_string(),
                true,
            );
        }
    };
    let (cwd, summary) = match args.url {
        Some(raw) => match parse_pr_url(&raw) {
            Ok(parsed) => match host
                .forge()
                .linked_thread_prs(&card.id)
                .into_iter()
                .find(|entry| {
                    entry.summary.host.eq_ignore_ascii_case(&parsed.host)
                        && entry
                            .summary
                            .repository
                            .eq_ignore_ascii_case(&parsed.repository)
                        && entry.summary.number == parsed.number
                })
                .map(|entry| (entry.cwd, entry.summary))
                .or_else(|| {
                    linked.filter(|(_, summary)| {
                        summary.host.eq_ignore_ascii_case(&parsed.host)
                            && summary.repository.eq_ignore_ascii_case(&parsed.repository)
                            && summary.number == parsed.number
                    })
                }) {
                Some(found) => found,
                None => match crate::worktree::wiring::resolve_existing_thread_cwd(&card) {
                    Ok(path) => (PathBuf::from(path), fallback_pr_summary(&parsed)),
                    Err(err) => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "worktree_missing",
                            err.to_string(),
                            false,
                        );
                    }
                },
            },
            Err(msg) => return invalid_params(msg),
        },
        None => match linked {
            Some(linked) => linked,
            None => {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "pull_request_not_found",
                    "No pull request is linked to this thread; pass url.",
                    false,
                );
            }
        },
    };
    let pr = goat2_contracts::PullRequestRef {
        host: summary.host.clone(),
        repository: summary.repository.clone(),
        number: summary.number,
    };
    let identity = pr_identity_key(&summary);
    let known_in_memory = host
        .forge()
        .linked_thread_prs(&card.id)
        .iter()
        .any(|entry| pr_identity_key(&entry.summary) == identity);
    let data_dir = host.options().data_dir.clone();
    let tid = card.id.clone();
    let known_persisted = match tokio::task::spawn_blocking(move || {
        let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
        Ok::<_, std::io::Error>(load_pr_links(&data_dir)?.get(tid.as_str()).is_some_and(
            |entries| {
                entries
                    .iter()
                    .any(|entry| pr_identity_key(&entry.summary) == identity)
            },
        ))
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
    {
        Ok(known) => known,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                err.to_string(),
                true,
            );
        }
    };
    if !known_in_memory
        && !known_persisted
        && let Err(res) = enforce_extra_write_approval(host, caller, "pull_request.link").await
    {
        return res;
    }
    let fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if !known_in_memory && !known_persisted {
        let persisted = PersistedPrLink {
            thread_id: card.id.clone(),
            cwd: cwd.clone(),
            summary: summary.clone(),
            linked_at: crate::util::now_rfc3339(),
        };
        let data_dir = host.options().data_dir.clone();
        if let Err(err) = tokio::task::spawn_blocking(move || save_pr_link(&data_dir, persisted))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
        {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                err.to_string(),
                true,
            );
        }
        host.forge()
            .link_thread_pr(card.id.clone(), cwd.clone(), summary.clone());
    }
    drop(fenced);
    let was_watching = match crate::core::pr_watch::register(
        host,
        caller,
        card.id.clone(),
        cwd,
        pr,
        summary.url.clone(),
    )
    .await
    {
        Ok(value) => value,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "pull_request_watch_failed",
                err,
                true,
            );
        }
    };
    SurfaceResult::ok(
        json!({ "threadId": card.id, "host": summary.host, "repository": summary.repository, "number": summary.number, "url": summary.url, "watching": true, "wasWatching": was_watching, "wakesOn": ["checks", "reviews", "comments", "merged", "closed", "conflicts"] }),
    )
}

async fn handle_pr_unwatch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestUnwatchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => card,
        Err(err) => return (*err).into(),
    };
    let pr = if let Some(raw) = args.url {
        match parse_pr_url(&raw) {
            Ok(p) => Some(goat2_contracts::PullRequestRef {
                host: p.host,
                repository: p.repository,
                number: p.number,
            }),
            Err(msg) => return invalid_params(msg),
        }
    } else {
        None
    };
    if let Err(e) = host.fence(caller).await {
        return *e;
    }
    match crate::core::pr_watch::unregister(host, caller, &card.id, pr.as_ref()).await {
        Ok(was_watching) => SurfaceResult::ok(
            json!({ "threadId": card.id, "pullRequest": pr, "watching": false, "wasWatching": was_watching }),
        ),
        Err(err) => {
            SurfaceResult::err(ErrorCode::Internal, "storage_failed", err.to_string(), true)
        }
    }
}

#[derive(Clone, Copy)]
enum PrDetailMode {
    Read,
    Checks,
    Activity,
}

async fn handle_pr_detail(
    host: &Host,
    caller: &Caller,
    args: Value,
    mode: PrDetailMode,
) -> SurfaceResult {
    let (thread_id, url, number, repository) = match mode {
        PrDetailMode::Read => match serde_json::from_value::<PullRequestReadArgs>(args) {
            Ok(a) => (a.thread_id, a.url, a.number, a.repository),
            Err(err) => return invalid_params(err.to_string()),
        },
        PrDetailMode::Checks => match serde_json::from_value::<PullRequestChecksArgs>(args) {
            Ok(a) => (a.thread_id, a.url, a.number, a.repository),
            Err(err) => return invalid_params(err.to_string()),
        },
        PrDetailMode::Activity => match serde_json::from_value::<PullRequestActivityArgs>(args) {
            Ok(a) => (a.thread_id, a.url, a.number, a.repository),
            Err(err) => return invalid_params(err.to_string()),
        },
    };
    let card = match resolve_thread_target(host, caller, thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let linked = match lookup_linked_pr(host, &card.id).await {
        Ok(found) => found,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read linked pull request: {err}"),
                true,
            );
        }
    };
    let cwd = match linked.as_ref().map(|(c, _)| c.clone()) {
        Some(c) => c,
        None => match crate::worktree::wiring::resolve_existing_thread_cwd(&card) {
            Ok(path) => PathBuf::from(path),
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "worktree_missing",
                    err.to_string(),
                    false,
                );
            }
        },
    };

    let pr_ref = if let Some(raw_url) = url {
        match parse_pr_url(&raw_url) {
            Ok(parsed) => goat2_contracts::PullRequestRef {
                host: parsed.host,
                repository: parsed.repository,
                number: parsed.number,
            },
            Err(msg) => return invalid_params(msg),
        }
    } else if let (Some(repo), Some(num)) = (repository.as_deref(), number) {
        match parse_repo_and_number(repo, num) {
            Ok((pr_ref, _)) => pr_ref,
            Err(msg) => return invalid_params(msg),
        }
    } else if repository.is_some() || number.is_some() {
        let Some((_, summary)) = linked.as_ref() else {
            return invalid_params(
                "Pass both repository and number, pass url, or link a pull request to this thread first.",
            );
        };
        let repo = repository.as_deref().unwrap_or(&summary.repository);
        let num = number.unwrap_or_else(|| u64::from(summary.number.get()));
        match parse_repo_and_number(repo, num) {
            Ok((mut pr_ref, _)) => {
                if repository.is_none() {
                    pr_ref.host = summary.host.clone();
                }
                pr_ref
            }
            Err(msg) => return invalid_params(msg),
        }
    } else if let Some((_, summary)) = linked {
        goat2_contracts::PullRequestRef {
            host: summary.host,
            repository: summary.repository,
            number: summary.number,
        }
    } else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "pull_request_not_found",
            "No pull request is linked to this thread; pass url or repository and number.",
            false,
        );
    };

    let activity = if matches!(mode, PrDetailMode::Activity) {
        match host
            .forge()
            .pull_request_activity(cwd.clone(), pr_ref.clone())
            .await
        {
            Ok(activity) => Some(activity),
            Err(err) => return forge_error_to_surface(err),
        }
    } else {
        None
    };
    match host
        .forge()
        .pull_request_get(cwd, pr_ref, true, false)
        .await
    {
        Ok((summary, detail)) => match mode {
            PrDetailMode::Read => SurfaceResult::ok(json!({
                "threadId": card.id,
                "pullRequest": summary,
                "detail": detail,
            })),
            PrDetailMode::Checks => {
                let checks = detail
                    .as_ref()
                    .and_then(|d| d.checks.clone())
                    .unwrap_or_default();
                SurfaceResult::ok(json!({
                    "threadId": card.id,
                    "url": summary.url,
                    "checksState": summary.checks_state,
                    "checks": checks,
                }))
            }
            PrDetailMode::Activity => {
                let activity = activity.expect("activity mode reads activity");
                let reviewers = detail
                    .as_ref()
                    .and_then(|d| d.reviewers.clone())
                    .unwrap_or_default();
                SurfaceResult::ok(json!({
                    "threadId": card.id,
                    "url": summary.url,
                    "state": summary.state,
                    "reviewDecision": summary.review_decision,
                    "updatedAt": summary.updated_at,
                    "syncedAt": summary.synced_at,
                    "reviewers": reviewers,
                    "activity": activity.comments,
                    "commentsTruncated": activity.comments_truncated,
                    "reviewThreadsTruncated": activity.review_threads_truncated,
                    "viewer": activity.viewer,
                    "checkRuns": activity.check_runs,
                    "checks": detail.as_ref().and_then(|d| d.checks.clone()).unwrap_or_default(),
                }))
            }
        },
        Err(err) => forge_error_to_surface(err),
    }
}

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
}

impl PersistedReviewLedger {
    fn record_applied_request(&mut self, req_id: String, entries: Vec<ReviewEntryInput>) {
        let mut seen = HashSet::with_capacity(self.applied_request_order.len());
        self.applied_request_order
            .retain(|k| self.applied_requests.contains_key(k) && seen.insert(k.clone()));

        let missing: Vec<String> = self
            .applied_requests
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        for key in missing {
            self.applied_request_order.push_back(key);
        }

        self.applied_request_order.retain(|k| k != &req_id);
        self.applied_requests.insert(req_id.clone(), entries);
        self.applied_request_order.push_back(req_id);

        while self.applied_requests.len() > MAX_APPLIED_REVIEW_REQUESTS {
            if let Some(oldest) = self.applied_request_order.pop_front() {
                self.applied_requests.remove(&oldest);
            } else {
                let _ = self.applied_requests.pop_first();
            }
        }

        self.applied_request_order
            .retain(|k| self.applied_requests.contains_key(k));
    }
}

/// Validate `task_id` has no path traversal or unsafe characters and map `task_id` to a
/// collision-free, case-safe JSON filename shared across authorized readers and the UI.
pub(crate) fn safe_review_task_filename(task_id: &str) -> Result<String, Box<SurfaceError>> {
    let trimmed = task_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "taskId must be 1 to 256 safe identifier characters without path separators or '..'.",
            false,
        )));
    }
    Ok(format!(
        "{}.json",
        crate::util::stable_id(&["review_findings", trimmed])
    ))
}

fn legacy_review_task_filename(owner_thread_id: &str, task_id: &str) -> String {
    format!(
        "{}.json",
        crate::util::stable_id(&[owner_thread_id, task_id])
    )
}

fn is_review_task_thread(host: &Host, task_id: &ThreadId) -> Result<bool, String> {
    let lines = host
        .store()
        .read_after(task_id, 0)
        .map_err(|err| err.to_string())?;
    Ok(lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::InputAccepted(input) => Some(input.text.as_str()),
            _ => None,
        })
        .is_some_and(|first| first.trim_start().starts_with(REVIEW_ROLE_PROMPT_PREFIX)))
}

fn parse_review_bound(raw: &str) -> Result<chrono::DateTime<chrono::Utc>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Timestamp bound must not be empty.".to_owned());
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&chrono::Utc));
    }
    if trimmed.len() == 10
        && let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        && let Some(naive_dt) = date.and_hms_opt(0, 0, 0)
    {
        return Ok(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
            naive_dt,
            chrono::Utc,
        ));
    }
    Err(format!(
        "Timestamp bound '{raw}' must be an RFC 3339 timestamp or YYYY-MM-DD date."
    ))
}

fn recorded_at_in_window(
    recorded_at: &str,
    from: Option<chrono::DateTime<chrono::Utc>>,
    to: Option<chrono::DateTime<chrono::Utc>>,
) -> bool {
    if from.is_none() && to.is_none() {
        return true;
    }
    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(recorded_at) else {
        return false;
    };
    let utc = dt.with_timezone(&chrono::Utc);
    from.is_none_or(|start| utc >= start) && to.is_none_or(|end| utc < end)
}

fn entry_recorded_at(entry: &ReviewRecordedEntry) -> &str {
    match entry {
        ReviewRecordedEntry::Decision(d) => &d.recorded_at,
        ReviewRecordedEntry::Outcome(o) => &o.recorded_at,
    }
}

fn materialize_review_findings(entries: &[ReviewRecordedEntry]) -> Vec<ReviewFinding> {
    let mut order: Vec<String> = Vec::new();
    let mut by_id: HashMap<String, ReviewFinding> = HashMap::new();
    for entry in entries {
        match entry {
            ReviewRecordedEntry::Decision(decision) => {
                let key = decision.finding_id.0.clone();
                if let Some(existing) = by_id.get_mut(&key) {
                    existing.decision = decision.clone();
                } else {
                    order.push(key.clone());
                    by_id.insert(
                        key,
                        ReviewFinding {
                            decision: decision.clone(),
                            latest_outcome: None,
                        },
                    );
                }
            }
            ReviewRecordedEntry::Outcome(outcome) => {
                if let Some(existing) = by_id.get_mut(&outcome.finding_id.0) {
                    existing.latest_outcome = Some(outcome.clone());
                }
            }
        }
    }
    order
        .into_iter()
        .filter_map(|key| by_id.remove(&key))
        .collect()
}

fn load_review_ledger(path: &Path, task_id: &str) -> std::io::Result<PersistedReviewLedger> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PersistedReviewLedger {
            task_id: task_id.to_owned(),
            entries: Vec::new(),
            applied_requests: BTreeMap::new(),
            applied_request_order: VecDeque::new(),
        }),
        Err(err) => Err(err),
    }
}

async fn handle_review_findings_record(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ReviewFindingsRecordMcpInput = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let (task_card, filename) = match validate_review_findings_record(host, caller, &input).await {
        Ok(v) => v,
        Err(res) => return res,
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "review_findings.record").await {
        return res;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let task_id_str = task_card.id.to_string();
    let ledger_dir = host.options().data_dir.join(REVIEW_FINDINGS_DIR);
    let ledger_path = ledger_dir.join(filename);
    let legacy_ledger_path = ledger_dir.join(legacy_review_task_filename(
        caller.thread_id.as_str(),
        task_card.id.as_str(),
    ));
    let run_id = caller.run_id.to_string();

    let result = tokio::task::spawn_blocking(
        move || -> Result<(ReviewFindingsRecordMcpResult, Vec<ReviewRecordedEntry>), Box<SurfaceResult>> {
            let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
            let read_path = if ledger_path.exists() {
                &ledger_path
            } else if legacy_ledger_path.exists() {
                &legacy_ledger_path
            } else {
                &ledger_path
            };
            let mut ledger = load_review_ledger(read_path, &task_id_str).map_err(|err| {
                Box::new(SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to load review findings ledger: {err}"),
                    true,
                ))
            })?;

            if let Some(ref req_id) = input.client_request_id
                && let Some(previous) = ledger.applied_requests.get(&req_id.0)
            {
                if previous == &input.entries {
                    let findings = materialize_review_findings(&ledger.entries);
                    return Ok((
                        ReviewFindingsRecordMcpResult {
                            task_id: input.task_id,
                            review_ledger: ledger.entries,
                            findings,
                        },
                        Vec::new(),
                    ));
                }
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different review finding entries.",
                    false,
                )));
            }

            // Track known decisions so outcomes can resolve LaterConfirmed vs Unneeded.
            let mut decisions_by_finding: HashMap<String, ReviewDecision> = HashMap::new();
            for existing in &ledger.entries {
                if let ReviewRecordedEntry::Decision(d) = existing {
                    decisions_by_finding.insert(d.finding_id.0.clone(), d.decision);
                }
            }

            let now = crate::util::now_rfc3339();
            let recorded_by_run = Some(ReviewId(run_id));
            let mut appended = Vec::with_capacity(input.entries.len());

            for item in &input.entries {
                let entry_id = ReviewId(crate::util::new_id("rev"));
                match item {
                    ReviewEntryInput::Decision(d) => {
                        decisions_by_finding.insert(d.finding_id.0.clone(), d.decision);
                        appended.push(ReviewRecordedEntry::Decision(ReviewRecordedDecision {
                            kind: d.kind,
                            finding_id: d.finding_id.clone(),
                            severity: d.severity,
                            cites: d.cites.clone(),
                            summary: d.summary.clone(),
                            decision: d.decision,
                            evidence: d.evidence.clone(),
                            entry_id,
                            recorded_at: now.clone(),
                            recorded_by_run_id: recorded_by_run.clone(),
                        }));
                    }
                    ReviewEntryInput::Outcome(o) => {
                        let Some(prior_decision) =
                            decisions_by_finding.get(&o.finding_id.0).copied()
                        else {
                            return Err(Box::new(invalid_params(format!(
                                "Outcome references unknown findingId '{}'; record a decision first.",
                                o.finding_id.0
                            ))));
                        };
                        let outcome = match prior_decision {
                            ReviewDecision::Rebutted => ReviewOutcome::LaterConfirmed,
                            ReviewDecision::Accepted => ReviewOutcome::Unneeded,
                        };
                        appended.push(ReviewRecordedEntry::Outcome(ReviewRecordedOutcome {
                            kind: o.kind,
                            finding_id: o.finding_id.clone(),
                            link: o.link.clone(),
                            entry_id,
                            recorded_at: now.clone(),
                            recorded_by_run_id: recorded_by_run.clone(),
                            outcome,
                        }));
                    }
                }
            }

            ledger.entries.extend(appended.clone());
            if let Some(ref req_id) = input.client_request_id {
                ledger.record_applied_request(req_id.0.clone(), input.entries);
            }
            atomic_write_json(&ledger_path, &ledger).map_err(|err| {
                Box::new(SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to persist review findings: {err}"),
                    true,
                ))
            })?;

            let findings = materialize_review_findings(&ledger.entries);
            Ok((
                ReviewFindingsRecordMcpResult {
                    task_id: input.task_id,
                    review_ledger: ledger.entries,
                    findings,
                },
                appended,
            ))
        },
    )
    .await;

    match result {
        Ok(Ok((payload, newly_appended))) => {
            if !newly_appended.is_empty() {
                let now = crate::util::now_rfc3339();
                let item_run_id = task_card
                    .active_run_id
                    .clone()
                    .unwrap_or_else(|| caller.run_id.clone());
                let summary_text = format!(
                    "Recorded {} review finding {} ({} total findings)",
                    newly_appended.len(),
                    if newly_appended.len() == 1 {
                        "entry"
                    } else {
                        "entries"
                    },
                    payload.findings.len()
                );
                let item = TurnItem {
                    id: ItemId::new(crate::util::new_id("rev_item")),
                    thread_id: task_card.id.clone(),
                    run_id: Some(item_run_id.clone()),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 0,
                    status: TurnItemStatus::Completed,
                    title: Some("Review findings".to_owned()),
                    started_at: Some(now.clone()),
                    completed_at: Some(now.clone()),
                    updated_at: now,
                    body: TurnItemBody::DynamicTool {
                        tool_name: Some("goat_review_findings_record".to_owned()),
                        input: json!({
                            "taskId": &task_card.id,
                            "recordedCount": newly_appended.len(),
                        }),
                        output: Some(json!({
                            "taskId": &task_card.id,
                            "entries": &newly_appended,
                            "findings": &payload.findings,
                        })),
                        output_omitted: None,
                        tool_summary: Some(summary_text),
                        output_meta: None,
                    },
                };
                if let Err(err) = host.append(
                    &task_card.id,
                    vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        run_id: item_run_id,
                        item,
                        engine_locator: None,
                        blob: None,
                    }))],
                ) {
                    tracing::warn!(
                        target: "goat2_host::mcp::extra_dispatch",
                        task_id = %task_card.id,
                        "failed to append UI-visible review findings item: {err}"
                    );
                }
            }
            SurfaceResult::ok(payload)
        }
        Ok(Err(err_res)) => *err_res,
        Err(join_err) => SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            format!("Review findings task failed: {join_err}"),
            true,
        ),
    }
}

async fn handle_review_findings_export(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ReviewFindingsExportArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let from_bound = match args.from.as_deref() {
        Some(raw) => match parse_review_bound(raw) {
            Ok(dt) => Some(dt),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };
    let to_bound = match args.to.as_deref() {
        Some(raw) => match parse_review_bound(raw) {
            Ok(dt) => Some(dt),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };
    if let (Some(f), Some(t)) = (from_bound, to_bound)
        && f >= t
    {
        return invalid_params("from must be strictly before to.");
    }

    let targets: Vec<ThreadCard> = if let Some(ref raw_tid) = args.task_id {
        let trimmed = raw_tid.trim();
        if trimmed.is_empty() {
            return invalid_params("taskId must not be empty.");
        }
        let task_tid = ThreadId::new(trimmed);
        match resolve_thread_target(host, caller, Some(&task_tid)) {
            Ok(card) => vec![card],
            Err(err) => return (*err).into(),
        }
    } else {
        owned_thread_ids(host, caller)
            .into_iter()
            .filter_map(|tid| host.store().card(&tid))
            .collect()
    };

    let data_dir = host.options().data_dir.clone();
    let ledger_dir = data_dir.join(REVIEW_FINDINGS_DIR);
    let mut specs: Vec<(ThreadCard, PathBuf, PathBuf)> = Vec::with_capacity(targets.len());
    for card in targets {
        let filename = match safe_review_task_filename(card.id.as_str()) {
            Ok(name) => name,
            Err(err) => return (*err).into(),
        };
        let path = ledger_dir.join(filename);
        let legacy_path = ledger_dir.join(legacy_review_task_filename(
            caller.thread_id.as_str(),
            card.id.as_str(),
        ));
        specs.push((card, path, legacy_path));
    }

    let single_task_requested = args.task_id.is_some();
    let loaded = tokio::task::spawn_blocking(
        move || -> std::io::Result<Vec<(ThreadCard, PersistedReviewLedger)>> {
            let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::new();
            for (card, path, legacy_path) in specs {
                let read_path = if path.exists() {
                    &path
                } else if legacy_path.exists() {
                    &legacy_path
                } else {
                    if !single_task_requested {
                        continue;
                    }
                    &path
                };
                let ledger = load_review_ledger(read_path, card.id.as_str())?;
                out.push((card, ledger));
            }
            Ok(out)
        },
    )
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())));

    let ledgers = match loaded {
        Ok(l) => l,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to load review findings ledger: {err}"),
                true,
            );
        }
    };

    let mut all_entries: Vec<ReviewRecordedEntry> = Vec::new();
    let mut all_findings: Vec<ReviewFinding> = Vec::new();
    let mut jsonl_lines: Vec<String> = Vec::new();

    for (card, ledger) in ledgers {
        let parent_tid = card.parent.as_ref().map(|p| p.thread_id.clone());
        let parent_model = parent_tid
            .as_ref()
            .and_then(|pid| host.store().card(pid))
            .map(|p| p.engine.model_selection);
        let materialized = materialize_review_findings(&ledger.entries);
        let outcomes_by_finding: HashMap<&str, &ReviewRecordedOutcome> = materialized
            .iter()
            .filter_map(|f| {
                f.latest_outcome
                    .as_ref()
                    .map(|o| (f.decision.finding_id.0.as_str(), o))
            })
            .collect();

        for entry in &ledger.entries {
            if !recorded_at_in_window(entry_recorded_at(entry), from_bound, to_bound) {
                continue;
            }
            let latest_outcome = match entry {
                ReviewRecordedEntry::Decision(d) => {
                    outcomes_by_finding.get(d.finding_id.0.as_str()).copied()
                }
                ReviewRecordedEntry::Outcome(_) => None,
            };
            let line = json!({
                "taskId": &ledger.task_id,
                "parentThreadId": &parent_tid,
                "role": "review",
                "reviewerModel": &card.engine.model_selection,
                "authorModel": &parent_model,
                "entry": entry,
                "latestOutcome": latest_outcome,
            });
            if let Ok(serialized) = serde_json::to_string(&line) {
                jsonl_lines.push(serialized);
            }
            all_entries.push(entry.clone());
        }

        for finding in materialized {
            let decision_in =
                recorded_at_in_window(&finding.decision.recorded_at, from_bound, to_bound);
            let outcome_in = finding
                .latest_outcome
                .as_ref()
                .is_some_and(|o| recorded_at_in_window(&o.recorded_at, from_bound, to_bound));
            if decision_in || outcome_in {
                all_findings.push(finding);
            }
        }
    }

    let count = all_findings.len();
    let jsonl = jsonl_lines.join("\n");
    SurfaceResult::ok(json!({
        "taskId": args.task_id,
        "from": args.from,
        "to": args.to,
        "reviewLedger": all_entries,
        "findings": all_findings,
        "jsonl": jsonl,
        "count": count,
    }))
}

// ------------------------------------------------------------------ Computer Use

fn valid_cua_wire_app(raw: &str, field: &str) -> Result<ComputerUseApp, Box<SurfaceResult>> {
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() {
        return Err(Box::new(invalid_params(format!(
            "Application names in {field} must not be empty."
        ))));
    }
    let candidate = ComputerUseApp { app: trimmed };
    if serde_json::to_value(&candidate).is_err() {
        return Err(Box::new(invalid_params(format!(
            "Application name '{}' in {field} is not valid.",
            raw.trim()
        ))));
    }
    Ok(candidate)
}

fn clean_cua_apps(apps: Option<Vec<String>>) -> Result<Vec<ComputerUseApp>, Box<SurfaceResult>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in apps.unwrap_or_default() {
        let candidate = valid_cua_wire_app(&raw, "apps")?;
        if is_excluded(&candidate.app) {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "app_excluded",
                format!(
                    "Application '{}' cannot be controlled by computer use.",
                    candidate.app
                ),
                false,
            )));
        }
        if seen.insert(app_key(&candidate.app)) {
            out.push(candidate);
        }
    }
    Ok(out)
}

fn clean_cua_revoke_apps(
    apps: Option<Vec<String>>,
) -> Result<Vec<ComputerUseApp>, Box<SurfaceResult>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in apps.unwrap_or_default() {
        let candidate = valid_cua_wire_app(&raw, "revokeApps")?;
        if seen.insert(app_key(&candidate.app)) {
            out.push(candidate);
        }
    }
    Ok(out)
}

fn cua_attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

fn cua_attempt_number(id: &RequestId, base: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        rest.strip_prefix('_')?.parse().ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CuaRequestState {
    None,
    Open(RequestId),
    Decided(AppAnswer),
    ClosedAt(u32),
}

fn cua_request_state_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    base: &RequestId,
    revoke_base: Option<&RequestId>,
) -> CuaRequestState {
    let mut latest: Option<(u32, CuaRequestState, bool)> = None;
    let mut open_revokes = HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(n) = cua_attempt_number(&o.request_id, base)
                    && latest.as_ref().is_none_or(|(m, _, _)| n >= *m)
                {
                    latest = Some((
                        n,
                        CuaRequestState::Open(o.request_id.clone()),
                        o.code_cell_approval.is_some(),
                    ));
                } else if let Some(revoke) = revoke_base
                    && o.run_id.is_none()
                    && o.computer_use_app.is_some()
                    && cua_attempt_number(&o.request_id, revoke).is_some()
                {
                    open_revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(n) = cua_attempt_number(&r.request_id, base)
                    && let Some((_, _, is_code_cell)) = latest
                        .as_ref()
                        .filter(|(m, st, _)| *m == n && matches!(st, CuaRequestState::Open(_)))
                {
                    let is_code_cell = *is_code_cell;
                    // Inside a `goat_run` code cell, `AcceptForSession` escalation is disallowed;
                    // treat it as undecided so it never grants session-wide or run-level access.
                    let next_state =
                        if is_code_cell && r.outcome == RequestOutcome::AcceptForSession {
                            CuaRequestState::ClosedAt(n)
                        } else {
                            match answer_of(&r.outcome) {
                                Some(answer) => CuaRequestState::Decided(answer),
                                None => CuaRequestState::ClosedAt(n),
                            }
                        };
                    latest = Some((n, next_state, is_code_cell));
                } else if open_revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                    && let Some((
                        n,
                        CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow),
                        is_code_cell,
                    )) = &latest
                {
                    let (n, is_code_cell) = (*n, *is_code_cell);
                    latest = Some((n, CuaRequestState::ClosedAt(n), is_code_cell));
                }
            }
            _ => {}
        }
    }
    latest.map_or(CuaRequestState::None, |(_, state, _)| state)
}

async fn read_thread_log_events(
    host: &Host,
    thread_id: &ThreadId,
) -> Result<Vec<LogEvent>, String> {
    let store = host.store().clone();
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || {
        store
            .read_after(&tid, 0)
            .map(|lines| lines.into_iter().map(|l| l.event).collect())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn current_always_allowed(host: &Host, thread_id: &ThreadId) -> Vec<String> {
    if let Some(desk) = host.cua_desk().cloned() {
        let tid = thread_id.clone();
        return tokio::task::spawn_blocking(move || {
            desk.always_allowed_apps(&tid).unwrap_or_default()
        })
        .await
        .unwrap_or_default();
    }
    match read_thread_log_events(host, thread_id).await {
        Ok(events) => always_allowed_apps_in(events.iter(), thread_id),
        Err(_) => Vec::new(),
    }
}

async fn caller_person_started(host: &Host, caller: &Caller) -> bool {
    if let Some(desk) = host.cua_desk() {
        return desk.person_started(&caller.thread_id, &caller.run_id).await;
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return false;
    };
    match read_thread_log_events(host, &caller.thread_id).await {
        Ok(events) => person_started_in(&card, events.iter(), &caller.run_id),
        Err(_) => false,
    }
}

async fn current_app_answer(host: &Host, caller: &Caller, app: &str) -> Option<AppAnswer> {
    if let Some(desk) = host.cua_desk() {
        return desk.answer(&caller.thread_id, &caller.run_id, app).await;
    }
    let events = read_thread_log_events(host, &caller.thread_id).await.ok()?;
    let base = cua_app_request_id(&caller.thread_id, &caller.run_id, app);
    let revoke_base = cua_revoke_request_base(&caller.thread_id, app);
    match cua_request_state_in(events.iter(), &base, Some(&revoke_base)) {
        CuaRequestState::Decided(answer) => Some(answer),
        _ => None,
    }
}

fn revoke_app_without_desk(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
    app: &ComputerUseApp,
) -> Result<(), String> {
    let lines = host
        .store()
        .read_after(thread_id, 0)
        .map_err(|e| e.to_string())?;
    let events = || lines.iter().map(|l| &l.event);
    let key = app_key(&app.app);
    let base = cua_app_request_id(thread_id, run_id, &app.app);
    let revoke_base = cua_revoke_request_base(thread_id, &app.app);
    let is_always = always_allowed_apps_in(events(), thread_id)
        .iter()
        .any(|a| app_key(a) == key);
    let is_run_allowed = matches!(
        cua_request_state_in(events(), &base, Some(&revoke_base)),
        CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow)
    );
    if !is_always && !is_run_allowed {
        return Ok(());
    }
    let next_attempt = events()
        .filter_map(|e| match e {
            LogEvent::RequestOpened(o) => cua_attempt_number(&o.request_id, &revoke_base),
            _ => None,
        })
        .max()
        .map_or(0, |n| n.saturating_add(1));
    let id = cua_attempt_id(&revoke_base, next_attempt);
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval: None,
        computer_use_app: Some(app.clone()),
        opened_at: None,
        request_id: id.clone(),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary: clamp_chars(
            &format!("Always allow revoked: {}", app.app),
            NEEDS_YOU_SUMMARY_MAX_CHARS,
        ),
        context: Some(format!(
            "Revoked computer use access for {} in this conversation.",
            app.app
        )),
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    let resolved = RequestResolved {
        request_id: id,
        outcome: RequestOutcome::Withdrawn,
        option_id: None,
        text: Some(format!("Computer use access revoked for {}.", app.app)),
        answers: None,
    };
    host.append(
        thread_id,
        vec![
            LogEvent::RequestOpened(opened),
            LogEvent::RequestResolved(resolved),
        ],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn is_computer_use_emergency_stopped(host: &Host) -> bool {
    host.inner
        .opts
        .app_engine
        .as_ref()
        .is_some_and(|e| e.control_state().emergency_stopped)
        || host.inner.computer_use_state.borrow().emergency_stopped
}

#[allow(clippy::result_large_err)]
fn check_plan_mode(host: &Host, caller: &Caller, action: &str) -> Result<(), SurfaceResult> {
    if host
        .store()
        .card(&caller.thread_id)
        .is_some_and(|card| crate::core::is_plan_mode_card(&card))
    {
        return Err(crate::core::plan_mode_read_only_error(action));
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn check_cua_available(host: &Host) -> Result<(), SurfaceResult> {
    if !host.inner.settings.get().computer_use_enabled {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "computer_use_disabled",
            "Computer use is turned off in Settings > Computer use.",
            false,
        ));
    }
    if is_computer_use_emergency_stopped(host) {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; a person must resume computer use before requesting or updating app access.",
            false,
        ));
    }
    if !WsHost::serves_computer_use_apps(host) {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "computer_use_unavailable",
            "Computer use desktop app admission is not available on this host.",
            false,
        ));
    }
    Ok(())
}

enum CuaApprovalProgress {
    AllApproved,
    Pending {
        first_request_id: RequestId,
        title: String,
    },
}

#[allow(clippy::too_many_arguments)]
fn build_cua_approval_request_opened(
    host: &Host,
    caller: &Caller,
    id: RequestId,
    app: &ComputerUseApp,
    purpose: Option<&str>,
    minutes: Option<u64>,
    expires_at: Option<String>,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
) -> (RequestOpened, String) {
    let summary = clamp_chars(
        &format!("Allow GOAT to use {}?", app.app),
        NEEDS_YOU_SUMMARY_MAX_CHARS,
    );
    let mut context = format!(
        "GOAT's computer use wants to read and control {} for this conversation.",
        app.app
    );
    if let Some(p) = purpose {
        context.push_str(&format!("\nPurpose: {p}"));
    }
    if let Some(m) = minutes {
        context.push_str(&format!(
            "\nThis approval request expires in {m} minute(s)."
        ));
    }
    let code_cell_approval = active_code_cell
        .map(|ctx| Box::new(host.code_cell_approval_for_request(&caller.thread_id, &id, ctx)));
    let item = if code_cell_approval.is_some() {
        // Inside `goat_run`, CUA approvals are strictly scoped per-request/per-target and never
        // offer session-wide `AcceptForSession` escalation.
        context.push_str("\nApprove: this exact single call only. Decline: not in this run.");
        let clamped_context = clamp_chars(&context, REQUEST_CONTEXT_MAX_CHARS);
        let now = crate::util::now_rfc3339();
        Some(Box::new(TurnItem {
            id: ItemId::new(id.to_string()),
            thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Waiting,
            title: Some(summary.clone()),
            started_at: Some(now.clone()),
            completed_at: None,
            updated_at: now,
            body: TurnItemBody::ApprovalRequest {
                request_id: id.clone(),
                request_kind: ProviderRequestKind::Permission,
                prompt: Some(summary.clone()),
                reason: Some(clamped_context.clone()),
                options: Some(vec![
                    ApprovalOption {
                        decision: ApprovalDecision::Accept,
                        label: "Approve".to_owned(),
                        warning: None,
                    },
                    ApprovalOption {
                        decision: ApprovalDecision::Decline,
                        label: "Decline".to_owned(),
                        warning: None,
                    },
                ]),
            },
        }))
    } else {
        context.push_str(
            "\nApprove: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run.",
        );
        None
    };
    let clamped_context = clamp_chars(&context, REQUEST_CONTEXT_MAX_CHARS);
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval,
        computer_use_app: Some(app.clone()),
        opened_at: None,
        request_id: id,
        run_id: Some(caller.run_id.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.clone(),
        context: Some(clamped_context),
        options: None,
        recommended: None,
        item,
        origin: Some(RequestOrigin::Engine),
        expires_at,
        secret: None,
        handoff: None,
    };
    (opened, summary)
}

#[allow(clippy::too_many_arguments)]
async fn open_cua_app_approvals(
    host: &Host,
    caller: &Caller,
    apps: &[ComputerUseApp],
    purpose: Option<&str>,
    minutes: Option<u64>,
    expires_at: Option<String>,
) -> Result<CuaApprovalProgress, SurfaceResult> {
    let active_code_cell = crate::mcp::code_run::current_active_code_cell();
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return Err(*e),
    };
    check_plan_mode(host, caller, "Computer use")?;
    check_cua_available(host)?;
    let events = read_thread_log_events(host, &caller.thread_id)
        .await
        .map_err(|err| {
            SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read thread log for computer use approval: {err}"),
                true,
            )
        })?;

    let mut to_append: Vec<LogEvent> = Vec::new();
    let mut pending_ids: Vec<(RequestId, String)> = Vec::new();

    for app in apps {
        let base = cua_app_request_id(&caller.thread_id, &caller.run_id, &app.app);
        let revoke_base = cua_revoke_request_base(&caller.thread_id, &app.app);
        match cua_request_state_in(events.iter(), &base, Some(&revoke_base)) {
            CuaRequestState::Decided(AppAnswer::Deny) => {
                return Err(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                ));
            }
            CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => continue,
            CuaRequestState::Open(existing_id) => {
                pending_ids.push((existing_id, format!("Allow GOAT to use {}?", app.app)));
            }
            CuaRequestState::None => {
                let id = cua_attempt_id(&base, 0);
                let (opened, summary) = build_cua_approval_request_opened(
                    host,
                    caller,
                    id.clone(),
                    app,
                    purpose,
                    minutes,
                    expires_at.clone(),
                    active_code_cell.as_ref(),
                );
                to_append.push(LogEvent::RequestOpened(opened));
                pending_ids.push((id, summary));
            }
            CuaRequestState::ClosedAt(n) => {
                let id = cua_attempt_id(&base, n.saturating_add(1));
                let (opened, summary) = build_cua_approval_request_opened(
                    host,
                    caller,
                    id.clone(),
                    app,
                    purpose,
                    minutes,
                    expires_at.clone(),
                    active_code_cell.as_ref(),
                );
                to_append.push(LogEvent::RequestOpened(opened));
                pending_ids.push((id, summary));
            }
        }
    }

    if !to_append.is_empty()
        && let Err(err) = host.append(&caller.thread_id, to_append)
    {
        return Err(SurfaceResult::err(
            ErrorCode::Internal,
            "storage_failed",
            format!("Failed to open computer use approval request: {err}"),
            true,
        ));
    }

    match pending_ids.into_iter().next() {
        Some((first_request_id, title)) => Ok(CuaApprovalProgress::Pending {
            first_request_id,
            title,
        }),
        None => Ok(CuaApprovalProgress::AllApproved),
    }
}

fn is_full_access_user_thread(host: &Host, thread_id: &ThreadId) -> bool {
    host.store().card(thread_id).is_some_and(|card| {
        !crate::core::is_plan_mode_card(&card)
            && card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
            && card.kind == goat2_contracts::ThreadKind::User
            && card.parent.is_none()
            && card.bot_id.is_none()
    })
}

// v1 handlers.ts:27-52 and HtmlRender.ts:625-632. A preview path is read by the
// host only for a full-access caller. Keep permits with blocking reads after a timeout.
async fn prepare_html_preview(
    host: &Host,
    caller: &Caller,
    args: &crate::html_render::preview::PreviewArgs,
) -> Result<(String, Vec<String>), Box<SurfaceResult>> {
    use crate::html_render::{RENDER_DEADLINE, preview};
    let full_access = host
        .store()
        .card(&caller.thread_id)
        .is_some_and(|card| card.engine.runtime_mode == RuntimeMode::FullAccess);
    let source = args.source(full_access).map_err(|e| {
        let denied = e == preview::PreviewInputError::PathDenied;
        Box::new(SurfaceResult::err(
            if denied {
                ErrorCode::PermissionDenied
            } else {
                ErrorCode::InvalidRequest
            },
            if denied {
                "capability_denied"
            } else {
                "invalid_request"
            },
            e.to_string(),
            false,
        ))
    })?;
    let data_dir = host.options().data_dir.clone();
    let result = tokio::time::timeout(RENDER_DEADLINE, async move {
        let permit = crate::core::mcp_ops::render_permits()
            .clone()
            .acquire_owned()
            .await
            .expect("preview permits are never closed");
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            preview::prepare(source, Some(&data_dir), full_access)
        })
        .await
    })
    .await;
    match result {
        Ok(Ok(Ok(page))) => Ok(page),
        Ok(Ok(Err(error))) => Err(Box::new(error.into_result())),
        Ok(Err(_)) => Err(Box::new(SurfaceResult::err(
            ErrorCode::Internal,
            "orchestration_error",
            "The page could not be prepared.",
            false,
        ))),
        Err(_) => Err(Box::new(SurfaceResult::err(
            ErrorCode::Timeout,
            "preview_timeout",
            "The page could not be prepared in time; try again.",
            true,
        ))),
    }
}

struct PreviewProfile(PathBuf);
impl Drop for PreviewProfile {
    fn drop(&mut self) {
        let path = self.0.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || {
                let _ = std::fs::remove_dir_all(path);
            });
        }
    }
}

fn preview_value(
    width: u32,
    result: &crate::html_render::browser_capture::BrowserCapture,
    missing: &[String],
) -> Value {
    // Leave room for the MCP envelope under Antigravity's 8 KiB limit, including JSON escaping.
    const BUDGET: usize = 5500;
    let mut value = json!({"width": width, "contentHeight": result.content_height, "capturedHeight": result.captured_height, "consoleMessageCount": result.console_message_count, "consoleMessages": [], "missingImages": [], "missingImagesOmitted": missing.len(), "consoleMessagesOmitted": result.console_message_count, "screenshot": {"imageRef":"html-preview", "mimeType":"image/png", "width":width, "height":result.captured_height}});
    for path in missing {
        value["missingImages"]
            .as_array_mut()
            .unwrap()
            .push(json!(path));
        if value.to_string().len() > BUDGET {
            value["missingImages"].as_array_mut().unwrap().pop();
            break;
        }
    }
    value["missingImagesOmitted"] =
        json!(missing.len() - value["missingImages"].as_array().unwrap().len());
    for message in &result.console_messages {
        value["consoleMessages"]
            .as_array_mut()
            .unwrap()
            .push(json!(message));
        if value.to_string().len() > BUDGET {
            value["consoleMessages"].as_array_mut().unwrap().pop();
            break;
        }
    }
    value["consoleMessagesOmitted"] = json!(
        result
            .console_message_count
            .saturating_sub(value["consoleMessages"].as_array().unwrap().len())
    );
    value
}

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

async fn handle_html_preview(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    use crate::html_render::{browser_capture, browser_install, preview, public_proxy};
    use base64::Engine as _;
    if host
        .store()
        .card(&caller.thread_id)
        .is_some_and(|card| crate::core::is_plan_mode_card(&card))
    {
        return crate::core::plan_mode_read_only_error("html.preview");
    }
    let args: preview::PreviewArgs = match serde_json::from_value(args) {
        Ok(args) => args,
        Err(error) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                error.to_string(),
                false,
            );
        }
    };
    let (html, missing) = match prepare_html_preview(host, caller, &args).await {
        Ok(page) => page,
        Err(result) => return *result,
    };
    let data_dir = &host.options().data_dir;
    let executable = match browser_install::executable(data_dir).await {
        Ok(path) => path,
        Err(message) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "preview_browser_unavailable",
                message,
                true,
            );
        }
    };
    static BROWSERS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    let _permit = match BROWSERS
        .get_or_init(|| tokio::sync::Semaphore::new(2))
        .acquire()
        .await
    {
        Ok(permit) => permit,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "preview_browser_unavailable",
                "Preview browser is unavailable.",
                true,
            );
        }
    };
    let root = data_dir.join("html-preview-profiles");
    static CLEANED: OnceLock<tokio::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        OnceLock::new();
    {
        let mut cleaned = CLEANED
            .get_or_init(|| tokio::sync::Mutex::new(std::collections::HashSet::new()))
            .lock()
            .await;
        if !cleaned.contains(&root) {
            if browser_install::remove_stale_dirs(&root, "").await.is_err() {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "orchestration_error",
                    "Could not clean stale browser profiles.",
                    false,
                );
            }
            cleaned.insert(root.clone());
        }
    }
    let profile = root.join(format!("{:032x}", rand::random::<u128>()));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if std::fs::create_dir_all(&root).is_err() || builder.create(&profile).is_err() {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "orchestration_error",
            "Could not create a browser profile.",
            false,
        );
    }
    let profile = PreviewProfile(profile);
    let proxy = match public_proxy::PublicProxy::start().await {
        Ok(proxy) => proxy,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "Could not start the preview proxy.",
                true,
            );
        }
    };
    let width = args.width() as u32;
    let no_sandbox = std::env::var_os("GOAT_SERVER_BROWSER_SANDBOX").is_some_and(|v| v == "0");
    let result = browser_capture::capture_html_screenshot(
        &executable,
        &html,
        width,
        args.appearance(),
        proxy.port,
        &profile.0,
        no_sandbox,
    )
    .await;
    let fake_hosts = proxy
        .fake_ip_hosts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    proxy.shutdown().await;
    let mut result = match result {
        Ok(result) => result,
        Err(error) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                error.to_string(),
                !error.is_setup_error(),
            );
        }
    };
    for (host, address) in fake_hosts {
        result.console_message_count += 1;
        result.console_messages.push(browser_capture::ConsoleMessage {
            level: "warning".into(),
            text: format!("DNS returned blocked 198.18.0.0/15 addresses, which may come from Clash or Mihomo fake-IP DNS. Inline the resource, add its host to fake-ip-filter, or switch DNS to redir-host. Affected host: {host} ({address})"),
        });
    }
    let bytes = match base64::engine::general_purpose::STANDARD.decode(&result.png) {
        Ok(bytes) => bytes,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "The browser returned an invalid PNG.",
                false,
            );
        }
    };
    let value = preview_value(width, &result, &missing);
    SurfaceResult::Ok {
        value,
        meta: None,
        images: vec![crate::screen::app_port::AppImage {
            image_ref: "html-preview".into(),
            mime_type: "image/png",
            bytes,
        }],
    }
}

async fn handle_computer_use_request(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ComputerUseRequestArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let purpose = args.purpose.trim().to_owned();
    if purpose.is_empty() {
        return invalid_params("purpose must not be empty.");
    }
    if args.minutes.is_some() && args.timeout_ms.is_some() {
        return invalid_params("Pass either minutes or timeoutMs, not both.");
    }
    let expires_at = if let Some(mins) = args.minutes {
        if !(1..=MAX_CUA_MINUTES).contains(&mins) {
            return invalid_params("minutes must be between 1 and 1440.");
        }
        let duration_ms = (mins * 60_000) as i64;
        Some(
            (chrono::Utc::now() + chrono::Duration::milliseconds(duration_ms))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        )
    } else if let Some(ms) = args.timeout_ms {
        if ms == 0 {
            return invalid_params("timeoutMs must be at least 1.");
        }
        let clamped = ms.min(MAX_CUA_TIMEOUT_MS) as i64;
        Some(
            (chrono::Utc::now() + chrono::Duration::milliseconds(clamped))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        )
    } else {
        None
    };

    let foreground = args.foreground.unwrap_or(false);

    if foreground {
        if args.apps.is_some() {
            return invalid_params("apps must be omitted when foreground is true.");
        }
        return handle_computer_use_foreground_request(
            host,
            caller,
            purpose,
            args.minutes,
            expires_at,
        )
        .await;
    }

    let requested_apps = match clean_cua_apps(args.apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    if requested_apps.is_empty() {
        return invalid_params("apps must name at least one application.");
    }

    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }

    let serves_cua = WsHost::serves_computer_use_apps(host);
    let always_allowed = current_always_allowed(host, &caller.thread_id).await;

    let always_keys: HashSet<String> = always_allowed.iter().map(|a| app_key(a)).collect();
    let person_started = caller_person_started(host, caller).await;
    // Owner policy: in `RuntimeMode::FullAccess`, Computer Use auto-admits all non-excluded apps
    // and actions with zero human approval prompts ONLY for person-started top-level user runs
    // with no explicit same-run denial (keeping excluded-app protection, secure-input password
    // protection, and human emergency stop intact).
    let full_access = person_started && is_full_access_user_thread(host, &caller.thread_id);

    let mut unapproved = Vec::new();

    for app in &requested_apps {
        match current_app_answer(host, caller, &app.app).await {
            Some(AppAnswer::Deny) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
            Some(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => {}
            None if full_access => {}
            None if person_started && always_keys.contains(&app_key(&app.app)) => {}
            None => unapproved.push(app.clone()),
        }
    }

    let app_names: Vec<String> = requested_apps.iter().map(|a| a.app.clone()).collect();
    // Owner policy: in `RuntimeMode::FullAccess` on a person-started non-Plan run, Computer Use
    // auto-admits non-excluded apps with zero human approval prompts while still enforcing
    // explicit `AppAnswer::Deny`, excluded-app protection, Plan mode, and post-fence checks.
    if full_access {
        let fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        for app in &requested_apps {
            if matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::Deny)
            ) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
        }
        let still_full_access = caller_person_started(host, caller).await
            && host.store().card(&caller.thread_id).is_some_and(|card| {
                !crate::core::is_plan_mode_card(&card)
                    && card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
            });
        if still_full_access {
            return SurfaceResult::ok(json!({
                "granted": true,
                "purpose": purpose,
                "apps": app_names,
                "foreground": false,
                "minutes": args.minutes,
                "alwaysAllowedApps": always_allowed,
                "servesComputerUseApps": serves_cua,
            }));
        }
        drop(fenced);
    }

    if unapproved.is_empty() {
        // Fence early grant so an ended/stale run can never be granted computer use.
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        for app in &requested_apps {
            if matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::Deny)
            ) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
        }
        return SurfaceResult::ok(json!({
            "granted": true,
            "purpose": purpose,
            "apps": app_names,
            "foreground": false,
            "minutes": args.minutes,
            "alwaysAllowedApps": always_allowed,
            "servesComputerUseApps": serves_cua,
        }));
    }

    match open_cua_app_approvals(
        host,
        caller,
        &unapproved,
        Some(&purpose),
        args.minutes,
        expires_at.clone(),
    )
    .await
    {
        Ok(CuaApprovalProgress::AllApproved) => SurfaceResult::ok(json!({
            "granted": true,
            "purpose": purpose,
            "apps": app_names,
            "foreground": false,
            "minutes": args.minutes,
            "alwaysAllowedApps": always_allowed,
            "servesComputerUseApps": serves_cua,
        })),
        Ok(CuaApprovalProgress::Pending {
            first_request_id,
            title,
        }) => SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: first_request_id.to_string(),
                kind: "approval".to_owned(),
                title,
                state: "open".to_owned(),
                expires_at,
                target_path: "computer_use.request".to_owned(),
            },
            next: None,
            cell_abort: None,
        },
        Err(err_res) => err_res,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_cua_foreground_approval_request_opened(
    caller: &Caller,
    id: RequestId,
    purpose: &str,
    minutes: Option<u64>,
    expires_at: Option<String>,
) -> (RequestOpened, String) {
    let summary = clamp_chars(
        "Allow GOAT foreground computer use?",
        NEEDS_YOU_SUMMARY_MAX_CHARS,
    );
    let mut context = format!(
        "GOAT's computer use wants temporary foreground desktop control for this run.\nPurpose: {purpose}"
    );
    if let Some(m) = minutes {
        context.push_str(&format!(
            "\nThis approval request expires in {m} minute(s)."
        ));
    }
    context.push_str(
        "\nApprove: this run only (can bring windows to the front and use foreground input). Decline: not in this run.",
    );
    let clamped_context = clamp_chars(&context, REQUEST_CONTEXT_MAX_CHARS);
    let now = crate::util::now_rfc3339();
    let item = Some(Box::new(TurnItem {
        id: ItemId::new(id.to_string()),
        thread_id: caller.thread_id.clone(),
        run_id: Some(caller.run_id.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Waiting,
        title: Some(summary.clone()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: TurnItemBody::ApprovalRequest {
            request_id: id.clone(),
            request_kind: ProviderRequestKind::Permission,
            prompt: Some(summary.clone()),
            reason: Some(clamped_context.clone()),
            options: Some(vec![
                ApprovalOption {
                    decision: ApprovalDecision::Accept,
                    label: "Approve".to_owned(),
                    warning: None,
                },
                ApprovalOption {
                    decision: ApprovalDecision::Decline,
                    label: "Decline".to_owned(),
                    warning: None,
                },
            ]),
        },
    }));
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval: None,
        computer_use_app: None,
        opened_at: None,
        request_id: id,
        run_id: Some(caller.run_id.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.clone(),
        context: Some(clamped_context),
        options: None,
        recommended: None,
        item,
        origin: Some(RequestOrigin::Engine),
        expires_at,
        secret: None,
        handoff: None,
    };
    (opened, summary)
}

async fn handle_computer_use_foreground_request(
    host: &Host,
    caller: &Caller,
    purpose: String,
    minutes: Option<u64>,
    expires_at: Option<String>,
) -> SurfaceResult {
    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }
    let serves_cua = WsHost::serves_computer_use_apps(host);
    let always_allowed = current_always_allowed(host, &caller.thread_id).await;
    let person_started = caller_person_started(host, caller).await;
    let full_access = person_started && is_full_access_user_thread(host, &caller.thread_id);

    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }
    let events = match read_thread_log_events(host, &caller.thread_id).await {
        Ok(events) => events,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read thread log for foreground approval: {err}"),
                true,
            );
        }
    };
    let base = crate::cua::desk::foreground_request_id(&caller.thread_id, &caller.run_id);
    let granted_ok = || {
        SurfaceResult::ok(json!({
            "granted": true,
            "purpose": purpose,
            "apps": [],
            "foreground": true,
            "minutes": minutes,
            "alwaysAllowedApps": always_allowed,
            "servesComputerUseApps": serves_cua,
        }))
    };
    match cua_request_state_in(events.iter(), &base, None) {
        CuaRequestState::Decided(AppAnswer::Deny) => SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "foreground_denied",
            "Foreground computer use was declined in this run.",
            false,
        ),
        CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => granted_ok(),
        CuaRequestState::None if full_access => {
            let still_full_access = caller_person_started(host, caller).await
                && host.store().card(&caller.thread_id).is_some_and(|card| {
                    !crate::core::is_plan_mode_card(&card)
                        && card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
                });
            if still_full_access {
                return granted_ok();
            }
            let id = cua_attempt_id(&base, 0);
            let (opened, title) = build_cua_foreground_approval_request_opened(
                caller,
                id.clone(),
                &purpose,
                minutes,
                expires_at.clone(),
            );
            if let Err(err) = host.append(&caller.thread_id, vec![LogEvent::RequestOpened(opened)])
            {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to open foreground computer use approval request: {err}"),
                    true,
                );
            }
            SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "computer_use.request".to_owned(),
                },
                next: None,
                cell_abort: None,
            }
        }
        CuaRequestState::Open(existing_id) => SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: existing_id.to_string(),
                kind: "approval".to_owned(),
                title: "Allow GOAT foreground computer use?".to_owned(),
                state: "open".to_owned(),
                expires_at,
                target_path: "computer_use.request".to_owned(),
            },
            next: None,
            cell_abort: None,
        },
        CuaRequestState::None => {
            let id = cua_attempt_id(&base, 0);
            let (opened, title) = build_cua_foreground_approval_request_opened(
                caller,
                id.clone(),
                &purpose,
                minutes,
                expires_at.clone(),
            );
            if let Err(err) = host.append(&caller.thread_id, vec![LogEvent::RequestOpened(opened)])
            {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to open foreground computer use approval request: {err}"),
                    true,
                );
            }
            SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "computer_use.request".to_owned(),
                },
                next: None,
                cell_abort: None,
            }
        }
        CuaRequestState::ClosedAt(n) => {
            let id = cua_attempt_id(&base, n.saturating_add(1));
            let (opened, title) = build_cua_foreground_approval_request_opened(
                caller,
                id.clone(),
                &purpose,
                minutes,
                expires_at.clone(),
            );
            if let Err(err) = host.append(&caller.thread_id, vec![LogEvent::RequestOpened(opened)])
            {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to open foreground computer use approval request: {err}"),
                    true,
                );
            }
            SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "computer_use.request".to_owned(),
                },
                next: None,
                cell_abort: None,
            }
        }
    }
}

async fn handle_computer_use_update(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ComputerUseUpdateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.enabled.is_some() {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Thread callers cannot enable or disable host-wide computer use; ask a person in Settings.",
            false,
        );
    }
    let requested_apps = match clean_cua_apps(args.apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    let revoke_apps = match clean_cua_revoke_apps(args.revoke_apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    if requested_apps.is_empty() && revoke_apps.is_empty() {
        return invalid_params("Provide at least one application in apps or revokeApps.");
    }
    let revoke_keys: HashSet<String> = revoke_apps.iter().map(|a| app_key(&a.app)).collect();
    if let Some(overlap) = requested_apps
        .iter()
        .find(|a| revoke_keys.contains(&app_key(&a.app)))
    {
        return invalid_params(format!(
            "Application '{}' cannot appear in both apps and revokeApps.",
            overlap.app
        ));
    }

    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }

    // Check for prior denial on requested apps before mutating any revocations.
    for app in &requested_apps {
        if matches!(
            current_app_answer(host, caller, &app.app).await,
            Some(AppAnswer::Deny)
        ) {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "app_denied",
                format!("Computer use for '{}' was declined in this run.", app.app),
                false,
            );
        }
    }

    let mut revoked = Vec::new();
    {
        // Hold the run fence across revocations (and verify active run on every update).
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        if let Some(desk) = host.cua_desk().cloned() {
            for app in &revoke_apps {
                let desk_clone = desk.clone();
                let tid = caller.thread_id.clone();
                let app_name = app.app.clone();
                match tokio::task::spawn_blocking(move || desk_clone.revoke(&tid, &app_name)).await
                {
                    Ok(Ok(_)) => revoked.push(app.app.clone()),
                    Ok(Err(err)) => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "cua_revoke_failed",
                            format!("Failed to revoke computer use for '{}': {err:?}", app.app),
                            true,
                        );
                    }
                    Err(join_err) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "internal",
                            format!("Computer use revoke task failed: {join_err}"),
                            true,
                        );
                    }
                }
            }
        } else {
            for app in &revoke_apps {
                let host_clone = host.clone();
                let tid = caller.thread_id.clone();
                let run_id = caller.run_id.clone();
                let app_clone = app.clone();
                match tokio::task::spawn_blocking(move || {
                    revoke_app_without_desk(&host_clone, &tid, &run_id, &app_clone)
                })
                .await
                {
                    Ok(Ok(())) => revoked.push(app.app.clone()),
                    Ok(Err(err)) => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "cua_revoke_failed",
                            format!("Failed to revoke computer use for '{}': {err}", app.app),
                            true,
                        );
                    }
                    Err(join_err) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "internal",
                            format!("Computer use revoke task failed: {join_err}"),
                            true,
                        );
                    }
                }
            }
        }
    }

    let always_allowed = current_always_allowed(host, &caller.thread_id).await;
    let always_keys: HashSet<String> = always_allowed.iter().map(|a| app_key(a)).collect();
    let person_started = caller_person_started(host, caller).await;
    let full_access = person_started && is_full_access_user_thread(host, &caller.thread_id);

    if requested_apps.is_empty() {
        return SurfaceResult::ok(json!({
            "updated": true,
            "revokedApps": revoked,
            "allowedApps": always_allowed,
            "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
        }));
    }

    if full_access {
        let fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        for app in &requested_apps {
            if matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::Deny)
            ) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
        }
        let still_full_access = caller_person_started(host, caller).await
            && host.store().card(&caller.thread_id).is_some_and(|card| {
                !crate::core::is_plan_mode_card(&card)
                    && card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
            });
        if still_full_access {
            return SurfaceResult::ok(json!({
                "updated": true,
                "revokedApps": revoked,
                "allowedApps": always_allowed,
                "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
            }));
        }
        drop(fenced);
    }

    let mut needs_approval = Vec::new();
    for app in &requested_apps {
        match current_app_answer(host, caller, &app.app).await {
            Some(AppAnswer::Deny) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
            Some(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => {}
            None if full_access => {}
            None if person_started && always_keys.contains(&app_key(&app.app)) => {}
            None => needs_approval.push(app.clone()),
        }
    }

    if !needs_approval.is_empty() {
        return match open_cua_app_approvals(host, caller, &needs_approval, None, None, None).await {
            Ok(CuaApprovalProgress::AllApproved) => SurfaceResult::ok(json!({
                "updated": true,
                "revokedApps": revoked,
                "allowedApps": always_allowed,
                "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
            })),
            Ok(CuaApprovalProgress::Pending {
                first_request_id,
                title,
            }) => SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: first_request_id.to_string(),
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at: None,
                    target_path: "computer_use.update".to_owned(),
                },
                next: None,
                cell_abort: None,
            },
            Err(err_res) => err_res,
        };
    }

    // Re-verify the run fence before returning updated: true for requested apps (including
    // FullAccess / already-allowed grants) so an ended/stale run is always refused.
    if !requested_apps.is_empty() {
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
    }

    SurfaceResult::ok(json!({
        "updated": true,
        "revokedApps": revoked,
        "allowedApps": always_allowed,
        "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
    }))
}

// ------------------------------------------------------------------ Queue

fn handle_queue_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let fold = host.store().fold(&card.id).unwrap_or_default();
    let held = host.is_queue_held(&card.id);
    SurfaceResult::ok(json!({
        "threadId": card.id,
        "queuedRuns": fold.queued_inputs,
        "items": fold.queued_inputs,
        "held": held,
    }))
}

fn handle_queue_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let fold = host.store().fold(&card.id).unwrap_or_default();
    let Some(item) = fold
        .queued_inputs
        .into_iter()
        .find(|q| q.input_id == args.queued_run_id)
    else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            format!(
                "Queued run '{}' was not found on thread '{}'.",
                args.queued_run_id, card.id
            ),
            false,
        );
    };
    SurfaceResult::ok(json!({
        "threadId": card.id,
        "queuedRun": item,
        "item": item,
        "held": host.is_queue_held(&card.id),
    }))
}

async fn fence_for_target_actor(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, Box<SurfaceResult>> {
    let guard = host.fence(caller).await?;
    // Never hold the caller's own fence while awaiting the caller's own actor: a concurrent
    // Stop or finish_run acquires the same fence inside the actor loop (ABBA deadlock).
    // Checking the fence still rejects an ended run; for child/launched targets we keep
    // holding the guard across the actor call (matching `thread_stop` and `task_cancel`).
    if target == &caller.thread_id {
        drop(guard);
        Ok(None)
    } else {
        Ok(Some(guard))
    }
}

async fn handle_queue_edit(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueEditArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.text.trim().is_empty() {
        return invalid_params("text must not be empty.");
    }
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.edit").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.edit", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qedit"));
    let reply = WsHost::command(
        host,
        Command::EditQueued {
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
            input_id: args.queued_run_id,
            text: args.text,
        },
    )
    .await;
    command_surface(reply)
}

async fn handle_queue_cancel(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueCancelArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.cancel").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.cancel", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qcancel"));
    let reply = WsHost::command(
        host,
        Command::CancelQueued {
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
            input_id: args.queued_run_id,
        },
    )
    .await;
    command_surface(reply)
}

async fn handle_queue_reorder(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueReorderArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.queued_run_id.is_some() == args.queued_run_ids.is_some() {
        return invalid_params(
            "Provide either queuedRunId (with optional beforeRunId) or queuedRunIds.",
        );
    }
    if args.before_run_id.is_some() && args.queued_run_id.is_none() {
        return invalid_params("beforeRunId can only be used with queuedRunId.");
    }
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = validate_queue_reorder_args(&args) {
        return res;
    }
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.reorder").await {
        return res;
    }
    let input_ids = if let Some(moving_id) = args.queued_run_id {
        let fold = host.store().fold(&card.id).unwrap_or_default();
        let mut order: Vec<InputId> = fold.queued_inputs.into_iter().map(|q| q.input_id).collect();
        let Some(pos) = order.iter().position(|id| id == &moving_id) else {
            return SurfaceResult::err(
                ErrorCode::Conflict,
                "not_queued",
                format!("Run '{moving_id}' is not queued."),
                false,
            );
        };
        order.remove(pos);
        if let Some(ref target_id) = args.before_run_id {
            let Some(target_pos) = order.iter().position(|id| id == target_id) else {
                return SurfaceResult::err(
                    ErrorCode::Conflict,
                    "not_queued",
                    format!("Queue target '{target_id}' is not queued."),
                    false,
                );
            };
            order.insert(target_pos, moving_id);
        } else {
            order.push(moving_id);
        }
        order
    } else {
        args.queued_run_ids.unwrap_or_default()
    };
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.reorder", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qreorder"));
    let reply = WsHost::command(
        host,
        Command::ReorderQueued {
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
            input_ids,
        },
    )
    .await;
    command_surface(reply)
}

async fn handle_queue_resume(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueResumeArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.resume").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.resume", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qresume"));
    let reply = WsHost::command(
        host,
        Command::ResumeQueue {
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
        },
    )
    .await;
    command_surface(reply)
}

// ------------------------------------------------------------------ SSH Compatibility

async fn handle_ssh_thread_launch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: SshThreadLaunchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Launching a remote thread") {
        return err_res;
    }
    if args.host.trim().is_empty() {
        return invalid_params("host must not be empty.");
    }
    if args.cwd.trim().is_empty() {
        return invalid_params("cwd must not be empty.");
    }
    if args.title.trim().is_empty() {
        return invalid_params("title must not be empty.");
    }
    let launch_args = ThreadLaunchArgs {
        interaction_mode: None,
        title: args.title,
        host: Some(args.host),
        project_id: None,
        cwd: Some(args.cwd),
        scratch: None,
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: args.message,
        notify_on_completion: None,
        report_delivery: None,
        client_request_id: args.client_request_id,
    };
    if let Err(err) = super::remote_dispatch::precheck_thread_launch(caller, &launch_args) {
        return err;
    }
    McpHost::thread_launch(host, caller, launch_args).await
}

async fn handle_ssh_host_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Err(err) = serde_json::from_value::<SshHostListArgs>(args) {
        return invalid_params(err.to_string());
    }
    match McpHost::machine_status(host, caller, MachineStatusArgs { node_id: None }).await {
        SurfaceResult::Ok { value, .. } => {
            let machines = value
                .get("machines")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let this_machine = value.get("thisMachine").cloned().unwrap_or(Value::Null);
            let hosts: Vec<Value> = machines
                .iter()
                .map(|m| {
                    let machine = m.pointer("/status/machine").cloned().unwrap_or(Value::Null);
                    let node_id = machine
                        .get("nodeId")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let name = machine
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(node_id);
                    json!({
                        "host": node_id,
                        "name": name,
                        "machine": m,
                    })
                })
                .collect();
            SurfaceResult::ok(json!({
                "hosts": hosts,
                "machines": machines,
                "thisMachine": this_machine,
            }))
        }
        other => other,
    }
}

fn select_ssh_host_match(
    target: &str,
    machines: &[Value],
) -> Result<Option<Value>, Box<SurfaceResult>> {
    let exact_id: Vec<Value> = machines
        .iter()
        .filter(|m| {
            m.pointer("/status/machine/nodeId")
                .and_then(Value::as_str)
                .is_some_and(|id| id == target)
        })
        .cloned()
        .collect();
    if exact_id.len() == 1 {
        return Ok(exact_id.into_iter().next());
    }
    if exact_id.len() > 1 {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "ambiguous_host",
            format!("More than one machine matches host id '{target}'."),
            false,
        )));
    }
    let name_matches: Vec<Value> = machines
        .iter()
        .filter(|m| {
            m.pointer("/status/machine/name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        })
        .cloned()
        .collect();
    match name_matches.len() {
        0 => Ok(None),
        1 => Ok(name_matches.into_iter().next()),
        _ => Err(Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "ambiguous_host",
            format!(
                "More than one machine matches host name '{target}'; pass the exact device/node id."
            ),
            false,
        ))),
    }
}

async fn handle_ssh_host_status(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: SshHostStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let target = args.host.trim().to_owned();
    if target.is_empty() {
        return invalid_params("host must not be empty.");
    }
    let direct = McpHost::machine_status(
        host,
        caller,
        MachineStatusArgs {
            node_id: Some(target.clone()),
        },
    )
    .await;
    if let SurfaceResult::Ok { value, .. } = direct {
        return SurfaceResult::ok(json!({
            "host": target,
            "status": value,
        }));
    }

    // Fall back to display-name lookup across fleet machines, failing closed with `ambiguous_host`
    // if multiple machines share the same display name.
    if let SurfaceResult::Ok { value, .. } =
        McpHost::machine_status(host, caller, MachineStatusArgs { node_id: None }).await
        && let Some(machines) = value.get("machines").and_then(Value::as_array)
    {
        match select_ssh_host_match(&target, machines) {
            Ok(Some(matched)) => {
                return SurfaceResult::ok(json!({
                    "host": target,
                    "status": {
                        "thisMachine": value.get("thisMachine").cloned().unwrap_or(Value::Null),
                        "machines": [matched],
                    },
                }));
            }
            Ok(None) => {}
            Err(ambiguous) => return *ambiguous,
        }
    }

    direct
}

async fn handle_ssh_host_prepare(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: SshHostPrepareArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.client_request_id.trim().is_empty() {
        return invalid_params("clientRequestId is required.");
    }
    if let Err(msg) = crate::ssh::host_prepare::validate_ssh_host_alias(&args.host) {
        return invalid_params(msg);
    }
    let ru_caller = mcp_remote_update_caller(host, caller);
    if let Err(err) = crate::remote_update::authorize_remote_update(
        &ru_caller,
        crate::remote_update::RemoteUpdateAction::PreStage,
    ) {
        return remote_update_response_to_surface(
            crate::remote_update_dispatch::RemoteUpdateResponse::from_error(None, err),
        );
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let req = crate::ssh::host_prepare::SshHostPrepareRequest {
        host: args.host,
        archive: args.archive.map(PathBuf::from),
        binary: args.binary.map(PathBuf::from),
        sha256: args.sha256,
        base_url: args.base_url,
        version: args.version,
        data_dir: args.data_dir,
        join_code: args.join_code,
        port: args.port,
        force_upgrade: args.force_upgrade.unwrap_or(false),
    };
    let transport = host.ssh_transport();
    let result = crate::ssh::host_prepare::prepare_host(transport.as_ref(), &req).await;
    match serde_json::to_value(&result) {
        Ok(val) => SurfaceResult::ok(val),
        Err(err) => SurfaceResult::err(
            ErrorCode::Internal,
            "serialize_failed",
            format!("failed to serialize ssh.host_prepare result: {err}"),
            false,
        ),
    }
}

// ------------------------------------------------------------------ Remote Update

fn mcp_remote_update_caller(
    host: &Host,
    caller: &Caller,
) -> crate::remote_update::RemoteUpdateCaller {
    let card = host.store().card(&caller.thread_id);
    let has_parent = card.as_ref().is_some_and(|c| c.parent.is_some());
    let is_user_thread = caller.kind == goat2_contracts::ThreadKind::User
        && card
            .as_ref()
            .is_some_and(|c| c.kind == goat2_contracts::ThreadKind::User);
    let is_child_or_worker = has_parent
        || caller.kind == goat2_contracts::ThreadKind::Worker
        || card
            .as_ref()
            .is_some_and(|c| c.kind == goat2_contracts::ThreadKind::Worker);
    let is_owner_root = is_user_thread && !is_child_or_worker;
    crate::remote_update::RemoteUpdateCaller::mcp_caller(
        caller.thread_id.to_string(),
        is_owner_root,
        is_child_or_worker,
    )
}

fn remote_update_response_to_surface(
    resp: crate::remote_update_dispatch::RemoteUpdateResponse,
) -> SurfaceResult {
    if resp.ok {
        SurfaceResult::ok(resp.data.unwrap_or(Value::Null))
    } else if let Some(err) = resp.error {
        SurfaceResult::err(err.code, err.reason, err.message, false)
    } else {
        SurfaceResult::err(
            ErrorCode::Internal,
            "remote_update_failed",
            "Remote update operation failed.",
            false,
        )
    }
}

async fn handle_remote_update_status(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: RemoteUpdateStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let ru_caller = mcp_remote_update_caller(host, caller);
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: None,
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::Status {
                target: args.target,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}

async fn handle_remote_update_pre_stage(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: RemoteUpdatePreStageArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.client_request_id.trim().is_empty() {
        return invalid_params("clientRequestId is required.");
    }
    let ru_caller = mcp_remote_update_caller(host, caller);
    if let Err(err) = crate::remote_update::authorize_remote_update(
        &ru_caller,
        crate::remote_update::RemoteUpdateAction::PreStage,
    ) {
        return remote_update_response_to_surface(
            crate::remote_update_dispatch::RemoteUpdateResponse::from_error(None, err),
        );
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Remote update pre-stage") {
        return err_res;
    }
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: Some(args.client_request_id),
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::PreStage {
                target: args.target,
                version: args.version,
                transfer_mode: args.transfer_mode,
                staged_path: args.staged_path,
                checksum_sha256: args.checksum_sha256,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}

async fn handle_remote_update_apply_staged_restart(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: RemoteUpdateApplyStagedRestartArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.client_request_id.trim().is_empty() {
        return invalid_params("clientRequestId is required.");
    }
    let ru_caller = mcp_remote_update_caller(host, caller);
    if let Err(err) = crate::remote_update::authorize_remote_update(
        &ru_caller,
        crate::remote_update::RemoteUpdateAction::ApplyStagedRestart,
    ) {
        return remote_update_response_to_surface(
            crate::remote_update_dispatch::RemoteUpdateResponse::from_error(None, err),
        );
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Remote update apply") {
        return err_res;
    }
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: Some(args.client_request_id),
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::ApplyStagedRestart {
                target: args.target,
                expected_version: args.expected_version,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}

async fn handle_remote_update_rollback(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: RemoteUpdateRollbackArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.client_request_id.trim().is_empty() {
        return invalid_params("clientRequestId is required.");
    }
    let ru_caller = mcp_remote_update_caller(host, caller);
    if let Err(err) = crate::remote_update::authorize_remote_update(
        &ru_caller,
        crate::remote_update::RemoteUpdateAction::Rollback,
    ) {
        return remote_update_response_to_surface(
            crate::remote_update_dispatch::RemoteUpdateResponse::from_error(None, err),
        );
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Remote update rollback") {
        return err_res;
    }
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: Some(args.client_request_id),
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::Rollback {
                target: args.target,
                reason: args.reason,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}

// ------------------------------------------------------------------ Tests

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use goat2_contracts::{
        ClientFrame, EngineConfig, InputMode, LaunchLineage, LaunchLineageKind, LaunchLineageVia,
        MachineRef, ModelSelection, ProjectText, ProviderProbeResult, RuntimeMode,
        ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
        ThreadKind,
    };

    use super::*;
    use crate::core::HostOptions;
    use crate::core::commands::{NewThread, create_thread};
    use crate::cua::desk::HostDesk;
    use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    fn sample_probe() -> ProviderProbeResult {
        ProviderProbeResult {
            slash_commands: None,
            skills: None,
            installed: true,
            version: Some("1.0.0".to_owned()),
            installed_version: None,
            cli: None,
            binary_path: None,
            status: ServerProviderState::Ready,
            auth: ServerProviderAuth {
                status: ServerProviderAuthStatus::Authenticated,
                auth_type: None,
                label: None,
                email: None,
                action: None,
                can_logout: None,
                subscription_sharing: None,
                profile_id: None,
                workspace_id: None,
                endpoint: None,
            },
            models: vec![ServerProviderModel {
                slug: "gpt-6.1-terra".to_owned(),
                name: "gpt-6.1-terra".to_owned(),
                short_name: None,
                sub_provider: None,
                aliases: None,
                badge: None,
                is_custom: false,
                is_default: None,
                is_legacy: None,
                supports_text_generation: Some(true),
                capabilities: None,
            }],
            checked_at: "2026-12-01T00:00:00Z".to_owned(),
            message: None,
        }
    }

    async fn make_host_with_desk_and_engine(
        cua_desk: Option<Arc<HostDesk>>,
        app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
    ) -> (Host, FakeEngine, tempfile::TempDir) {
        make_host_with_forge(cua_desk, app_engine, None).await
    }

    async fn make_host_with_forge(
        cua_desk: Option<Arc<HostDesk>>,
        app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
        forge: Option<crate::forge::host::ForgeHostConfig>,
    ) -> (Host, FakeEngine, tempfile::TempDir) {
        make_host_with_forge_in(cua_desk, app_engine, forge, None).await
    }

    async fn make_host_with_forge_in(
        cua_desk: Option<Arc<HostDesk>>,
        app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
        forge: Option<crate::forge::host::ForgeHostConfig>,
        scratch: Option<&Path>,
    ) -> (Host, FakeEngine, tempfile::TempDir) {
        let dir = match scratch {
            Some(path) => tempfile::Builder::new()
                .prefix("host-")
                .tempdir_in(path)
                .unwrap(),
            None => tempfile::tempdir().unwrap(),
        };
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            cua_desk,
            app_engine,
            forge,
            ..HostOptions::new(
                path.clone(),
                1,
                "ui-token".into(),
                path.display().to_string(),
            )
        };
        let (store, _) = LaneAStore::open(&path).unwrap();
        let stall = StallRecorder::open(&path).unwrap();
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_probe(Ok(sample_probe()));
        let factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
        )]
        .into();
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.set_machine(MachineRef {
            node_id: "local-dev".to_owned(),
            name: "Local Dev".to_owned(),
        });
        host.start(&[]).await.unwrap();
        host.command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "init".to_owned(),
            client_request_id: "init-refresh".to_owned(),
            instance_id: None,
            refresh_models: Some(true),
        })
        .await
        .unwrap();
        (host, codex, dir)
    }

    async fn make_host_with_desk(
        cua_desk: Option<Arc<HostDesk>>,
    ) -> (Host, FakeEngine, tempfile::TempDir) {
        make_host_with_desk_and_engine(cua_desk, None).await
    }

    async fn make_host() -> (Host, FakeEngine, tempfile::TempDir) {
        make_host_with_desk(None).await
    }

    async fn start_thread_with_parent_and_mode(
        host: &Host,
        codex: &FakeEngine,
        key: &str,
        cwd: &str,
        parent: Option<ThreadId>,
        text: &str,
        runtime_mode: RuntimeMode,
    ) -> (ThreadId, Caller) {
        let id = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: key.into(),
                kind: if parent.is_some() {
                    ThreadKind::Worker
                } else {
                    ThreadKind::User
                },
                title: Some(key.into()),
                bot_id: None,
                parent,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                }),
                runtime_mode: Some(runtime_mode),
                cwd: Some(cwd.into()),
                text: Some(text.into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        let start = Instant::now();
        let token = loop {
            let token = codex.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == id => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token {
                break token;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let grant = host.grant(&token).expect("token valid");
        let start = Instant::now();
        let caller = loop {
            if let Ok(c) = host.caller(&grant).await {
                break c;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        (id, caller)
    }

    async fn start_thread_with_text(
        host: &Host,
        codex: &FakeEngine,
        key: &str,
        cwd: &str,
        parent: Option<ThreadId>,
        text: &str,
    ) -> (ThreadId, Caller) {
        start_thread_with_parent_and_mode(
            host,
            codex,
            key,
            cwd,
            parent,
            text,
            RuntimeMode::FullAccess,
        )
        .await
    }

    async fn resolve_approval(
        host: &Host,
        thread_id: &ThreadId,
        request_id: &str,
        outcome: RequestOutcome,
        key: &str,
    ) {
        host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: format!("req-{key}"),
            client_request_id: format!("ckey-{key}"),
            thread_id: thread_id.clone(),
            request_id: RequestId::new(request_id),
            outcome,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    }

    fn sample_code_cell(
        path: &str,
        step_index: u32,
        fingerprint: &str,
    ) -> crate::api::ActiveCodeCellCall {
        crate::api::ActiveCodeCellCall {
            cell_id: format!("cell-{step_index}"),
            lineage_id: "lineage-test-1".to_owned(),
            step_index,
            path: path.to_owned(),
            fingerprint: fingerprint.to_owned(),
            call_line: Some(1),
            args_summary: Some("{}".to_owned()),
            completed_steps: Vec::new(),
            redacted_script: Arc::new(format!("await goat.call({path:?}, {{}});")),
        }
    }

    async fn start_thread(
        host: &Host,
        codex: &FakeEngine,
        key: &str,
        cwd: &str,
    ) -> (ThreadId, Caller) {
        start_thread_with_mode(host, codex, key, cwd, RuntimeMode::FullAccess).await
    }

    async fn start_thread_with_mode(
        host: &Host,
        codex: &FakeEngine,
        key: &str,
        cwd: &str,
        runtime_mode: RuntimeMode,
    ) -> (ThreadId, Caller) {
        let id = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: key.into(),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                }),
                runtime_mode: Some(runtime_mode),
                cwd: Some(cwd.into()),
                text: Some("hello".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        let start = Instant::now();
        let token = loop {
            let token = codex.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == id => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token {
                break token;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let grant = host.grant(&token).expect("token valid");
        let start = Instant::now();
        let caller = loop {
            if let Ok(c) = host.caller(&grant).await {
                break c;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        (id, caller)
    }

    #[test]
    fn parse_pr_url_handles_github_gitlab_and_rejects_malformed() {
        let gh = parse_pr_url("https://github.com/acme/goat/pull/42/files").unwrap();
        assert_eq!(gh.host, "github.com");
        assert_eq!(gh.repository, "acme/goat");
        assert_eq!(gh.number.get(), 42);
        assert_eq!(gh.canonical_url, "https://github.com/acme/goat/pull/42");

        let gl =
            parse_pr_url("https://gitlab.example.com/group/sub/repo/-/merge_requests/19").unwrap();
        assert_eq!(gl.host, "gitlab.example.com");
        assert_eq!(gl.repository, "group/sub/repo");
        assert_eq!(gl.number.get(), 19);

        assert!(parse_pr_url("not-a-url").is_err());
        assert!(parse_pr_url("ftp://github.com/acme/goat/pull/42").is_err());
        assert!(parse_pr_url("https://github.com/acme/goat/pull/0").is_err());
        assert!(parse_pr_url("https://github.com/acme/goat/issues/10").is_err());
    }

    #[test]
    fn safe_review_task_filename_rejects_path_traversal_and_is_case_safe() {
        let a = safe_review_task_filename("task_review-1").unwrap();
        let b = safe_review_task_filename("task_review-2").unwrap();
        let upper = safe_review_task_filename("TASK_REVIEW-1").unwrap();
        assert!(a.ends_with(".json"));
        assert_ne!(a, b);
        assert_ne!(a, upper);
        assert!(safe_review_task_filename("../escape").is_err());
        assert!(safe_review_task_filename("a/b").is_err());
        assert!(safe_review_task_filename("a\\b").is_err());
        assert!(safe_review_task_filename("").is_err());
    }

    #[tokio::test]
    async fn review_findings_record_replay_ownership_and_export() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (parent_tid, caller) = start_thread(&host, &codex, "rev-parent", &cwd).await;
        let (review_tid, _review_caller) = start_thread_with_text(
            &host,
            &codex,
            "rev-child",
            &cwd,
            Some(parent_tid.clone()),
            "Act as the review sub-agent for this task. Review changes.",
        )
        .await;
        let (foreign_tid, _) = start_thread(&host, &codex, "foreign-rev-thread", &cwd).await;

        let make_entry = |task_id: &str, req_id: &str| {
            json!({
                "taskId": task_id,
                "entries": [
                    {
                        "kind": "decision",
                        "findingId": "f-1",
                        "severity": "high",
                        "cites": "src/lib.rs:10",
                        "summary": "Unchecked unwrap on user input.",
                        "decision": "rebutted",
                        "evidence": { "kind": "location", "ref": "src/lib.rs:10" }
                    }
                ],
                "clientRequestId": req_id
            })
        };

        // Refuses non-review thread with not_a_review_task.
        let non_review = handle_host(
            &host,
            &caller,
            "review_findings.record",
            make_entry(parent_tid.as_str(), "req-non-review"),
        )
        .await
        .unwrap();
        assert!(matches!(
            non_review,
            SurfaceResult::Error { ref error } if error.reason == "not_a_review_task"
        ));

        // Refuses rebutting a high/critical finding without non-null evidence.
        let missing_evidence = handle_host(
            &host,
            &caller,
            "review_findings.record",
            json!({
                "taskId": review_tid,
                "entries": [
                    {
                        "kind": "decision",
                        "findingId": "f-missing-ev",
                        "severity": "critical",
                        "cites": "src/lib.rs:12",
                        "summary": "Critical bug.",
                        "decision": "rebutted",
                        "evidence": null
                    }
                ],
                "clientRequestId": "req-no-ev"
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            missing_evidence,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
        ));

        // Refuses foreign thread taskId on both record and export.
        let denied_rec = handle_host(
            &host,
            &caller,
            "review_findings.record",
            make_entry(foreign_tid.as_str(), "req-foreign"),
        )
        .await
        .unwrap();
        assert!(matches!(
            denied_rec,
            SurfaceResult::Error { ref error } if error.reason == "not_your_child"
        ));
        let denied_exp = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "taskId": foreign_tid }),
        )
        .await
        .unwrap();
        assert!(matches!(
            denied_exp,
            SurfaceResult::Error { ref error } if error.reason == "not_your_child"
        ));

        // Refuses stale/ended run via fence(caller).
        let mut stale_caller = caller.clone();
        stale_caller.run_id = goat2_contracts::RunId::new("run_ended");
        let fenced = handle_host(
            &host,
            &stale_caller,
            "review_findings.record",
            make_entry(review_tid.as_str(), "req-stale"),
        )
        .await
        .unwrap();
        assert!(matches!(
            fenced,
            SurfaceResult::Error { ref error } if error.reason == "no_active_run"
        ));

        let input = make_entry(review_tid.as_str(), "req-1");
        let first = handle_host(&host, &caller, "review_findings.record", input.clone())
            .await
            .unwrap();
        assert!(first.is_ok(), "{first:?}");
        let SurfaceResult::Ok { value: v1, .. } = first else {
            unreachable!()
        };
        assert_eq!(v1["findings"].as_array().unwrap().len(), 1);
        assert_eq!(v1["reviewLedger"].as_array().unwrap().len(), 1);

        // Persisted item is visible on the task thread's UI timeline log.
        let task_lines = host.store().read_after(&review_tid, 0).unwrap();
        assert!(
            task_lines.iter().any(|l| matches!(
                &l.event,
                LogEvent::ItemCompleted(ic)
                    if matches!(
                        &ic.item.body,
                        TurnItemBody::DynamicTool { tool_name: Some(name), .. }
                            if name == "goat_review_findings_record"
                    )
            )),
            "review_findings.record must append a UI-visible ItemCompleted event to the task log"
        );

        // Idempotent replay with same clientRequestId must not duplicate entries.
        let replay = handle_host(&host, &caller, "review_findings.record", input)
            .await
            .unwrap();
        let SurfaceResult::Ok { value: v2, .. } = replay else {
            panic!("expected ok replay: {replay:?}");
        };
        assert_eq!(v2["reviewLedger"].as_array().unwrap().len(), 1);

        // Record follow-up outcome on rebutted finding -> LaterConfirmed.
        let outcome_res = handle_host(
            &host,
            &caller,
            "review_findings.record",
            json!({
                "taskId": review_tid,
                "entries": [
                    {
                        "kind": "outcome",
                        "findingId": "f-1",
                        "link": { "kind": "commit", "ref": "abc123" }
                    }
                ],
                "clientRequestId": "req-2"
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: v3, .. } = outcome_res else {
            panic!("expected ok outcome: {outcome_res:?}");
        };
        assert_eq!(v3["reviewLedger"].as_array().unwrap().len(), 2);
        assert_eq!(
            v3["findings"][0]["latestOutcome"]["outcome"],
            json!("later_confirmed")
        );

        // Export matches persisted state and includes JSONL output with model metadata.
        let exported = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "taskId": review_tid }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: ve, .. } = exported else {
            panic!("expected ok export: {exported:?}");
        };
        assert_eq!(ve["count"], json!(1));
        assert_eq!(ve["reviewLedger"].as_array().unwrap().len(), 2);
        let jsonl = ve["jsonl"].as_str().expect("jsonl string");
        let lines: Vec<Value> = jsonl
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["taskId"], json!(review_tid));
        assert_eq!(lines[0]["parentThreadId"], json!(parent_tid));
        assert_eq!(lines[0]["role"], json!("review"));
        assert!(lines[0]["reviewerModel"].is_object());
        assert!(lines[0]["authorModel"].is_object());

        // Cross-task export with `{ from, to }` omits out-of-window entries and rejects from >= to.
        let cross = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "from": "2020-01-01", "to": "2099-01-01" }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: vc, .. } = cross else {
            panic!("expected ok cross-task export: {cross:?}");
        };
        assert_eq!(vc["count"], json!(1));

        let empty_window = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "from": "2000-01-01", "to": "2001-01-01" }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: vempty, .. } = empty_window else {
            panic!("expected ok empty window export: {empty_window:?}");
        };
        assert_eq!(vempty["count"], json!(0));
        assert_eq!(vempty["jsonl"], json!(""));

        let inverted = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "from": "2026-06-01", "to": "2026-06-01" }),
        )
        .await
        .unwrap();
        assert!(matches!(
            inverted,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
        ));

        // Corrupt ledger file must surface storage_failed rather than silently overwriting.
        let fname = safe_review_task_filename(review_tid.as_str()).unwrap();
        let ledger_path = host
            .options()
            .data_dir
            .join(REVIEW_FINDINGS_DIR)
            .join(fname);
        std::fs::write(&ledger_path, "{corrupt json").unwrap();
        let corrupt = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "taskId": review_tid }),
        )
        .await
        .unwrap();
        assert!(matches!(
            corrupt,
            SurfaceResult::Error { ref error } if error.reason == "storage_failed"
        ));
    }

    #[tokio::test]
    async fn pull_request_link_list_fencing_and_unavailable_forge() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread(&host, &codex, "pr-thread", &cwd).await;
        let (other_tid, _) = start_thread(&host, &codex, "unrelated-thread", &cwd).await;

        // Refuses unrelated thread.
        let denied = handle_host(
            &host,
            &caller,
            "pull_request.link",
            json!({
                "threadId": other_tid,
                "url": "https://github.com/acme/repo/pull/7"
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            denied,
            SurfaceResult::Error { ref error } if error.reason == "not_your_child"
        ));

        // Refuses ended run via fence(caller).
        let mut stale = caller.clone();
        stale.run_id = goat2_contracts::RunId::new("run_ended");
        let fenced = handle_host(
            &host,
            &stale,
            "pull_request.link",
            json!({ "url": "https://github.com/acme/repo/pull/7" }),
        )
        .await
        .unwrap();
        assert!(matches!(
            fenced,
            SurfaceResult::Error { ref error } if error.reason == "no_active_run"
        ));

        // Link two stacked PRs on caller's thread — neither may clobber the other.
        let linked = handle_host(
            &host,
            &caller,
            "pull_request.link",
            json!({ "url": "https://github.com/acme/repo/pull/7" }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: lv, .. } = linked else {
            panic!("expected ok link: {linked:?}");
        };
        assert_eq!(lv["linked"], json!(true));
        assert_eq!(lv["threadId"], json!(tid));
        assert_eq!(lv["url"], json!("https://github.com/acme/repo/pull/7"));

        let linked_second = handle_host(
            &host,
            &caller,
            "pull_request.link",
            json!({ "url": "https://github.com/acme/repo/pull/8" }),
        )
        .await
        .unwrap();
        assert!(linked_second.is_ok(), "{linked_second:?}");

        // Persisted pr-links.json retains both PRs for the same thread.
        let persisted = load_pr_links(&host.options().data_dir).unwrap();
        assert_eq!(persisted.get(tid.as_str()).unwrap().len(), 2);

        // List PRs shows both linked PRs with watching: false.
        let listed = handle_host(
            &host,
            &caller,
            "pull_request.list",
            json!({ "states": ["open"] }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: list_v, .. } = listed else {
            panic!("expected ok list: {listed:?}");
        };
        assert_eq!(list_v["total"], json!(2));
        let prs = list_v["pullRequests"].as_array().unwrap();
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0]["watching"], json!(false));
        assert_eq!(prs[1]["watching"], json!(false));

        // Cursor pagination honors valid numeric offsets and rejects invalid cursors.
        let paged = handle_host(
            &host,
            &caller,
            "pull_request.list",
            json!({ "cursor": "1" }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: page_v, .. } = paged else {
            panic!("expected ok cursor list: {paged:?}");
        };
        assert_eq!(page_v["total"], json!(2));
        assert_eq!(page_v["pullRequests"].as_array().unwrap().len(), 1);
        let bad_cursor = handle_host(
            &host,
            &caller,
            "pull_request.list",
            json!({ "cursor": "not-a-number" }),
        )
        .await
        .unwrap();
        assert!(matches!(
            bad_cursor,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
        ));

        // Legacy single-entry pr-links.json format remains readable without data loss.
        let legacy_single = persisted.get(tid.as_str()).unwrap()[0].clone();
        let mut legacy_map = BTreeMap::new();
        legacy_map.insert(tid.to_string(), legacy_single);
        atomic_write_json(&host.options().data_dir.join(PR_LINKS_FILE), &legacy_map).unwrap();
        let loaded_legacy = load_pr_links(&host.options().data_dir).unwrap();
        assert_eq!(loaded_legacy.get(tid.as_str()).unwrap().len(), 1);

        // A missing forge cannot establish a baseline; unwatch is idempotent.
        let res = handle_host(&host, &caller, "pull_request.watch", json!({}))
            .await
            .unwrap();
        assert!(
            matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::Unavailable)
        );
        let res = handle_host(&host, &caller, "pull_request.unwatch", json!({}))
            .await
            .unwrap();
        assert!(
            matches!(res, SurfaceResult::Ok { ref value, .. } if value["watching"] == false && value["wasWatching"] == false)
        );

        // Corrupt pr-links.json must return storage_failed rather than silently overwriting.
        std::fs::write(host.options().data_dir.join(PR_LINKS_FILE), "{corrupt").unwrap();
        let corrupt_list = handle_host(&host, &caller, "pull_request.list", json!({}))
            .await
            .unwrap();
        assert!(matches!(
            corrupt_list,
            SurfaceResult::Error { ref error } if error.reason == "storage_failed"
        ));
    }

    #[derive(Clone)]
    struct WatchBackend {
        detail: Arc<Mutex<crate::forge::protocol::PullRequestDetail>>,
        activity: Arc<Mutex<crate::forge::protocol::PullRequestActivity>>,
    }
    #[async_trait::async_trait]
    impl crate::forge::ForgeBackend for WatchBackend {
        async fn read_pull_request(
            &self,
            _: &crate::forge::PullRequestRef,
        ) -> Result<PullRequestSummary, crate::forge::ForgeBackendError> {
            Ok(self.detail.lock().unwrap().summary.clone())
        }
        async fn read_detail(
            &self,
            _: &crate::forge::PullRequestRef,
        ) -> Result<crate::forge::protocol::PullRequestDetail, crate::forge::ForgeBackendError>
        {
            Ok(self.detail.lock().unwrap().clone())
        }
        async fn read_activity(
            &self,
            _: &crate::forge::PullRequestRef,
        ) -> Result<crate::forge::protocol::PullRequestActivity, crate::forge::ForgeBackendError>
        {
            Ok(self.activity.lock().unwrap().clone())
        }
    }

    #[derive(Clone)]
    struct ControlledWatchBackend {
        inner: WatchBackend,
        mode: Arc<std::sync::atomic::AtomicU8>,
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl crate::forge::ForgeBackend for ControlledWatchBackend {
        async fn read_pull_request(
            &self,
            pr: &crate::forge::PullRequestRef,
        ) -> Result<PullRequestSummary, crate::forge::ForgeBackendError> {
            self.inner.read_pull_request(pr).await
        }
        async fn read_detail(
            &self,
            pr: &crate::forge::PullRequestRef,
        ) -> Result<crate::forge::protocol::PullRequestDetail, crate::forge::ForgeBackendError>
        {
            match self.mode.load(std::sync::atomic::Ordering::SeqCst) {
                1 => return Err(Box::new(crate::forge::ForgeError::Transport)),
                2 => {
                    return Err(Box::new(crate::forge::ForgeError::RateLimited {
                        retry_at: None,
                    }));
                }
                3 => {
                    self.started.notify_one();
                    self.release.notified().await;
                }
                _ => {}
            }
            self.inner.read_detail(pr).await
        }
        async fn read_activity(
            &self,
            pr: &crate::forge::PullRequestRef,
        ) -> Result<crate::forge::protocol::PullRequestActivity, crate::forge::ForgeBackendError>
        {
            self.inner.read_activity(pr).await
        }
    }

    fn controlled_watch_backend() -> ControlledWatchBackend {
        let parsed = parse_pr_url("https://github.com/acme/repo/pull/7").unwrap();
        ControlledWatchBackend {
            inner: WatchBackend {
                detail: Arc::new(Mutex::new(crate::forge::protocol::PullRequestDetail {
                    summary: fallback_pr_summary(&parsed),
                    body: None,
                    head_sha: Some("abc".into()),
                    reviewers: None,
                    checks: Some(vec![]),
                    merge_capabilities: None,
                })),
                activity: Arc::new(Mutex::new(crate::forge::protocol::PullRequestActivity {
                    comments: vec![],
                    comments_truncated: false,
                    review_threads_truncated: false,
                    viewer: "agent".into(),
                    check_runs: vec![],
                })),
            },
            mode: Arc::new(std::sync::atomic::AtomicU8::new(0)),
            started: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
        }
    }

    #[tokio::test]
    async fn pull_request_watch_rate_limit_and_eight_failures() {
        use std::sync::atomic::Ordering;
        let backend = controlled_watch_backend();
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let (tid, caller) = start_thread(
            &host,
            &codex,
            "watch-failures",
            &dir.path().display().to_string(),
        )
        .await;
        let url = "https://github.com/acme/repo/pull/7";
        assert!(
            handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
                .await
                .unwrap()
                .is_ok()
        );
        let path = host.options().data_dir.join("pr-watches.json");
        backend.mode.store(2, Ordering::SeqCst);
        let _ = crate::core::pr_watch::sweep(&host).await;
        let mut watches: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(watches[0]["failures"], 0);
        assert!(
            watches[0]["retry_at_ms"].as_i64().unwrap() > chrono::Utc::now().timestamp_millis()
        );
        backend.mode.store(1, Ordering::SeqCst);
        for failure in 1..=8 {
            watches[0]["retry_at_ms"] = json!(0);
            std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
            let _ = crate::core::pr_watch::sweep(&host).await;
            watches = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            if failure < 8 {
                assert_eq!(watches[0]["failures"], failure);
            }
        }
        assert_eq!(watches.as_array().unwrap().len(), 0);
        let wakes: Vec<_> = host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::InputAccepted(input)
                    if input.client_request_id.starts_with("pr-watch:") =>
                {
                    Some(input.text)
                }
                _ => None,
            })
            .collect();
        assert_eq!(wakes.len(), 1);
        assert!(wakes[0].contains("failed to read it from the host 8 times in a row"));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn pull_request_watch_reports_no_checks_once_per_head() {
        let backend = controlled_watch_backend();
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let (tid, caller) = start_thread(
            &host,
            &codex,
            "watch-no-checks",
            &dir.path().display().to_string(),
        )
        .await;
        assert!(
            handle_host(
                &host,
                &caller,
                "pull_request.watch",
                json!({"url":"https://github.com/acme/repo/pull/7"})
            )
            .await
            .unwrap()
            .is_ok()
        );
        let path = host.options().data_dir.join("pr-watches.json");
        let expire = || {
            let mut watches: Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            watches[0]["checks_waiting_since_ms"] =
                json!(chrono::Utc::now().timestamp_millis() - 16 * 60_000);
            std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
        };
        let wakes = || {
            host.store()
                .read_after(&tid, 0)
                .unwrap()
                .into_iter()
                .filter_map(|line| match line.event {
                    LogEvent::InputAccepted(input)
                        if input.client_request_id.starts_with("pr-watch:") =>
                    {
                        Some(input.text)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        expire();
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert_eq!(wakes().len(), 1);
        assert!(wakes()[0].contains("No checks have reported on abc after 16 minutes"));
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert_eq!(wakes().len(), 1);
        backend.inner.detail.lock().unwrap().head_sha = Some("def".into());
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert_eq!(wakes().len(), 1);
        expire();
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert_eq!(wakes().len(), 2);
        assert!(wakes()[1].contains("No checks have reported on def"));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn pull_request_watch_done_between_read_and_delivery_drops_wake() {
        use std::sync::atomic::Ordering;
        let backend = controlled_watch_backend();
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let (tid, caller) = start_thread(
            &host,
            &codex,
            "watch-hanging",
            &dir.path().display().to_string(),
        )
        .await;
        assert!(
            handle_host(
                &host,
                &caller,
                "pull_request.watch",
                json!({"url":"https://github.com/acme/repo/pull/7"})
            )
            .await
            .unwrap()
            .is_ok()
        );
        backend.mode.store(3, Ordering::SeqCst);
        let task_host = host.clone();
        let sweep = tokio::spawn(async move { crate::core::pr_watch::sweep(&task_host).await });
        tokio::time::timeout(Duration::from_secs(10), backend.started.notified())
            .await
            .unwrap();
        host.append(
            &tid,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    settled_override: Some(Some(goat2_contracts::SettledOverride::Settled)),
                    settled_at: Some(Some(crate::util::now_rfc3339())),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
        backend.inner.detail.lock().unwrap().summary.state = PullRequestState::Merged;
        backend.release.notify_one();
        tokio::time::timeout(Duration::from_secs(10), sweep)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!host.store().read_after(&tid, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn pull_request_list_answers_during_hanging_watch_read() {
        use std::sync::atomic::Ordering;
        let backend = controlled_watch_backend();
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let (_tid, caller) = start_thread(
            &host,
            &codex,
            "watch-list-hanging",
            &dir.path().display().to_string(),
        )
        .await;
        assert!(
            handle_host(
                &host,
                &caller,
                "pull_request.watch",
                json!({"url":"https://github.com/acme/repo/pull/7"})
            )
            .await
            .unwrap()
            .is_ok()
        );
        backend.mode.store(3, Ordering::SeqCst);
        let task_host = host.clone();
        let sweep = tokio::spawn(async move { crate::core::pr_watch::sweep(&task_host).await });
        tokio::time::timeout(Duration::from_secs(10), backend.started.notified())
            .await
            .unwrap();
        let list = tokio::time::timeout(
            Duration::from_secs(5),
            handle_host(&host, &caller, "pull_request.list", json!({})),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(list.is_ok());
        backend.release.notify_one();
        tokio::time::timeout(Duration::from_secs(10), sweep)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        host.shutdown().await;
    }

    #[tokio::test]
    async fn pull_request_unwatch_cancels_queued_and_rejects_inflight_wake() {
        use crate::core::actor::{Msg, NewInput};
        use goat2_contracts::InputSource;
        let backend = controlled_watch_backend();
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let (tid, caller) = start_thread(
            &host,
            &codex,
            "watch-cancel",
            &dir.path().display().to_string(),
        )
        .await;
        let url = "https://github.com/acme/repo/pull/7";
        assert!(
            handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
                .await
                .unwrap()
                .is_ok()
        );
        let path = host.options().data_dir.join("pr-watches.json");
        let mut watches: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        watches[0]["pending"] = json!({"id":"pr-watch:queued", "text":"update", "cursor":watches[0]["cursor"], "ended":false});
        std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
        let input = || NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: "update".into(),
            attachments: vec![],
            context_records: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: "pr-watch:queued".into(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
        };
        let ack = crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(input(), tx))
            .await
            .unwrap();
        watches[0]["delivered_wakes"] = json!(["pr-watch:queued"]);
        watches[0]["pending"]["id"] = json!("pr-watch:inflight");
        std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
        assert!(
            handle_host(&host, &caller, "pull_request.unwatch", json!({"url":url}))
                .await
                .unwrap()
                .is_ok()
        );
        let mut inflight = input();
        inflight.client_request_id = "pr-watch:inflight".into();
        assert!(
            crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(inflight, tx))
                .await
                .is_err()
        );
        let lines = host.store().read_after(&tid, 0).unwrap();
        assert!(lines.iter().any(|line| matches!(&line.event, LogEvent::InputChanged(change) if change.input_id == ack.input_id && change.cancelled == Some(true))));
        assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(accepted) if accepted.client_request_id == "pr-watch:queued")).count(), 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn pull_request_stop_cancels_a_final_wake_after_watch_ended() {
        use crate::core::actor::{Msg, NewInput};
        use goat2_contracts::InputSource;
        let backend = controlled_watch_backend();
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let (tid, caller) = start_thread(
            &host,
            &codex,
            "watch-stop-final",
            &dir.path().display().to_string(),
        )
        .await;
        assert!(
            handle_host(
                &host,
                &caller,
                "pull_request.watch",
                json!({"url":"https://github.com/acme/repo/pull/7"})
            )
            .await
            .unwrap()
            .is_ok()
        );
        let path = host.options().data_dir.join("pr-watches.json");
        let mut watches: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        watches[0]["pending"] = json!({"id":"pr-watch:final", "text":"final update", "cursor":watches[0]["cursor"], "ended":true});
        std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: "final update".into(),
            attachments: vec![],
            context_records: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: "pr-watch:final".into(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
        };
        let ack = crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(input, tx))
            .await
            .unwrap();
        std::fs::write(&path, "[]").unwrap();
        crate::core::commands::ask(&host, &tid, |tx| Msg::Stop {
            hold: true,
            reply: Some(tx),
        })
        .await
        .unwrap();
        assert!(host.store().read_after(&tid, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::InputChanged(change) if change.input_id == ack.input_id && change.cancelled == Some(true))));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn pull_request_watch_skips_archived_and_refuses_done_admission() {
        use crate::core::actor::{Msg, NewInput};
        use goat2_contracts::{InputSource, SettledOverride, ThreadChanged};
        let parsed = parse_pr_url("https://github.com/acme/repo/pull/7").unwrap();
        let backend = WatchBackend {
            detail: Arc::new(Mutex::new(crate::forge::protocol::PullRequestDetail {
                summary: fallback_pr_summary(&parsed),
                body: None,
                head_sha: Some("abc".into()),
                reviewers: None,
                checks: Some(vec![]),
                merge_capabilities: None,
            })),
            activity: Arc::new(Mutex::new(crate::forge::protocol::PullRequestActivity {
                comments: vec![],
                comments_truncated: false,
                review_threads_truncated: false,
                viewer: "agent".into(),
                check_runs: vec![],
            })),
        };
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let (tid, caller) = start_thread(
            &host,
            &codex,
            "watch-archive",
            &dir.path().display().to_string(),
        )
        .await;
        let url = "https://github.com/acme/repo/pull/7";
        assert!(
            handle_host(&host, &caller, "pull_request.watch", json!({"url": url}))
                .await
                .unwrap()
                .is_ok()
        );
        let pr = goat2_contracts::PullRequestRef {
            host: parsed.host,
            repository: parsed.repository,
            number: parsed.number,
        };
        host.append(
            &tid,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(Some(crate::util::now_rfc3339())),
                ..Default::default()
            }))],
        )
        .unwrap();
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert!(
            !crate::core::pr_watch::watching(&host, &tid, &pr)
                .await
                .unwrap()
        );
        let refused = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap();
        assert!(
            matches!(refused, SurfaceResult::Error { ref error } if error.message == format!("Thread {tid} is settled or archived and cannot watch pull requests."))
        );

        // A sweep may have selected a watch just before the card became Done.
        host.append(
            &tid,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(None),
                settled_override: Some(Some(SettledOverride::Settled)),
                settled_at: Some(Some(crate::util::now_rfc3339())),
                ..Default::default()
            }))],
        )
        .unwrap();
        let refused = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap();
        assert!(
            matches!(refused, SurfaceResult::Error { ref error } if error.message == format!("Thread {tid} is settled or archived and cannot watch pull requests."))
        );
        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: "watch update".into(),
            attachments: vec![],
            context_records: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: "pr-watch:race".into(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
        };
        assert!(
            crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(input, tx))
                .await
                .is_err()
        );
        let card = host.store().card(&tid).unwrap();
        assert_eq!(card.settled_override, Some(SettledOverride::Settled));
        assert!(!host.store().read_after(&tid, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id == "pr-watch:race")));
        host.append(
            &tid,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                settled_override: Some(None),
                settled_at: Some(None),
                ..Default::default()
            }))],
        )
        .unwrap();
        assert!(
            handle_host(&host, &caller, "pull_request.watch", json!({"url": url}))
                .await
                .unwrap()
                .is_ok()
        );
        crate::core::commands::ask(&host, &tid, |tx| Msg::Stop {
            hold: true,
            reply: Some(tx),
        })
        .await
        .unwrap();
        assert!(
            !crate::core::pr_watch::watching(&host, &tid, &pr)
                .await
                .unwrap()
        );
        host.shutdown().await;
    }
    #[tokio::test]
    async fn pull_request_watch_wakes_once_and_unwatch_stops_polling() {
        use crate::forge::protocol::{
            PullRequestActivity, PullRequestCheck, PullRequestDetail, PullRequestRemark,
        };
        let parsed = parse_pr_url("https://github.com/acme/repo/pull/7").unwrap();
        let backend = WatchBackend {
            detail: Arc::new(Mutex::new(PullRequestDetail {
                summary: fallback_pr_summary(&parsed),
                body: None,
                head_sha: Some("abc".into()),
                reviewers: None,
                checks: Some(vec![PullRequestCheck {
                    name: "build".into(),
                    status: "pending".into(),
                    description: None,
                    url: None,
                    required: Some(true),
                    placeholder: None,
                }]),
                merge_capabilities: None,
            })),
            activity: Arc::new(Mutex::new(PullRequestActivity {
                comments: vec![],
                comments_truncated: false,
                review_threads_truncated: false,
                viewer: "agent".into(),
                check_runs: vec![],
            })),
        };
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
            ..Default::default()
        };
        let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread(&host, &codex, "watch-thread", &cwd).await;
        let url = "https://github.com/acme/repo/pull/7";
        let watch = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap();
        assert!(
            matches!(watch, SurfaceResult::Ok { ref value, .. } if value["watching"] == true && value["wasWatching"] == false)
        );
        let mut original = fallback_pr_summary(&parsed);
        original.title = "Preserved title".into();
        let second =
            fallback_pr_summary(&parse_pr_url("https://github.com/acme/repo/pull/8").unwrap());
        for summary in [original, second] {
            host.forge()
                .link_thread_pr(tid.clone(), PathBuf::from(&cwd), summary.clone());
            save_pr_link(
                &host.options().data_dir,
                PersistedPrLink {
                    thread_id: tid.clone(),
                    cwd: PathBuf::from(&cwd),
                    summary,
                    linked_at: crate::util::now_rfc3339(),
                },
            )
            .unwrap();
        }
        let repeat = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap();
        assert!(
            matches!(repeat, SurfaceResult::Ok { ref value, .. } if value["wasWatching"] == true)
        );
        let links = host.forge().linked_thread_prs(&tid);
        assert_eq!(
            links
                .iter()
                .find(|entry| entry.summary.number.get() == 7)
                .unwrap()
                .summary
                .title,
            "Preserved title"
        );
        let invalid = handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({"url":"not a url"}),
        )
        .await
        .unwrap();
        assert!(
            matches!(invalid, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest)
        );
        crate::core::pr_watch::sweep(&host).await.unwrap();
        let wakes = || {
            host.store().read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))).count()
        };
        assert_eq!(wakes(), 0);
        backend.detail.lock().unwrap().checks.as_mut().unwrap()[0].status = "success".into();
        backend
            .activity
            .lock()
            .unwrap()
            .comments
            .push(PullRequestRemark {
                id: "review:1".into(),
                kind: "review".into(),
                author: Some(goat2_contracts::PullRequestActor {
                    login: "reviewer".into(),
                    name: None,
                    avatar_url: None,
                    is_bot: None,
                }),
                body: "approved".into(),
                created_at: "2099-01-01T00:00:00Z".into(),
                edited_at: None,
                url: None,
                path: None,
                review_state: Some("APPROVED".into()),
            });
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert_eq!(wakes(), 1);
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert_eq!(wakes(), 1);
        let removed = handle_host(&host, &caller, "pull_request.unwatch", json!({"url":url}))
            .await
            .unwrap();
        assert!(
            matches!(removed, SurfaceResult::Ok { ref value, .. } if value["wasWatching"] == true)
        );
        backend.activity.lock().unwrap().comments[0].edited_at =
            Some("2099-01-02T00:00:00Z".into());
        crate::core::pr_watch::sweep(&host).await.unwrap();
        assert_eq!(wakes(), 1);

        // A new watch and its cursor survive closing and reopening the host.
        let again = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap();
        assert!(again.is_ok(), "{again:?}");
        host.shutdown().await;
        drop(host);
        let forge = crate::forge::host::ForgeHostConfig {
            service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
            ..Default::default()
        };
        let opts = HostOptions {
            forge: Some(forge),
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(dir.path().to_owned(), 2, "ui-token".into(), cwd.clone())
        };
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let restarted = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        restarted.start(&[]).await.unwrap();
        let pr = goat2_contracts::PullRequestRef {
            host: parsed.host,
            repository: parsed.repository,
            number: parsed.number,
        };
        assert!(
            crate::core::pr_watch::watching(&restarted, &tid, &pr)
                .await
                .unwrap()
        );
        crate::core::pr_watch::sweep(&restarted).await.unwrap();
        let count = restarted.store().read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))).count();
        assert_eq!(count, 1, "restart must not repeat an unchanged wake");
        backend.detail.lock().unwrap().summary.state = PullRequestState::Merged;
        crate::core::pr_watch::sweep(&restarted).await.unwrap();
        assert!(
            !crate::core::pr_watch::watching(&restarted, &tid, &pr)
                .await
                .unwrap()
        );
        let count = restarted.store().read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))).count();
        assert_eq!(count, 2, "merge produces one final wake");
        restarted.shutdown().await;
    }

    #[tokio::test]
    #[ignore = "read-only live GitHub proof; requires gh authentication and helper dependencies"]
    async fn pull_request_watch_live_public_cycle() {
        use crate::forge::credentials::{
            CredentialError, CredentialMetadata, CredentialSnapshot, CredentialSource,
        };
        use crate::forge::helper::{HelperBackend, HelperConfig};
        struct Source(CredentialSnapshot);
        #[async_trait::async_trait]
        impl CredentialSource for Source {
            async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
                Ok(self.0.clone())
            }
        }
        let output = std::process::Command::new("gh")
            .args(["auth", "token", "--hostname", "github.com"])
            .output()
            .expect("gh must be available");
        assert!(output.status.success(), "gh authentication unavailable");
        let token = String::from_utf8(output.stdout)
            .map_err(|_| "gh returned invalid UTF-8")
            .unwrap();
        let viewer = std::process::Command::new("gh")
            .args(["api", "--hostname", "github.com", "user", "--jq", ".login"])
            .output()
            .expect("gh must be available");
        assert!(viewer.status.success(), "gh viewer unavailable");
        let viewer = String::from_utf8(viewer.stdout)
            .map_err(|_| "gh returned invalid UTF-8")
            .unwrap();
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some(viewer.trim().to_owned()),
                secret_kind: None,
            },
            crate::secrets::SecretValue::new(token.trim().to_owned()),
        )
        .unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let helper = Arc::new(HelperBackend::new(HelperConfig {
            program: "/usr/bin/node".into(),
            args: vec![
                "--experimental-strip-types".into(),
                "--import".into(),
                root.join("apps/forge-helper/test/support/v1Hooks.ts")
                    .into_os_string(),
                root.join("apps/forge-helper/src/main.ts").into_os_string(),
            ],
            initialize: json!({"protocol":1,"driver":"v1"}),
            timeout: Duration::from_secs(60),
            initialization_timeout: Some(Duration::from_secs(60)),
            run_as_node: false,
        }));
        let forge = crate::forge::host::ForgeHostConfig {
            helper: Some(helper),
            credential_source: Some(Arc::new(Source(snapshot))),
            ..Default::default()
        };
        let scratch = PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/l4/prwatch");
        std::fs::create_dir_all(&scratch).unwrap();
        let (host, codex, dir) =
            make_host_with_forge_in(None, None, Some(forge), Some(&scratch)).await;
        let (tid, caller) = start_thread(
            &host,
            &codex,
            "live-watch",
            &dir.path().display().to_string(),
        )
        .await;
        let url = "https://github.com/cli/cli/pull/14196";
        let watch = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap();
        assert!(watch.is_ok(), "watch failed: {watch:?}");
        crate::core::pr_watch::sweep(&host).await.unwrap();
        let parsed = parse_pr_url(url).unwrap();
        let pr = goat2_contracts::PullRequestRef {
            host: parsed.host,
            repository: parsed.repository,
            number: parsed.number,
        };
        let (_, detail) = host
            .forge()
            .pull_request_get(dir.path().to_owned(), pr.clone(), true, true)
            .await
            .unwrap();
        let activity = host
            .forge()
            .pull_request_activity(dir.path().to_owned(), pr)
            .await
            .unwrap();
        assert!(!activity.comments_truncated && !activity.review_threads_truncated);
        for kind in ["review", "issue-comment", "review-comment"] {
            assert!(
                activity.comments.iter().any(|remark| remark.kind == kind),
                "missing {kind}"
            );
        }
        assert!(!detail.as_ref().unwrap().checks.as_ref().unwrap().is_empty());
        assert!(
            !activity.check_runs.is_empty(),
            "live PR must expose check runs"
        );
        assert!(
            activity
                .check_runs
                .iter()
                .all(|run| !run.id.is_empty() && !run.status.is_empty())
        );
        assert!(
            activity
                .check_runs
                .iter()
                .any(|run| run.started_at.is_some() || run.completed_at.is_some())
        );
        assert!(activity.check_runs.iter().any(|run| run.author.is_some()));
        let evidence = json!({"url":url, "threadId":tid, "cycle":"completed", "detail":detail, "activity":activity});
        std::fs::write(
            scratch.join("public-pr-watch-cycle.json"),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
        host.shutdown().await;
    }

    #[tokio::test]
    async fn queue_list_read_edit_reorder_cancel_and_resume() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread(&host, &codex, "queue-thread", &cwd).await;

        // Enqueue two inputs while the first run is active.
        for (i, text) in ["first queued", "second queued"].into_iter().enumerate() {
            host.command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: format!("qreq-{i}"),
                client_request_id: format!("qkey-{i}"),
                thread_id: tid.clone(),
                text: text.to_owned(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
            })
            .await
            .unwrap();
        }

        let listed = handle_host(&host, &caller, "queue.list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: lv, .. } = listed else {
            panic!("expected ok queue.list: {listed:?}");
        };
        let runs = lv["queuedRuns"].as_array().unwrap();
        assert_eq!(runs.len(), 2);
        let id1 = runs[0]["inputId"].as_str().unwrap().to_owned();
        let id2 = runs[1]["inputId"].as_str().unwrap().to_owned();

        // queue.read
        let read = handle_host(&host, &caller, "queue.read", json!({ "queuedRunId": id1 }))
            .await
            .unwrap();
        assert!(read.is_ok(), "{read:?}");

        // queue.edit
        let edited = handle_host(
            &host,
            &caller,
            "queue.edit",
            json!({ "queuedRunId": id1, "text": "updated first", "clientRequestId": "e1" }),
        )
        .await
        .unwrap();
        assert!(edited.is_ok(), "{edited:?}");

        // queue.reorder with explicit queuedRunIds
        let reordered = handle_host(
            &host,
            &caller,
            "queue.reorder",
            json!({ "queuedRunIds": [id2.clone(), id1.clone()], "clientRequestId": "ro1" }),
        )
        .await
        .unwrap();
        assert!(reordered.is_ok(), "{reordered:?}");

        // queue.reorder with `{ queuedRunId, beforeRunId }` moves id1 back before id2.
        let moved_front = handle_host(
            &host,
            &caller,
            "queue.reorder",
            json!({ "queuedRunId": id1.clone(), "beforeRunId": id2.clone(), "clientRequestId": "ro2" }),
        )
        .await
        .unwrap();
        assert!(moved_front.is_ok(), "{moved_front:?}");
        let listed_after_front = handle_host(&host, &caller, "queue.list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: lfv, .. } = listed_after_front else {
            panic!("expected ok queue.list: {listed_after_front:?}");
        };
        assert_eq!(lfv["queuedRuns"][0]["inputId"], json!(id1));
        assert_eq!(lfv["queuedRuns"][1]["inputId"], json!(id2));

        // queue.reorder with `{ queuedRunId }` (beforeRunId omitted) moves id1 to the end.
        let moved_end = handle_host(
            &host,
            &caller,
            "queue.reorder",
            json!({ "queuedRunId": id1.clone(), "clientRequestId": "ro3" }),
        )
        .await
        .unwrap();
        assert!(moved_end.is_ok(), "{moved_end:?}");
        let listed_after_end = handle_host(&host, &caller, "queue.list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: lev, .. } = listed_after_end else {
            panic!("expected ok queue.list: {listed_after_end:?}");
        };
        assert_eq!(lev["queuedRuns"][0]["inputId"], json!(id2));
        assert_eq!(lev["queuedRuns"][1]["inputId"], json!(id1));

        // queue.reorder validation: self-move, ambiguous both-fields, and non-queued target.
        let self_move = handle_host(
            &host,
            &caller,
            "queue.reorder",
            json!({ "queuedRunId": id1.clone(), "beforeRunId": id1.clone() }),
        )
        .await
        .unwrap();
        assert!(matches!(
            self_move,
            SurfaceResult::Error { ref error } if error.reason == "invalid_params"
        ));
        let both_modes = handle_host(
            &host,
            &caller,
            "queue.reorder",
            json!({ "queuedRunId": id1.clone(), "queuedRunIds": [id1.clone(), id2.clone()] }),
        )
        .await
        .unwrap();
        assert!(matches!(
            both_modes,
            SurfaceResult::Error { ref error } if error.reason == "invalid_params"
        ));
        let not_queued = handle_host(
            &host,
            &caller,
            "queue.reorder",
            json!({ "queuedRunId": "inp_nonexistent" }),
        )
        .await
        .unwrap();
        assert!(matches!(
            not_queued,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Conflict && error.reason == "not_queued"
        ));

        // queue.cancel
        let cancelled = handle_host(
            &host,
            &caller,
            "queue.cancel",
            json!({ "queuedRunId": id2 }),
        )
        .await
        .unwrap();
        assert!(cancelled.is_ok(), "{cancelled:?}");

        let after = handle_host(&host, &caller, "queue.list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: av, .. } = after else {
            panic!("expected ok queue.list: {after:?}");
        };
        assert_eq!(av["queuedRuns"].as_array().unwrap().len(), 1);
        assert_eq!(av["queuedRuns"][0]["text"], json!("updated first"));

        // queue.resume
        let resumed = handle_host(&host, &caller, "queue.resume", json!({}))
            .await
            .unwrap();
        assert!(resumed.is_ok(), "{resumed:?}");

        // Stale/ended caller run is refused by fence(caller) on all queue writes.
        let mut stale = caller.clone();
        stale.run_id = goat2_contracts::RunId::new("run_ended");
        for (path, payload) in [
            ("queue.edit", json!({ "queuedRunId": id1, "text": "nope" })),
            ("queue.cancel", json!({ "queuedRunId": id1 })),
            ("queue.reorder", json!({ "queuedRunIds": [id1] })),
            ("queue.resume", json!({})),
        ] {
            let fenced = handle_host(&host, &stale, path, payload).await.unwrap();
            assert!(
                matches!(fenced, SurfaceResult::Error { ref error } if error.reason == "no_active_run"),
                "{path} must enforce fence(caller), got {fenced:?}"
            );
        }
    }

    #[tokio::test]
    async fn self_targeted_queue_write_does_not_deadlock_with_concurrent_stop() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread(&host, &codex, "queue-stop-race", &cwd).await;

        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "qrace-1".into(),
            client_request_id: "qrace-key-1".into(),
            thread_id: tid.clone(),
            text: "queued item".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();

        let listed = handle_host(&host, &caller, "queue.list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: lv, .. } = listed else {
            panic!("expected ok queue.list: {listed:?}");
        };
        let input_id = lv["queuedRuns"][0]["inputId"].as_str().unwrap().to_owned();

        // Reproduce the exact ABBA race:
        // 1. Hold the caller's fence.
        // 2. Start a self-targeted `queue.edit` (which awaits the fence first).
        // 3. Enqueue `Msg::Stop` on the actor (whose stop/finish_run also awaits the fence).
        // 4. Release the fence and verify `queue.edit` completes promptly without deadlocking.
        let fence_guard = host.fence_lock(&tid).lock_owned().await;
        let host_clone = host.clone();
        let caller_clone = caller.clone();
        let edit_task = tokio::spawn(async move {
            handle_host(
                &host_clone,
                &caller_clone,
                "queue.edit",
                json!({ "queuedRunId": input_id, "text": "edited during stop race" }),
            )
            .await
        });
        // Yield so `edit_task` parks on `fence_lock` before `Msg::Stop` is queued.
        tokio::task::yield_now().await;
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        assert!(host.send(
            &tid,
            crate::core::actor::Msg::Stop {
                hold: false,
                reply: Some(stop_tx),
            }
        ));
        tokio::task::yield_now().await;
        drop(fence_guard);

        let edit_res = tokio::time::timeout(std::time::Duration::from_secs(5), edit_task)
            .await
            .expect("self-targeted queue.edit deadlocked against concurrent Msg::Stop")
            .expect("queue.edit task panicked");
        assert!(edit_res.is_some());
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), stop_rx)
            .await
            .expect("Msg::Stop reply deadlocked");
    }

    #[tokio::test]
    async fn computer_use_request_opens_approval_handoff_and_refuses_excluded_app() {
        let (host, codex, dir) = make_host_with_desk(Some(Arc::new(HostDesk::default()))).await;
        let cwd = dir.path().display().to_string();
        for (idx, mode) in [RuntimeMode::ApprovalRequired, RuntimeMode::Auto]
            .into_iter()
            .enumerate()
        {
            let (_, caller) =
                start_thread_with_mode(&host, &codex, &format!("cua-thread-{idx}"), &cwd, mode)
                    .await;

            // Excluded app refused immediately.
            let excluded = handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({
                    "purpose": "Inspect secrets",
                    "apps": ["com.1password.1password"]
                }),
            )
            .await
            .unwrap();
            assert!(matches!(
                excluded,
                SurfaceResult::Error { ref error } if error.reason == "app_excluded"
            ));

            // Normal app opens person-only approval handoff outside FullAccess.
            let req = handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({
                    "purpose": "Check document layout",
                    "apps": ["com.apple.TextEdit"],
                    "clientRequestId": format!("cua-{idx}")
                }),
            )
            .await
            .unwrap();
            assert!(matches!(
                req,
                SurfaceResult::NeedsHuman { ref handoff, .. }
                    if handoff.target_path == "computer_use.request"
            ));
        }
    }

    #[tokio::test]
    async fn computer_use_request_and_update_auto_admit_in_full_access_with_zero_approval_prompts()
    {
        let (host, codex, dir) = make_host_with_desk(Some(Arc::new(HostDesk::default()))).await;
        let cwd = dir.path().display().to_string();
        let (thread_id, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-full-access",
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;

        // Excluded password managers remain refused even in FullAccess.
        let excluded = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Inspect secrets",
                "apps": ["com.1password.1password"]
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            excluded,
            SurfaceResult::Error { ref error } if error.reason == "app_excluded"
        ));

        // Non-excluded apps auto-admit immediately in FullAccess with 0 approval prompts.
        let req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Compute sum in Calculator",
                "apps": ["com.apple.calculator"],
                "clientRequestId": "cua-fa-1"
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value, .. } = req else {
            panic!("expected immediate Ok in FullAccess, got {req:?}");
        };
        assert_eq!(value["granted"], json!(true));
        assert_eq!(value["apps"], json!(["com.apple.calculator"]));

        // A request without an app list is refused even in FullAccess: whole-desktop control is
        // not available, so apps must be named.
        let general = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "General desktop verification",
                "clientRequestId": "cua-fa-2"
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                general,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
            ),
            "expected invalid_params for a request without apps, got {general:?}"
        );

        // computer_use.update also auto-admits in FullAccess with 0 approval prompts.
        let updated = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({
                "apps": ["com.apple.TextEdit"],
                "clientRequestId": "cua-fa-3"
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: upd_val, .. } = updated else {
            panic!("expected immediate Ok for update in FullAccess, got {updated:?}");
        };
        assert_eq!(upd_val["updated"], json!(true));

        let fold = host.store().fold(&thread_id).unwrap();
        assert!(
            fold.open_requests.is_empty(),
            "FullAccess computer_use.request/update must open 0 approval requests: {:?}",
            fold.open_requests
        );
    }

    #[tokio::test]
    async fn computer_use_full_access_honors_same_run_deny_blocks_unattended_and_fences_update() {
        let desk = Arc::new(HostDesk::default());
        let (host, codex, dir) = make_host_with_desk(Some(desk.clone())).await;
        let cwd = dir.path().display().to_string();
        let (thread_id, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-fa-harden",
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;

        // 1. Explicit same-run Deny MUST override FullAccess in both computer_use.request and
        //    computer_use.update.
        let deny_req_id = cua_app_request_id(&thread_id, &caller.run_id, "com.apple.TextEdit");
        host.append(
            &thread_id,
            vec![
                LogEvent::RequestOpened(RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    code_cell_approval: None,
                    computer_use_app: Some(ComputerUseApp {
                        app: "com.apple.TextEdit".to_owned(),
                    }),
                    opened_at: None,
                    request_id: deny_req_id.clone(),
                    run_id: Some(caller.run_id.clone()),
                    item_id: None,
                    kind: RequestKind::Approval,
                    summary: "Allow GOAT to use com.apple.TextEdit?".to_owned(),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: Some(RequestOrigin::Engine),
                    expires_at: None,
                    secret: None,
                    handoff: None,
                }),
                LogEvent::RequestResolved(RequestResolved {
                    request_id: deny_req_id,
                    outcome: RequestOutcome::Decline,
                    option_id: None,
                    text: None,
                    answers: None,
                }),
            ],
        )
        .unwrap();

        let denied_req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Edit document",
                "apps": ["com.apple.TextEdit"],
                "clientRequestId": "cua-fa-deny-req"
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                denied_req,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
            ),
            "FullAccess computer_use.request must honor same-run Deny, got {denied_req:?}"
        );

        let denied_upd = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({
                "apps": ["com.apple.TextEdit"],
                "clientRequestId": "cua-fa-deny-upd"
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                denied_upd,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
            ),
            "FullAccess computer_use.update must honor same-run Deny, got {denied_upd:?}"
        );

        // 2. computer_use.update in FullAccess MUST enforce host.fence(caller) for stale runs.
        let mut stale = caller.clone();
        stale.run_id = RunId::new("run_stale_fa_update");
        let fenced_upd = handle_host(
            &host,
            &stale,
            "computer_use.update",
            json!({
                "apps": ["com.apple.calculator"],
                "clientRequestId": "cua-fa-stale-upd"
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                fenced_upd,
                SurfaceResult::Error { ref error } if error.reason == "no_active_run"
            ),
            "FullAccess computer_use.update must reject stale/ended run via fence, got {fenced_upd:?}"
        );

        // 3. Unattended non-person-started run (worker/subagent thread in FullAccess) MUST NOT
        //    silently auto-admit; both request and update must require human approval.
        let (_worker_tid, worker_caller) = start_thread_with_text(
            &host,
            &codex,
            "cua-fa-worker",
            &cwd,
            Some(thread_id.clone()),
            "do unattended desktop work",
        )
        .await;

        let worker_req = handle_host(
            &host,
            &worker_caller,
            "computer_use.request",
            json!({
                "purpose": "Unattended calculator access",
                "apps": ["com.apple.calculator"],
                "clientRequestId": "cua-fa-worker-req"
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                worker_req,
                SurfaceResult::NeedsHuman { ref handoff, .. }
                    if handoff.target_path == "computer_use.request"
            ),
            "unattended FullAccess worker must require human approval on request, got {worker_req:?}"
        );

        let worker_upd = handle_host(
            &host,
            &worker_caller,
            "computer_use.update",
            json!({
                "apps": ["com.apple.Notes"],
                "clientRequestId": "cua-fa-worker-upd"
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                worker_upd,
                SurfaceResult::NeedsHuman { ref handoff, .. }
                    if handoff.target_path == "computer_use.update"
            ),
            "unattended FullAccess worker must require human approval on update, got {worker_upd:?}"
        );
    }

    #[tokio::test]
    async fn computer_use_request_and_update_use_real_cua_desk_admission_and_enforce_scope() {
        let desk = Arc::new(HostDesk::default());
        let (host, codex, dir) = make_host_with_desk(Some(desk.clone())).await;
        let cwd = dir.path().display().to_string();
        // Desk admission prompts apply outside FullAccess (FullAccess auto-admits non-excluded apps).
        let (tid, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-desk-thread",
            &cwd,
            RuntimeMode::ApprovalRequired,
        )
        .await;

        // Excluded app refused immediately.
        let excluded = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Inspect secrets",
                "apps": ["com.1password.1password"]
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            excluded,
            SurfaceResult::Error { ref error } if error.reason == "app_excluded"
        ));

        // Invalid minutes / conflicting timeoutMs / foreground+apps rejected cleanly.
        for bad_args in [
            json!({ "purpose": "Check", "apps": ["com.apple.TextEdit"], "minutes": 0 }),
            json!({ "purpose": "Check", "apps": ["com.apple.TextEdit"], "minutes": 1441 }),
            json!({ "purpose": "Check", "apps": ["com.apple.TextEdit"], "minutes": 5, "timeoutMs": 5000 }),
            json!({ "purpose": "Check", "foreground": true, "apps": ["com.apple.TextEdit"] }),
            json!({ "purpose": "Check" }),
        ] {
            let bad = handle_host(&host, &caller, "computer_use.request", bad_args)
                .await
                .unwrap();
            assert!(
                matches!(
                    bad,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
                ),
                "expected invalid_params, got {bad:?}"
            );
        }

        // Requesting TextEdit opens a real CUA desk approval with origin: Engine,
        // computer_use_app: Some(...), and deterministic cua_app_request_id.
        let req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Check document layout",
                "apps": ["com.apple.TextEdit"],
                "minutes": 15,
                "clientRequestId": "cua-1"
            }),
        )
        .await
        .unwrap();
        let expected_req_id = cua_app_request_id(&tid, &caller.run_id, "com.apple.TextEdit");
        let SurfaceResult::NeedsHuman { ref handoff, .. } = req else {
            panic!("expected NeedsHuman handoff, got {req:?}");
        };
        assert_eq!(handoff.target_path, "computer_use.request");
        assert_eq!(handoff.handoff_id, expected_req_id.as_str());
        assert!(handoff.expires_at.is_some());

        let opened = host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::RequestOpened(o) if o.request_id == expected_req_id => Some(o),
                _ => None,
            })
            .expect("CUA RequestOpened must be appended to log");
        assert_eq!(opened.origin, Some(RequestOrigin::Engine));
        assert_eq!(
            opened.computer_use_app,
            Some(ComputerUseApp {
                app: "com.apple.TextEdit".to_owned(),
            })
        );
        assert!(opened.expires_at.is_some());

        // Resolve via UI ResolveRequest -> HostDesk immediately recognizes admission.
        host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-cua-1".into(),
            client_request_id: "res-cua-key-1".into(),
            thread_id: tid.clone(),
            request_id: expected_req_id.clone(),
            outcome: RequestOutcome::AcceptForSession,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
        assert_eq!(
            desk.answer(&tid, &caller.run_id, "com.apple.TextEdit")
                .await,
            Some(AppAnswer::AlwaysAllow)
        );
        assert!(
            desk.always_allowed_apps(&tid)
                .unwrap()
                .iter()
                .any(|a| a == "com.apple.TextEdit")
        );

        // Re-requesting TextEdit now grants cleanly instead of looping!
        let granted = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Check document layout",
                "apps": ["com.apple.TextEdit"],
                "minutes": 15
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: gv, .. } = granted else {
            panic!("expected granted Ok after approval, got {granted:?}");
        };
        assert_eq!(gv["granted"], json!(true));
        assert_eq!(gv["minutes"], json!(15));
        assert_eq!(gv["foreground"], json!(false));

        // Early grant MUST still call host.fence(caller) so stale/ended runs fail with no_active_run.
        let mut stale = caller.clone();
        stale.run_id = RunId::new("run_ended");
        let fenced_early = handle_host(
            &host,
            &stale,
            "computer_use.request",
            json!({
                "purpose": "Check document layout",
                "apps": ["com.apple.TextEdit"]
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            fenced_early,
            SurfaceResult::Error { ref error } if error.reason == "no_active_run"
        ));

        // Foreground mode opens a person-only approval handoff and grants once approved (S1-12).
        let fg_req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Focus dialog window",
                "foreground": true,
                "minutes": 5
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::NeedsHuman {
            handoff: fg_handoff,
            ..
        } = fg_req
        else {
            panic!("expected NeedsHuman for foreground:true, got {fg_req:?}");
        };
        assert_eq!(fg_handoff.kind, "approval");
        assert_eq!(fg_handoff.target_path, "computer_use.request");
        host.append(
            &caller.thread_id,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: RequestId::new(fg_handoff.handoff_id),
                outcome: RequestOutcome::Accept,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
        let fg_granted = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Focus dialog window",
                "foreground": true,
                "minutes": 5
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: fgv, .. } = fg_granted else {
            panic!("expected granted Ok for approved foreground:true, got {fg_granted:?}");
        };
        assert_eq!(fgv["granted"], json!(true));
        assert_eq!(fgv["foreground"], json!(true));
        assert_eq!(fgv["apps"], json!([]));
        assert_eq!(fgv["minutes"], json!(5));

        // computer_use.update scope & validation:
        // 1) Refuses host-wide `enabled` toggle from thread callers.
        let toggle = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({ "enabled": false }),
        )
        .await
        .unwrap();
        assert!(matches!(
            toggle,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"
        ));

        // 2) Refuses empty update, blank revokeApps, and overlap between apps & revokeApps.
        for bad_update in [
            json!({}),
            json!({ "revokeApps": ["   "] }),
            json!({ "apps": ["com.apple.TextEdit"], "revokeApps": ["com.apple.textedit"] }),
        ] {
            let res = handle_host(&host, &caller, "computer_use.update", bad_update)
                .await
                .unwrap();
            assert!(
                matches!(
                    res,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
                ),
                "expected invalid_params, got {res:?}"
            );
        }

        // 3) Denied app in update refuses with app_denied BEFORE mutating revocations.
        let notes_req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({ "purpose": "Read notes", "apps": ["com.apple.Notes"] }),
        )
        .await
        .unwrap();
        let SurfaceResult::NeedsHuman {
            handoff: notes_h, ..
        } = notes_req
        else {
            panic!("expected NeedsHuman for Notes, got {notes_req:?}");
        };
        host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-notes-deny".into(),
            client_request_id: "res-notes-deny-key".into(),
            thread_id: tid.clone(),
            request_id: RequestId::new(notes_h.handoff_id),
            outcome: RequestOutcome::Decline,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
        let denied_update = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({
                "apps": ["com.apple.Notes"],
                "revokeApps": ["com.apple.TextEdit"]
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            denied_update,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
        ));
        assert!(
            desk.always_allowed_apps(&tid)
                .unwrap()
                .iter()
                .any(|a| a == "com.apple.TextEdit"),
            "failed update must not have revoked TextEdit"
        );

        // 4) Revoking TextEdit via computer_use.update removes it from HostDesk.
        let revoked = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({ "revokeApps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: rv, .. } = revoked else {
            panic!("expected ok revoke, got {revoked:?}");
        };
        assert_eq!(rv["updated"], json!(true));
        assert_eq!(rv["revokedApps"], json!(["com.apple.TextEdit"]));
        assert!(
            !desk
                .always_allowed_apps(&tid)
                .unwrap()
                .iter()
                .any(|a| a == "com.apple.TextEdit")
        );

        // 5) Requesting a new app via computer_use.update routes into real CUA desk approval.
        let add_app = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({ "apps": ["com.apple.Safari"] }),
        )
        .await
        .unwrap();
        let expected_safari_id = cua_app_request_id(&tid, &caller.run_id, "com.apple.Safari");
        let SurfaceResult::NeedsHuman {
            handoff: safari_h, ..
        } = add_app
        else {
            panic!("expected NeedsHuman for Safari update, got {add_app:?}");
        };
        assert_eq!(safari_h.target_path, "computer_use.update");
        assert_eq!(safari_h.handoff_id, expected_safari_id.as_str());
        host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-safari-1".into(),
            client_request_id: "res-safari-key-1".into(),
            thread_id: tid.clone(),
            request_id: expected_safari_id,
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
        assert_eq!(
            desk.answer(&tid, &caller.run_id, "com.apple.Safari").await,
            Some(AppAnswer::AllowOnce)
        );
    }

    #[tokio::test]
    async fn launched_by_lineage_authorizes_extra_dispatch_after_restart() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (launcher_tid, caller) = start_thread(&host, &codex, "launcher-thread", &cwd).await;

        let make_engine = || EngineConfig {
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: cwd.clone(),
        };

        // Persisted local launch (card.launched_by with environment_id: None) WITHOUT any
        // live entry in host.remote_dispatch(), simulating authorization after host restart.
        let launched = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                title: "Launched by launcher".into(),
                bot_id: None,
                parent: None,
                launched_by: Some(LaunchLineage {
                    kind: LaunchLineageKind::Launch,
                    thread_id: ProjectText::parse(launcher_tid.as_str()).unwrap(),
                    environment_id: None,
                    environment_label: None,
                    thread_title: Some("Launcher".into()),
                    via: Some(LaunchLineageVia::ThreadLaunch),
                    work_kind: None,
                    run_id: None,
                }),
                side_chat_of: None,
                engine: make_engine(),
            },
        )
        .unwrap();

        // Remote-origin thread with matching thread_id but non-null environment_id must NOT be authorized.
        let remote_origin = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                title: "Remote origin launch".into(),
                bot_id: None,
                parent: None,
                launched_by: Some(LaunchLineage {
                    kind: LaunchLineageKind::Launch,
                    thread_id: ProjectText::parse(launcher_tid.as_str()).unwrap(),
                    environment_id: Some(ProjectText::parse("peer-remote").unwrap()),
                    environment_label: Some("Peer Remote".into()),
                    thread_title: Some("Launcher".into()),
                    via: Some(LaunchLineageVia::SshThreadLaunch),
                    work_kind: None,
                    run_id: None,
                }),
                side_chat_of: None,
                engine: make_engine(),
            },
        )
        .unwrap();

        // pull_request.link + pull_request.list + queue.list + review_findings.export all authorize `launched`.
        let linked = handle_host(
            &host,
            &caller,
            "pull_request.link",
            json!({
                "threadId": launched.id,
                "url": "https://github.com/acme/repo/pull/55"
            }),
        )
        .await
        .unwrap();
        assert!(linked.is_ok(), "launched_by PR link failed: {linked:?}");

        let pr_list = handle_host(&host, &caller, "pull_request.list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: prv, .. } = pr_list else {
            panic!("expected ok pull_request.list: {pr_list:?}");
        };
        assert_eq!(prv["total"], json!(1));
        assert_eq!(prv["pullRequests"][0]["threadId"], json!(launched.id));

        let q_list = handle_host(
            &host,
            &caller,
            "queue.list",
            json!({ "threadId": launched.id }),
        )
        .await
        .unwrap();
        assert!(q_list.is_ok(), "launched_by queue.list failed: {q_list:?}");

        let rev_exp = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "taskId": launched.id }),
        )
        .await
        .unwrap();
        assert!(
            rev_exp.is_ok(),
            "launched_by review_findings.export failed: {rev_exp:?}"
        );

        // Remote-origin lineage is refused with not_your_child.
        let denied = handle_host(
            &host,
            &caller,
            "queue.list",
            json!({ "threadId": remote_origin.id }),
        )
        .await
        .unwrap();
        assert!(matches!(
            denied,
            SurfaceResult::Error { ref error } if error.reason == "not_your_child"
        ));
    }

    #[test]
    fn ssh_host_status_rejects_ambiguous_display_name_collision() {
        let machines = vec![
            json!({ "status": { "machine": { "nodeId": "node-a", "name": "Build Box" } } }),
            json!({ "status": { "machine": { "nodeId": "node-b", "name": "build box" } } }),
            json!({ "status": { "machine": { "nodeId": "node-c", "name": "Unique Host" } } }),
        ];

        // Colliding display name fails closed with ambiguous_host.
        let err = *select_ssh_host_match("Build Box", &machines).unwrap_err();
        assert!(matches!(
            err,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::InvalidRequest && error.reason == "ambiguous_host"
        ));

        // Unique display name resolves cleanly (case-insensitively).
        let unique = select_ssh_host_match("unique host", &machines)
            .unwrap()
            .expect("unique host match");
        assert_eq!(unique["status"]["machine"]["nodeId"], json!("node-c"));

        // Exact nodeId disambiguates colliding display names.
        let exact = select_ssh_host_match("node-b", &machines)
            .unwrap()
            .expect("exact nodeId match");
        assert_eq!(exact["status"]["machine"]["nodeId"], json!("node-b"));
    }

    #[tokio::test]
    async fn ssh_host_list_and_thread_launch_bridge() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (_, caller) = start_thread(&host, &codex, "ssh-thread", &cwd).await;

        let list = handle_host(&host, &caller, "ssh.host_list", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: lv, .. } = list else {
            panic!("expected ok ssh.host_list: {list:?}");
        };
        assert!(lv.get("hosts").and_then(Value::as_array).is_some());
        assert_eq!(lv["thisMachine"]["nodeId"], json!("local-dev"));

        // ssh.thread_launch bridges to thread.launch and reports unknown peer cleanly.
        let launched = handle_host(
            &host,
            &caller,
            "ssh.thread_launch",
            json!({
                "host": "nonexistent-peer",
                "cwd": cwd,
                "title": "Remote check"
            }),
        )
        .await
        .unwrap();
        assert!(matches!(launched, SurfaceResult::Error { .. }));
    }

    #[tokio::test]
    async fn ssh_host_prepare_mcp_enforces_validation_auth_and_runs_transport() {
        use crate::ssh::host_prepare::{SshExecOutput, SshTransport, SshTransportError};
        use std::path::Path;

        struct ReadyTransport;

        #[async_trait::async_trait]
        impl SshTransport for ReadyTransport {
            async fn exec(
                &self,
                _host: &str,
                remote_cmd: &str,
                _timeout: Duration,
            ) -> Result<SshExecOutput, SshTransportError> {
                if remote_cmd.contains("uname -s") {
                    return Ok(SshExecOutput {
                        exit_code: 0,
                        stdout: [
                            "OS=Linux",
                            "ARCH=x86_64",
                            "BIN=/home/ubuntu/.local/bin/goat2-host",
                            "VERSION=0.2.0",
                            "HEALTHY=yes",
                            "WRITABLE=yes",
                        ]
                        .join("\n"),
                        stderr: String::new(),
                    });
                }
                Ok(SshExecOutput {
                    exit_code: 0,
                    stdout: "PROVIDER\tcodex\t1\t/usr/local/bin/codex\t1\t0.167.2\nPROVIDER\tocx\t1\t/usr/local/bin/ocx\t1\t2.98.0\n".into(),
                    stderr: String::new(),
                })
            }

            async fn upload_file(
                &self,
                _host: &str,
                _local_path: &Path,
                _remote_path: &str,
                _timeout: Duration,
            ) -> Result<(), SshTransportError> {
                Ok(())
            }
        }

        // Verify Debug redacts joinCode.
        let dbg = format!(
            "{:?}",
            SshHostPrepareArgs {
                host: "build-1".into(),
                archive: None,
                binary: None,
                sha256: None,
                base_url: None,
                version: None,
                data_dir: None,
                join_code: Some("super-secret-join-code".into()),
                port: None,
                force_upgrade: None,
                client_request_id: "req-1".into(),
            }
        );
        assert!(!dbg.contains("super-secret-join-code"));
        assert!(dbg.contains("[REDACTED]"));

        let (host, codex, dir) = make_host().await;
        host.set_ssh_transport(Arc::new(ReadyTransport));
        let cwd = dir.path().display().to_string();
        let (_, owner_caller) = start_thread(&host, &codex, "ssh-prepare-owner", &cwd).await;

        // 1. Metacharacter host is rejected fail-closed.
        let bad = handle_host(
            &host,
            &owner_caller,
            "ssh.host_prepare",
            json!({
                "host": "evil;rm -rf /",
                "clientRequestId": "ssh-prep-bad"
            }),
        )
        .await
        .unwrap();
        assert!(matches!(bad, SurfaceResult::Error { .. }), "{bad:?}");

        // 2. Worker/child caller is refused fail-closed.
        let mut worker_caller = owner_caller.clone();
        worker_caller.kind = ThreadKind::Worker;
        let denied = handle_host(
            &host,
            &worker_caller,
            "ssh.host_prepare",
            json!({
                "host": "build-1",
                "clientRequestId": "ssh-prep-worker"
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                denied,
                SurfaceResult::Error { ref error, .. }
                    if error.code == ErrorCode::PermissionDenied
            ),
            "worker caller must be denied: {denied:?}"
        );

        // 3. Top-level owner thread succeeds with structured result.
        let ok = handle_host(
            &host,
            &owner_caller,
            "ssh.host_prepare",
            json!({
                "host": "build-1",
                "port": 3773,
                "clientRequestId": "ssh-prep-ok"
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value, .. } = ok else {
            panic!("expected ok ssh.host_prepare: {ok:?}");
        };
        assert_eq!(value["host"], json!("build-1"));
        assert_eq!(value["status"], json!("ready"));
        assert_eq!(value["stage"], json!("complete"));
        assert_eq!(value["serverHealthy"], json!(true));
    }

    #[tokio::test]
    async fn docs_search_and_docs_read_work_through_host_and_block_traversal() {
        let (host, codex, _host_dir) = make_host().await;
        // Keep the workspace outside host's private data_dir so PrivateData allows workspace docs.
        let ws_container = tempfile::tempdir().unwrap();
        let workspace = ws_container.path().join("ws");
        let docs_dir = workspace.join("docs");
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::write(
            docs_dir.join("architecture.md"),
            "# Architecture Overview\nGOAT uses isolated worktrees.\n## Details\nLine four details.\n",
        )
        .unwrap();
        std::fs::write(docs_dir.join("script.sh"), "#!/bin/sh\necho blocked\n").unwrap();
        std::fs::write(docs_dir.join("config.json"), "{\"blocked\": true}\n").unwrap();
        let outside = ws_container.path().join("outside.txt");
        std::fs::write(&outside, "SECRET_OUTSIDE_CONTENT").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, docs_dir.join("leak.md")).unwrap();
            std::os::unix::fs::symlink(
                docs_dir.join("architecture.md"),
                docs_dir.join("internal-link.md"),
            )
            .unwrap();
        }

        let cwd = workspace.display().to_string();
        let (_, caller) = start_thread(&host, &codex, "docs-thread", &cwd).await;

        // Bundled + workspace search via handle_host, plus cursor pagination.
        let search = handle_host(
            &host,
            &caller,
            "docs.search",
            json!({ "query": "Architecture Overview", "scope": "all", "limit": 5 }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: sv, .. } = search else {
            panic!("expected ok docs.search: {search:?}");
        };
        let matches = sv["matches"].as_array().unwrap();
        assert!(!matches.is_empty());
        assert_eq!(matches[0]["path"], "docs/architecture.md");
        assert_eq!(matches[0]["source"], "workspace");
        assert!(sv.get("nextCursor").is_some());

        let search_p1 = handle_host(
            &host,
            &caller,
            "docs.search",
            json!({ "query": "GOAT", "scope": "bundled", "limit": 2 }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: sp1, .. } = search_p1 else {
            panic!("expected ok paged docs.search: {search_p1:?}");
        };
        assert_eq!(sp1["truncated"], true);
        let search_cursor = sp1["nextCursor"].as_str().unwrap().to_owned();
        let search_p2 = handle_host(
            &host,
            &caller,
            "docs.search",
            json!({ "query": "GOAT", "scope": "bundled", "limit": 2, "cursor": search_cursor }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: sp2, .. } = search_p2 else {
            panic!("expected ok second page docs.search: {search_p2:?}");
        };
        assert_ne!(sp1["matches"][0]["path"], sp2["matches"][0]["path"]);

        // docs.read {} without path lists bundled + workspace guides.
        let listed = handle_host(&host, &caller, "docs.read", json!({}))
            .await
            .unwrap();
        let SurfaceResult::Ok { value: lv, .. } = listed else {
            panic!("expected ok docs.read listing: {listed:?}");
        };
        let guides = lv["guides"].as_array().unwrap();
        assert!(guides.iter().any(|g| g["path"] == "bundled/worktrees.md"));
        assert!(guides.iter().any(|g| g["path"] == "docs/architecture.md"));
        assert!(!guides.iter().any(|g| g["path"] == "docs/script.sh"));

        // Bundled read via `page` alias + `section` jump through handle_host.
        let bundled = handle_host(
            &host,
            &caller,
            "docs.read",
            json!({ "page": "bundled/worktrees.md", "section": "goat.json Fields", "maxLines": 10 }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: bv, .. } = bundled else {
            panic!("expected ok bundled docs.read: {bundled:?}");
        };
        assert_eq!(bv["source"], "bundled");
        assert!(bv["content"].as_str().unwrap().contains("goat.json"));

        // Workspace read bounded by startLine / maxLines, then continued with nextCursor.
        let ws_read = handle_host(
            &host,
            &caller,
            "docs.read",
            json!({ "path": "docs/architecture.md", "startLine": 2, "maxLines": 1 }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: wv, .. } = ws_read else {
            panic!("expected ok workspace docs.read: {ws_read:?}");
        };
        assert_eq!(wv["source"], "workspace");
        assert_eq!(wv["content"], "GOAT uses isolated worktrees.");
        assert_eq!(wv["truncated"], true);
        let next_cursor = wv["nextCursor"].as_str().unwrap().to_owned();

        let ws_cont = handle_host(
            &host,
            &caller,
            "docs.read",
            json!({ "path": "docs/architecture.md", "cursor": next_cursor, "maxLines": 10 }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: wcv, .. } = ws_cont else {
            panic!("expected ok continued workspace docs.read: {ws_cont:?}");
        };
        assert_eq!(wcv["startLine"], 3);
        assert_eq!(wcv["truncated"], false);
        assert!(wcv["nextCursor"].is_null());
        assert!(
            wcv["content"]
                .as_str()
                .unwrap()
                .contains("Line four details.")
        );

        // Path traversal, disallowed extensions, and symlink opens are rejected without leaking paths.
        for bad in [
            "../outside.txt",
            "/etc/passwd",
            "docs/leak.md",
            "docs/internal-link.md",
            "docs/script.sh",
            "docs/config.json",
        ] {
            let res = handle_host(&host, &caller, "docs.read", json!({ "path": bad }))
                .await
                .unwrap();
            let SurfaceResult::Error { error } = res else {
                panic!("expected rejection for {bad}, got {res:?}");
            };
            assert!(matches!(
                error.code,
                ErrorCode::InvalidRequest | ErrorCode::PermissionDenied
            ));
            assert!(!error.message.contains("SECRET_OUTSIDE_CONTENT"));
            assert!(
                !error
                    .message
                    .contains(&ws_container.path().display().to_string())
            );
        }
    }

    #[tokio::test]
    async fn environment_read_reports_host_runtime_toolchains_without_secrets() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (_, caller) = start_thread(&host, &codex, "env-thread", &cwd).await;

        // Deterministic prober verifies schema, OS, runtime, workspace, and toolchains.
        let probed = super::super::environment::execute_with_prober(
            &host,
            &caller,
            super::super::environment::EnvironmentReadArgs {
                include_toolchains: Some(true),
            },
            |name| async move {
                super::super::environment::ToolchainInfo {
                    name: name.to_owned(),
                    available: name == "git" || name == "rustc",
                    version: match name {
                        "git" => Some("git version 2.45.0".to_owned()),
                        "rustc" => Some("rustc 1.95.0".to_owned()),
                        _ => None,
                    },
                }
            },
        )
        .await;
        let SurfaceResult::Ok { value: pv, .. } = probed else {
            panic!("expected ok environment.read: {probed:?}");
        };
        assert_eq!(pv["os"]["name"], std::env::consts::OS);
        assert_eq!(pv["os"]["arch"], std::env::consts::ARCH);
        assert_eq!(pv["runtime"]["hostVersion"], env!("CARGO_PKG_VERSION"));
        assert!(pv["runtime"]["cpuCount"].as_u64().unwrap() >= 1);
        assert_eq!(pv["runtime"]["dataDirConfigured"], true);
        assert_eq!(pv["runtime"]["workspace"]["hasWorkspace"], true);

        let toolchains = pv["toolchains"].as_array().unwrap();
        assert_eq!(
            toolchains.len(),
            super::super::environment::ALLOWED_TOOLCHAINS.len()
        );
        assert_eq!(toolchains[0]["name"], "git");
        assert_eq!(toolchains[0]["available"], true);
        assert_eq!(toolchains[0]["version"], "git version 2.45.0");

        // Zero secrets or private host paths leaked anywhere in JSON output.
        let rendered = serde_json::to_string(&pv).unwrap();
        assert!(!rendered.contains(&host.options().data_dir.display().to_string()));
        assert!(!rendered.contains("TOKEN"));
        assert!(!rendered.contains("SECRET"));
        assert!(!rendered.contains("PASSWORD"));

        // includeToolchains: false via handle_host omits toolchains cleanly and skips probing.
        let minimal = handle_host(
            &host,
            &caller,
            "environment.read",
            json!({ "includeToolchains": false }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: mv, .. } = minimal else {
            panic!("expected ok minimal environment.read: {minimal:?}");
        };
        assert!(mv.get("toolchains").is_none());
        assert_eq!(mv["os"]["name"], std::env::consts::OS);
    }

    #[tokio::test]
    async fn mcp_remote_update_allows_root_owner_and_refuses_child_or_worker_mutations() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (_, owner_caller) = start_thread(&host, &codex, "owner-root", &cwd).await;

        // Register a target machine on the host coordinator.
        host.remote_update()
            .register_machine(crate::remote_update::MachineIdentityInput {
                device_id: Some("dev-mcp-1".into()),
                name: Some("mcp-box".into()),
                ..Default::default()
            })
            .unwrap();
        host.remote_update()
            .set_active_version("dev-mcp-1", "1.0.0")
            .unwrap();

        // Simulate a worker/child caller: status read succeeds, all mutations are refused fail-closed.
        let mut worker_caller = owner_caller.clone();
        worker_caller.kind = ThreadKind::Worker;
        let worker_status = handle_host(&host, &worker_caller, "remote_update.status", json!({}))
            .await
            .unwrap();
        assert!(worker_status.is_ok(), "{worker_status:?}");

        for (path, payload) in [
            (
                "remote_update.pre_stage",
                json!({
                    "target": "mcp-box",
                    "version": "1.1.0",
                    "transferMode": "remote_self_download",
                    "stagedPath": "/opt/goat2/versions/1.1.0",
                    "checksumSha256": "a".repeat(64),
                    "clientRequestId": "w-stage-1"
                }),
            ),
            (
                "remote_update.apply_staged_restart",
                json!({
                    "target": "mcp-box",
                    "expectedVersion": "1.1.0",
                    "clientRequestId": "w-apply-1"
                }),
            ),
            (
                "remote_update.rollback",
                json!({
                    "target": "mcp-box",
                    "reason": "unauthorized",
                    "clientRequestId": "w-rb-1"
                }),
            ),
        ] {
            let denied = handle_host(&host, &worker_caller, path, payload)
                .await
                .unwrap();
            assert!(
                matches!(
                    denied,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"
                ),
                "{path} must deny worker/child callers, got {denied:?}"
            );
        }

        // Bot thread caller is also refused for mutations.
        let mut bot_caller = owner_caller.clone();
        bot_caller.kind = ThreadKind::Bot;
        let bot_denied = handle_host(
            &host,
            &bot_caller,
            "remote_update.pre_stage",
            json!({
                "target": "mcp-box",
                "version": "1.1.0",
                "transferMode": "remote_self_download",
                "stagedPath": "/opt/goat2/versions/1.1.0",
                "checksumSha256": "a".repeat(64),
                "clientRequestId": "b-stage-1"
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            bot_denied,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ));

        // Default unconfigured executor fails closed with Unavailable/not_supported for root owner.
        let unconfigured = handle_host(
            &host,
            &owner_caller,
            "remote_update.pre_stage",
            json!({
                "target": "mcp-box",
                "version": "1.1.0",
                "transferMode": "remote_self_download",
                "stagedPath": "/opt/goat2/versions/1.1.0",
                "checksumSha256": "a".repeat(64),
                "clientRequestId": "o-stage-unconfigured"
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            unconfigured,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Unavailable && error.reason == "not_supported"
        ));

        // Wire a live executor and verify root owner can pre_stage, apply_staged_restart, and rollback.
        struct McpTestExecutor;
        #[async_trait::async_trait]
        impl crate::remote_update_dispatch::RemoteUpdateExecutor for McpTestExecutor {
            async fn stage(
                &self,
                _machine: crate::remote_update::CanonicalMachineKey,
                version: String,
                _transfer_mode: crate::remote_update::TransferMode,
                staged_path: PathBuf,
                checksum_sha256: String,
            ) -> Result<crate::remote_update::StagedArtifact, String> {
                let artifact = crate::remote_update::StagedArtifact {
                    version: version.clone(),
                    staged_path,
                    checksum_sha256,
                };
                artifact.validate(&version)?;
                Ok(artifact)
            }
            async fn restart(
                &self,
                _machine: crate::remote_update::CanonicalMachineKey,
                _artifact: crate::remote_update::StagedArtifact,
            ) -> Result<(), String> {
                Ok(())
            }
            async fn verify(
                &self,
                _machine: crate::remote_update::CanonicalMachineKey,
                _artifact: crate::remote_update::StagedArtifact,
            ) -> Result<(), String> {
                Ok(())
            }
            async fn rollback(
                &self,
                _machine: crate::remote_update::CanonicalMachineKey,
                _snapshot: crate::remote_update::RollbackSnapshot,
            ) -> Result<(), String> {
                Ok(())
            }
        }
        host.set_remote_update_executor(Arc::new(McpTestExecutor));

        // Root owner caller can pre_stage, apply_staged_restart, status, and rollback.
        let staged = handle_host(
            &host,
            &owner_caller,
            "remote_update.pre_stage",
            json!({
                "target": "mcp-box",
                "version": "1.1.0",
                "transferMode": "remote_self_download",
                "stagedPath": "/opt/goat2/versions/1.1.0",
                "checksumSha256": "a".repeat(64),
                "clientRequestId": "o-stage-1"
            }),
        )
        .await
        .unwrap();
        assert!(staged.is_ok(), "{staged:?}");

        let applied = handle_host(
            &host,
            &owner_caller,
            "remote_update.apply_staged_restart",
            json!({
                "target": "dev-mcp-1",
                "expectedVersion": "1.1.0",
                "clientRequestId": "o-apply-1"
            }),
        )
        .await
        .unwrap();
        assert!(applied.is_ok(), "{applied:?}");

        let rolled = handle_host(
            &host,
            &owner_caller,
            "remote_update.rollback",
            json!({
                "target": "mcp-box",
                "reason": "mcp rollback test",
                "clientRequestId": "o-rb-1"
            }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: rv, .. } = rolled else {
            panic!("expected ok rollback: {rolled:?}");
        };
        assert_eq!(rv["restoredVersion"], json!("1.0.0"));
        assert_eq!(rv["status"]["phase"]["state"], json!("rolled_back"));
    }

    #[tokio::test]
    async fn approval_required_gates_all_extra_write_paths_without_mutating_until_approved() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (foreign_tid, _) = start_thread(&host, &codex, "appr-foreign", &cwd).await;

        let count_grant_requests = |tid: &ThreadId| -> usize {
            host.store()
                .read_after(tid, 0)
                .unwrap()
                .into_iter()
                .filter(|l| {
                    matches!(
                        &l.event,
                        LogEvent::RequestOpened(o)
                            if crate::grants::is_grant_request(&o.request_id)
                    )
                })
                .count()
        };

        // 1) Pre-approval validation refuses bad args / foreign threads without opening any card.
        let (val_tid, val_caller) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "appr-validate",
            &cwd,
            None,
            "hello",
            RuntimeMode::ApprovalRequired,
        )
        .await;
        assert!(is_approval_gated_write_path("pull_request.link"));
        assert!(is_approval_gated_write_path("queue.edit"));
        assert!(is_approval_gated_write_path("queue.cancel"));
        assert!(is_approval_gated_write_path("queue.reorder"));
        assert!(is_approval_gated_write_path("queue.resume"));
        assert!(is_approval_gated_write_path("review_findings.record"));
        assert!(is_approval_gated_write_path("task.cancel"));
        assert!(!is_approval_gated_write_path("queue.list"));

        for (path, bad_args, expected_reason) in [
            (
                "pull_request.link",
                json!({ "url": "not-a-url" }),
                "invalid_params",
            ),
            (
                "pull_request.link",
                json!({ "threadId": foreign_tid, "url": "https://github.com/acme/repo/pull/1" }),
                "not_your_child",
            ),
            (
                "queue.edit",
                json!({ "queuedRunId": "inp_1", "text": "   " }),
                "invalid_params",
            ),
            (
                "queue.cancel",
                json!({ "threadId": foreign_tid, "queuedRunId": "inp_1" }),
                "not_your_child",
            ),
            (
                "queue.reorder",
                json!({ "queuedRunId": "inp_1", "beforeRunId": "inp_1" }),
                "invalid_params",
            ),
            (
                "queue.resume",
                json!({ "threadId": foreign_tid }),
                "not_your_child",
            ),
            (
                "review_findings.record",
                json!({
                    "taskId": val_tid,
                    "entries": [{
                        "kind": "decision",
                        "findingId": "f-1",
                        "severity": "low",
                        "cites": "src/lib.rs:1",
                        "summary": "s",
                        "decision": "accepted",
                        "evidence": null
                    }]
                }),
                "not_a_review_task",
            ),
            (
                "task.cancel",
                json!({ "taskId": val_tid, "reason": "   " }),
                "invalid_params",
            ),
            (
                "task.cancel",
                json!({ "taskId": val_tid }),
                "not_your_child",
            ),
        ] {
            let res = authorize_extra_write(&host, &val_caller, path, &bad_args)
                .await
                .expect_err("invalid precheck must fail");
            assert!(
                matches!(res, SurfaceResult::Error { ref error } if error.reason == expected_reason),
                "{path} expected {expected_reason}, got {res:?}"
            );
        }
        assert_eq!(
            count_grant_requests(&val_tid),
            0,
            "invalid args or unauthorized targets must never open approval cards"
        );

        // 2) Decline path: pull_request.link (pr.open), queue.edit (threads.launch), review_findings.record.
        let (dec_tid, dec_caller) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "appr-decline",
            &cwd,
            None,
            "hello",
            RuntimeMode::ApprovalRequired,
        )
        .await;
        let (dec_review_tid, _) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "appr-decline-rev",
            &cwd,
            Some(dec_tid.clone()),
            "Act as the review sub-agent for this task. Review changes.",
            RuntimeMode::FullAccess,
        )
        .await;

        let pr_args = json!({ "url": "https://github.com/acme/repo/pull/77" });
        let pr_nh = handle_host(&host, &dec_caller, "pull_request.link", pr_args.clone())
            .await
            .unwrap();
        let SurfaceResult::NeedsHuman {
            handoff: pr_h,
            next: pr_next,
            ..
        } = pr_nh
        else {
            panic!("expected NeedsHuman for pull_request.link, got {pr_nh:?}");
        };
        assert!(pr_h.handoff_id.starts_with("grant_"));
        assert_eq!(pr_h.target_path, "pull_request.link");
        assert_eq!(pr_next.as_ref().map(|n| n.after.as_str()), Some("approval"));
        assert!(
            !load_pr_links(&host.options().data_dir)
                .unwrap()
                .contains_key(dec_tid.as_str()),
            "PR link must not be persisted before approval"
        );
        resolve_approval(
            &host,
            &dec_tid,
            &pr_h.handoff_id,
            RequestOutcome::Decline,
            "dec-pr",
        )
        .await;
        let pr_denied = handle_host(&host, &dec_caller, "pull_request.link", pr_args)
            .await
            .unwrap();
        assert!(matches!(
            pr_denied,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied"
        ));

        let rev_args = json!({
            "taskId": dec_review_tid,
            "entries": [{
                "kind": "decision",
                "findingId": "f-dec",
                "severity": "low",
                "cites": "src/lib.rs:1",
                "summary": "Finding",
                "decision": "accepted",
                "evidence": null
            }],
            "clientRequestId": "rev-dec-1"
        });
        let rev_nh = handle_host(
            &host,
            &dec_caller,
            "review_findings.record",
            rev_args.clone(),
        )
        .await
        .unwrap();
        let SurfaceResult::NeedsHuman { handoff: rev_h, .. } = rev_nh else {
            panic!("expected NeedsHuman for review_findings.record, got {rev_nh:?}");
        };
        assert!(rev_h.handoff_id.starts_with("grant_"));
        let rev_path = host
            .options()
            .data_dir
            .join(REVIEW_FINDINGS_DIR)
            .join(safe_review_task_filename(dec_review_tid.as_str()).unwrap());
        assert!(
            !rev_path.exists(),
            "review ledger must not be written before approval"
        );
        resolve_approval(
            &host,
            &dec_tid,
            &rev_h.handoff_id,
            RequestOutcome::Decline,
            "dec-rev",
        )
        .await;
        let rev_denied = handle_host(&host, &dec_caller, "review_findings.record", rev_args)
            .await
            .unwrap();
        assert!(matches!(
            rev_denied,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied"
        ));

        let tc_nh = McpHost::task_cancel(
            &host,
            &dec_caller,
            api::TaskCancelArgs {
                task_id: dec_review_tid.clone(),
                reason: Some("stop".to_owned()),
                client_request_id: Some("tc-dec-1".to_owned()),
            },
        )
        .await;
        let SurfaceResult::NeedsHuman { handoff: tc_h, .. } = tc_nh else {
            panic!("expected NeedsHuman for task.cancel, got {tc_nh:?}");
        };
        assert!(tc_h.handoff_id.starts_with("grant_"));
        assert!(
            host.runtime_of(&dec_review_tid).is_some_and(|rt| rt.busy),
            "child task must remain running before approval"
        );
        resolve_approval(
            &host,
            &dec_tid,
            &tc_h.handoff_id,
            RequestOutcome::Decline,
            "dec-tc",
        )
        .await;
        let tc_denied = McpHost::task_cancel(
            &host,
            &dec_caller,
            api::TaskCancelArgs {
                task_id: dec_review_tid.clone(),
                reason: Some("stop".to_owned()),
                client_request_id: Some("tc-dec-1".to_owned()),
            },
        )
        .await;
        assert!(matches!(
            tc_denied,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied"
        ));

        // 3) Accept path: verify all 7 paths gate first, then execute cleanly after Accept.
        let (acc_tid, acc_caller) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "appr-accept",
            &cwd,
            None,
            "hello",
            RuntimeMode::ApprovalRequired,
        )
        .await;
        let (acc_review_tid, _) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "appr-accept-rev",
            &cwd,
            Some(acc_tid.clone()),
            "Act as the review sub-agent for this task. Review changes.",
            RuntimeMode::FullAccess,
        )
        .await;
        for (i, text) in ["queued one", "queued two"].into_iter().enumerate() {
            host.command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: format!("aq-{i}"),
                client_request_id: format!("aqk-{i}"),
                thread_id: acc_tid.clone(),
                text: text.to_owned(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
            })
            .await
            .unwrap();
        }
        let SurfaceResult::Ok { value: qlist, .. } =
            handle_host(&host, &acc_caller, "queue.list", json!({}))
                .await
                .unwrap()
        else {
            panic!("expected queue.list ok");
        };
        let q1 = qlist["queuedRuns"][0]["inputId"]
            .as_str()
            .unwrap()
            .to_owned();
        let q2 = qlist["queuedRuns"][1]["inputId"]
            .as_str()
            .unwrap()
            .to_owned();

        // 3a) pull_request.link -> NeedsHuman -> Accept -> Ok.
        let pr_ok_args = json!({ "url": "https://github.com/acme/repo/pull/88" });
        let SurfaceResult::NeedsHuman {
            handoff: pr_acc_h, ..
        } = handle_host(&host, &acc_caller, "pull_request.link", pr_ok_args.clone())
            .await
            .unwrap()
        else {
            panic!("expected NeedsHuman for pull_request.link");
        };
        resolve_approval(
            &host,
            &acc_tid,
            &pr_acc_h.handoff_id,
            RequestOutcome::Accept,
            "acc-pr",
        )
        .await;
        let pr_done = handle_host(&host, &acc_caller, "pull_request.link", pr_ok_args)
            .await
            .unwrap();
        assert!(pr_done.is_ok(), "{pr_done:?}");

        // 3b) review_findings.record -> NeedsHuman -> Accept -> Ok.
        let rev_ok_args = json!({
            "taskId": acc_review_tid,
            "entries": [{
                "kind": "decision",
                "findingId": "f-acc",
                "severity": "low",
                "cites": "src/lib.rs:2",
                "summary": "Approved finding",
                "decision": "accepted",
                "evidence": null
            }],
            "clientRequestId": "rev-acc-1"
        });
        let SurfaceResult::NeedsHuman {
            handoff: rev_acc_h, ..
        } = handle_host(
            &host,
            &acc_caller,
            "review_findings.record",
            rev_ok_args.clone(),
        )
        .await
        .unwrap()
        else {
            panic!("expected NeedsHuman for review_findings.record");
        };
        resolve_approval(
            &host,
            &acc_tid,
            &rev_acc_h.handoff_id,
            RequestOutcome::Accept,
            "acc-rev",
        )
        .await;
        let rev_done = handle_host(&host, &acc_caller, "review_findings.record", rev_ok_args)
            .await
            .unwrap();
        assert!(rev_done.is_ok(), "{rev_done:?}");

        // 3c) queue.{edit,reorder,cancel,resume} + task.cancel (all threads.launch scope).
        // Before approval, every one of them returns NeedsHuman without mutating queue state.
        for (path, payload) in [
            (
                "queue.edit",
                json!({ "queuedRunId": q1.clone(), "text": "edited" }),
            ),
            (
                "queue.reorder",
                json!({ "queuedRunIds": [q2.clone(), q1.clone()] }),
            ),
            ("queue.cancel", json!({ "queuedRunId": q2.clone() })),
            ("queue.resume", json!({})),
        ] {
            let res = handle_host(&host, &acc_caller, path, payload)
                .await
                .unwrap();
            assert!(
                matches!(
                    res,
                    SurfaceResult::NeedsHuman { ref handoff, .. }
                        if handoff.target_path == path && handoff.handoff_id.starts_with("grant_")
                ),
                "{path} expected NeedsHuman, got {res:?}"
            );
        }
        let SurfaceResult::Ok {
            value: qlist_before,
            ..
        } = handle_host(&host, &acc_caller, "queue.list", json!({}))
            .await
            .unwrap()
        else {
            panic!("expected queue.list ok");
        };
        assert_eq!(qlist_before["queuedRuns"].as_array().unwrap().len(), 2);
        assert_eq!(qlist_before["queuedRuns"][0]["text"], json!("queued one"));

        let SurfaceResult::NeedsHuman {
            handoff: tl_acc_h, ..
        } = McpHost::task_cancel(
            &host,
            &acc_caller,
            api::TaskCancelArgs {
                task_id: acc_review_tid.clone(),
                reason: Some("done".to_owned()),
                client_request_id: Some("tc-acc-1".to_owned()),
            },
        )
        .await
        else {
            panic!("expected NeedsHuman for task.cancel");
        };
        resolve_approval(
            &host,
            &acc_tid,
            &tl_acc_h.handoff_id,
            RequestOutcome::Accept,
            "acc-tl",
        )
        .await;

        assert!(
            handle_host(
                &host,
                &acc_caller,
                "queue.edit",
                json!({ "queuedRunId": q1.clone(), "text": "edited after approve" }),
            )
            .await
            .unwrap()
            .is_ok()
        );
        assert!(
            handle_host(
                &host,
                &acc_caller,
                "queue.reorder",
                json!({ "queuedRunIds": [q2.clone(), q1.clone()] }),
            )
            .await
            .unwrap()
            .is_ok()
        );
        assert!(
            handle_host(
                &host,
                &acc_caller,
                "queue.cancel",
                json!({ "queuedRunId": q2.clone() }),
            )
            .await
            .unwrap()
            .is_ok()
        );
        assert!(
            handle_host(&host, &acc_caller, "queue.resume", json!({}))
                .await
                .unwrap()
                .is_ok()
        );
        let tc_done = McpHost::task_cancel(
            &host,
            &acc_caller,
            api::TaskCancelArgs {
                task_id: acc_review_tid,
                reason: Some("done".to_owned()),
                client_request_id: Some("tc-acc-1".to_owned()),
            },
        )
        .await;
        assert!(tc_done.is_ok(), "{tc_done:?}");
    }

    #[tokio::test]
    async fn approval_required_extra_writes_inside_code_cell_attach_meta_and_are_single_call_scoped()
     {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "appr-codecell",
            &cwd,
            None,
            "hello",
            RuntimeMode::ApprovalRequired,
        )
        .await;

        let cell0 = sample_code_cell("pull_request.link", 0, "fp-step-0");
        let args0 = json!({ "url": "https://github.com/acme/repo/pull/101" });
        let res0 = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(cell0.clone(), async {
                handle_host(&host, &caller, "pull_request.link", args0.clone())
                    .await
                    .unwrap()
            })
            .await;
        let SurfaceResult::NeedsHuman { handoff: h0, .. } = res0 else {
            panic!("expected NeedsHuman inside code cell, got {res0:?}");
        };
        assert!(h0.handoff_id.starts_with("grant_"));

        let opened0 = host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::RequestOpened(o) if o.request_id.as_str() == h0.handoff_id.as_str() => {
                    Some(o)
                }
                _ => None,
            })
            .expect("code cell RequestOpened must be persisted");
        let meta0 = opened0
            .code_cell_approval
            .as_ref()
            .expect("code_cell_approval must be populated inside code cell");
        assert_eq!(meta0.cell_id, "cell-0");
        assert_eq!(meta0.lineage_id, "lineage-test-1");
        assert_eq!(meta0.blocked_step, 0);
        assert_eq!(meta0.blocked_path, "pull_request.link");
        assert!(meta0.script_blob_id.is_some());

        let item0 = opened0.item.as_ref().expect("approval item");
        let TurnItemBody::ApprovalRequest { options, .. } = &item0.body else {
            panic!("expected ApprovalRequest item body");
        };
        let decisions: Vec<ApprovalDecision> = options
            .as_ref()
            .unwrap()
            .iter()
            .map(|o| o.decision.clone())
            .collect();
        assert!(decisions.contains(&ApprovalDecision::Accept));
        assert!(decisions.contains(&ApprovalDecision::Decline));
        assert!(
            !decisions.contains(&ApprovalDecision::AcceptForSession),
            "code cell approvals must omit AcceptForSession"
        );

        // Approving step 0 allows ONLY step 0 (same lineage/step/fingerprint).
        resolve_approval(&host, &tid, &h0.handoff_id, RequestOutcome::Accept, "cc-0").await;
        let ok0 = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(cell0, async {
                handle_host(&host, &caller, "pull_request.link", args0)
                    .await
                    .unwrap()
            })
            .await;
        assert!(
            ok0.is_ok(),
            "approved code cell step 0 must succeed: {ok0:?}"
        );

        // A different step / fingerprint MUST still require its own fresh approval.
        let cell1 = sample_code_cell("pull_request.link", 1, "fp-step-1");
        let args1 = json!({ "url": "https://github.com/acme/repo/pull/102" });
        let res1 = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(cell1, async {
                handle_host(&host, &caller, "pull_request.link", args1)
                    .await
                    .unwrap()
            })
            .await;
        let SurfaceResult::NeedsHuman { handoff: h1, .. } = res1 else {
            panic!("expected fresh NeedsHuman for step 1, got {res1:?}");
        };
        assert_ne!(h1.handoff_id, h0.handoff_id);
    }

    #[tokio::test]
    async fn computer_use_request_and_update_enforce_triple_guard() {
        // (c) Host without desk (!WsHost::serves_computer_use_apps) -> computer_use_unavailable.
        {
            let (host, codex, dir) = make_host().await;
            let cwd = dir.path().display().to_string();
            let (_, caller) = start_thread_with_mode(
                &host,
                &codex,
                "cua-no-desk",
                &cwd,
                RuntimeMode::ApprovalRequired,
            )
            .await;
            assert!(!WsHost::serves_computer_use_apps(&host));

            let req = handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({ "purpose": "Check app", "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap();
            assert!(matches!(
                req,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::Unavailable
                        && error.reason == "computer_use_unavailable"
            ));

            let upd = handle_host(
                &host,
                &caller,
                "computer_use.update",
                json!({ "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap();
            assert!(matches!(
                upd,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::Unavailable
                        && error.reason == "computer_use_unavailable"
            ));
        }

        // (a) computer_use_enabled = false & (b1) host.emergency_stop_computer_use (without app_engine).
        {
            let desk = Arc::new(HostDesk::default());
            let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
            let cwd = dir.path().display().to_string();
            let (tid, caller) = start_thread_with_mode(
                &host,
                &codex,
                "cua-guard-host",
                &cwd,
                RuntimeMode::ApprovalRequired,
            )
            .await;

            // Pre-approve TextEdit so we also verify already-approved apps are blocked when disabled/stopped.
            let SurfaceResult::NeedsHuman { handoff, .. } = handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({ "purpose": "Approve first", "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap() else {
                panic!("expected NeedsHuman");
            };
            resolve_approval(
                &host,
                &tid,
                &handoff.handoff_id,
                RequestOutcome::AcceptForSession,
                "cua-pre",
            )
            .await;

            // Disable in Settings -> refused with computer_use_disabled even for already-approved TextEdit.
            host.inner
                .settings
                .update(|s| s.computer_use_enabled = false)
                .unwrap();
            for (path, payload) in [
                (
                    "computer_use.request",
                    json!({ "purpose": "Use approved", "apps": ["com.apple.TextEdit"] }),
                ),
                (
                    "computer_use.update",
                    json!({ "revokeApps": ["com.apple.TextEdit"] }),
                ),
            ] {
                let res = handle_host(&host, &caller, path, payload).await.unwrap();
                assert!(
                    matches!(
                        res,
                        SurfaceResult::Error { ref error }
                            if error.code == ErrorCode::FailedPrecondition
                                && error.reason == "computer_use_disabled"
                    ),
                    "{path} expected computer_use_disabled, got {res:?}"
                );
            }

            // Re-enable in Settings, then trigger host emergency stop.
            host.inner
                .settings
                .update(|s| s.computer_use_enabled = true)
                .unwrap();
            let _ = host.emergency_stop_computer_use("Esc pressed").await;
            for (path, payload) in [
                (
                    "computer_use.request",
                    json!({ "purpose": "Use while stopped", "apps": ["com.apple.TextEdit"] }),
                ),
                (
                    "computer_use.update",
                    json!({ "apps": ["com.apple.Safari"] }),
                ),
            ] {
                let res = handle_host(&host, &caller, path, payload).await.unwrap();
                assert!(
                    matches!(
                        res,
                        SurfaceResult::Error { ref error }
                            if error.code == ErrorCode::Unavailable
                                && error.reason == "computer_use_emergency_stopped"
                    ),
                    "{path} expected computer_use_emergency_stopped, got {res:?}"
                );
            }

            // Resuming restores access.
            assert!(host.resume_computer_use_emergency_stop().await);
            let resumed = handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({ "purpose": "After resume", "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap();
            assert!(resumed.is_ok(), "{resumed:?}");
        }

        // (b2) Real CuaAppEngine whose control_state().emergency_stopped == true.
        {
            let desk = Arc::new(HostDesk::default());
            let engine = Arc::new(crate::cua::engine::CuaAppEngine::new(
                None,
                None,
                desk.clone(),
            ));
            let (host, codex, dir) = make_host_with_desk_and_engine(
                Some(desk),
                Some(engine.clone() as Arc<dyn crate::screen::app_port::AppEngine>),
            )
            .await;
            let cwd = dir.path().display().to_string();
            let (_, caller) = start_thread_with_mode(
                &host,
                &codex,
                "cua-guard-engine",
                &cwd,
                RuntimeMode::ApprovalRequired,
            )
            .await;

            let _ = engine.emergency_stop_all("engine stop").await;
            assert!(engine.control_state().emergency_stopped);

            for (path, payload) in [
                (
                    "computer_use.request",
                    json!({ "purpose": "Engine stopped", "apps": ["com.apple.TextEdit"] }),
                ),
                (
                    "computer_use.update",
                    json!({ "apps": ["com.apple.Safari"] }),
                ),
            ] {
                let res = handle_host(&host, &caller, path, payload).await.unwrap();
                assert!(
                    matches!(
                        res,
                        SurfaceResult::Error { ref error }
                            if error.code == ErrorCode::Unavailable
                                && error.reason == "computer_use_emergency_stopped"
                    ),
                    "{path} expected computer_use_emergency_stopped from AppEngine, got {res:?}"
                );
            }

            assert!(engine.resume_from_emergency_stop());
            let after_resume = handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({ "purpose": "Resumed", "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap();
            assert!(
                matches!(after_resume, SurfaceResult::NeedsHuman { .. }),
                "expected NeedsHuman after engine resume, got {after_resume:?}"
            );
        }
    }

    #[tokio::test]
    async fn computer_use_request_and_update_attach_code_cell_approval_on_initial_and_retry() {
        let desk = Arc::new(HostDesk::default());
        let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-codecell",
            &cwd,
            RuntimeMode::ApprovalRequired,
        )
        .await;

        let find_opened = |req_id: &str| -> RequestOpened {
            host.store()
                .read_after(&tid, 0)
                .unwrap()
                .into_iter()
                .find_map(|l| match l.event {
                    LogEvent::RequestOpened(o) if o.request_id.as_str() == req_id => Some(o),
                    _ => None,
                })
                .expect("RequestOpened must exist")
        };

        // 1) computer_use.request: initial (None) + retry after Cancel (ClosedAt(0)).
        let req_cell0 = sample_code_cell("computer_use.request", 0, "cua-req-0");
        let SurfaceResult::NeedsHuman {
            handoff: req_h0, ..
        } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(req_cell0, async {
                handle_host(
                    &host,
                    &caller,
                    "computer_use.request",
                    json!({ "purpose": "Read TextEdit", "apps": ["com.apple.TextEdit"] }),
                )
                .await
                .unwrap()
            })
            .await
        else {
            panic!("expected NeedsHuman for initial computer_use.request");
        };
        let req_meta0 = find_opened(&req_h0.handoff_id)
            .code_cell_approval
            .expect("initial computer_use.request must attach code_cell_approval");
        assert_eq!(req_meta0.cell_id, "cell-0");
        assert_eq!(req_meta0.blocked_path, "computer_use.request");

        resolve_approval(
            &host,
            &tid,
            &req_h0.handoff_id,
            RequestOutcome::Cancel,
            "cua-req-cancel",
        )
        .await;

        let req_cell1 = sample_code_cell("computer_use.request", 1, "cua-req-1");
        let SurfaceResult::NeedsHuman {
            handoff: req_h1, ..
        } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(req_cell1, async {
                handle_host(
                    &host,
                    &caller,
                    "computer_use.request",
                    json!({ "purpose": "Retry TextEdit", "apps": ["com.apple.TextEdit"] }),
                )
                .await
                .unwrap()
            })
            .await
        else {
            panic!("expected NeedsHuman for retry computer_use.request");
        };
        assert_ne!(req_h1.handoff_id, req_h0.handoff_id);
        let req_meta1 = find_opened(&req_h1.handoff_id)
            .code_cell_approval
            .expect("retry computer_use.request (ClosedAt) must attach code_cell_approval");
        assert_eq!(req_meta1.cell_id, "cell-1");
        assert_eq!(req_meta1.blocked_step, 1);

        // 2) computer_use.update: initial (None) + retry after Cancel (ClosedAt(0)).
        let upd_cell2 = sample_code_cell("computer_use.update", 2, "cua-upd-2");
        let SurfaceResult::NeedsHuman {
            handoff: upd_h0, ..
        } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(upd_cell2, async {
                handle_host(
                    &host,
                    &caller,
                    "computer_use.update",
                    json!({ "apps": ["com.apple.Safari"] }),
                )
                .await
                .unwrap()
            })
            .await
        else {
            panic!("expected NeedsHuman for initial computer_use.update");
        };
        let upd_meta0 = find_opened(&upd_h0.handoff_id)
            .code_cell_approval
            .expect("initial computer_use.update must attach code_cell_approval");
        assert_eq!(upd_meta0.cell_id, "cell-2");
        assert_eq!(upd_meta0.blocked_path, "computer_use.update");

        resolve_approval(
            &host,
            &tid,
            &upd_h0.handoff_id,
            RequestOutcome::Cancel,
            "cua-upd-cancel",
        )
        .await;

        let upd_cell3 = sample_code_cell("computer_use.update", 3, "cua-upd-3");
        let SurfaceResult::NeedsHuman {
            handoff: upd_h1, ..
        } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(upd_cell3, async {
                handle_host(
                    &host,
                    &caller,
                    "computer_use.update",
                    json!({ "apps": ["com.apple.Safari"] }),
                )
                .await
                .unwrap()
            })
            .await
        else {
            panic!("expected NeedsHuman for retry computer_use.update");
        };
        assert_ne!(upd_h1.handoff_id, upd_h0.handoff_id);
        let upd_meta1 = find_opened(&upd_h1.handoff_id)
            .code_cell_approval
            .expect("retry computer_use.update (ClosedAt) must attach code_cell_approval");
        assert_eq!(upd_meta1.cell_id, "cell-3");
        assert_eq!(upd_meta1.blocked_step, 3);
    }

    #[tokio::test]
    async fn persisted_review_ledger_bounds_applied_requests_and_migrates_legacy_json() {
        let make_decision = |idx: usize| -> ReviewEntryInput {
            serde_json::from_value(json!({
                "kind": "decision",
                "findingId": format!("f-{idx}"),
                "severity": "low",
                "cites": "src/lib.rs:1",
                "summary": format!("Finding {idx}"),
                "decision": "accepted",
                "evidence": null
            }))
            .unwrap()
        };

        // 1) Recording MAX_APPLIED_REVIEW_REQUESTS + 10 keys keeps both structures strictly bounded
        //    at MAX_APPLIED_REVIEW_REQUESTS and evicts the oldest 10 keys.
        let mut ledger = PersistedReviewLedger {
            task_id: "task-bound".to_owned(),
            ..Default::default()
        };
        let total = MAX_APPLIED_REVIEW_REQUESTS + 10;
        for i in 0..total {
            ledger.record_applied_request(format!("req-{i:04}"), vec![make_decision(i)]);
        }
        assert_eq!(ledger.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);
        assert_eq!(
            ledger.applied_request_order.len(),
            MAX_APPLIED_REVIEW_REQUESTS
        );
        for i in 0..10 {
            assert!(
                !ledger.applied_requests.contains_key(&format!("req-{i:04}")),
                "oldest key req-{i:04} should have been evicted"
            );
        }
        for i in 10..total {
            assert_eq!(
                ledger.applied_requests.get(&format!("req-{i:04}")),
                Some(&vec![make_decision(i)])
            );
        }

        // 2) Legacy JSON without `appliedRequestOrder` deserializes cleanly and prunes properly.
        let mut legacy_map = BTreeMap::new();
        for i in 0..MAX_APPLIED_REVIEW_REQUESTS {
            legacy_map.insert(format!("legacy-{i:04}"), vec![make_decision(i)]);
        }
        let legacy_json = serde_json::to_string(&json!({
            "taskId": "task-legacy",
            "entries": [],
            "appliedRequests": legacy_map,
        }))
        .unwrap();
        let mut legacy: PersistedReviewLedger = serde_json::from_str(&legacy_json).unwrap();
        assert!(legacy.applied_request_order.is_empty());
        assert_eq!(legacy.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);

        legacy.record_applied_request("req-fresh".to_owned(), vec![make_decision(9999)]);
        assert_eq!(legacy.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);
        assert_eq!(
            legacy.applied_request_order.len(),
            MAX_APPLIED_REVIEW_REQUESTS
        );
        assert!(!legacy.applied_requests.contains_key("legacy-0000"));
        assert!(legacy.applied_requests.contains_key("legacy-0001"));
        assert!(legacy.applied_requests.contains_key("req-fresh"));

        // 3) End-to-end replay and mismatch detection still work for the newest keys after pruning.
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (parent_tid, caller) = start_thread(&host, &codex, "bound-parent", &cwd).await;
        let (review_tid, _) = start_thread_with_text(
            &host,
            &codex,
            "bound-child",
            &cwd,
            Some(parent_tid),
            "Act as the review sub-agent for this task. Review changes.",
        )
        .await;
        let fname = safe_review_task_filename(review_tid.as_str()).unwrap();
        let ledger_path = host
            .options()
            .data_dir
            .join(REVIEW_FINDINGS_DIR)
            .join(fname);
        let seeded = PersistedReviewLedger {
            task_id: review_tid.to_string(),
            entries: Vec::new(),
            applied_requests: legacy_map,
            applied_request_order: VecDeque::new(),
        };
        atomic_write_json(&ledger_path, &seeded).unwrap();

        let fresh_payload = json!({
            "taskId": review_tid,
            "entries": [{
                "kind": "decision",
                "findingId": "f-newest",
                "severity": "low",
                "cites": "src/lib.rs:9",
                "summary": "Newest finding",
                "decision": "accepted",
                "evidence": null
            }],
            "clientRequestId": "req-newest"
        });
        let first = handle_host(
            &host,
            &caller,
            "review_findings.record",
            fresh_payload.clone(),
        )
        .await
        .unwrap();
        assert!(first.is_ok(), "{first:?}");

        // Persisted file stays bounded at MAX_APPLIED_REVIEW_REQUESTS.
        let reloaded = load_review_ledger(&ledger_path, review_tid.as_str()).unwrap();
        assert_eq!(reloaded.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);
        assert_eq!(
            reloaded.applied_request_order.len(),
            MAX_APPLIED_REVIEW_REQUESTS
        );
        assert!(!reloaded.applied_requests.contains_key("legacy-0000"));
        assert!(reloaded.applied_requests.contains_key("req-newest"));

        // Exact replay of newest key succeeds without duplicating entries.
        let replay = handle_host(&host, &caller, "review_findings.record", fresh_payload)
            .await
            .unwrap();
        let SurfaceResult::Ok { value: rv, .. } = replay else {
            panic!("expected ok replay: {replay:?}");
        };
        assert_eq!(rv["reviewLedger"].as_array().unwrap().len(), 1);

        // Mismatch on newest key returns Conflict / idempotency_mismatch.
        let mismatch = handle_host(
            &host,
            &caller,
            "review_findings.record",
            json!({
                "taskId": review_tid,
                "entries": [{
                    "kind": "decision",
                    "findingId": "f-different",
                    "severity": "low",
                    "cites": "src/lib.rs:10",
                    "summary": "Different finding",
                    "decision": "accepted",
                    "evidence": null
                }],
                "clientRequestId": "req-newest"
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            mismatch,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Conflict && error.reason == "idempotency_mismatch"
        ));
    }

    async fn start_thread_with_options(
        host: &Host,
        codex: &FakeEngine,
        key: &str,
        cwd: &str,
        runtime_mode: RuntimeMode,
        options: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
        interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
    ) -> (ThreadId, Caller) {
        let id = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: key.into(),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options,
                }),
                runtime_mode: Some(runtime_mode),
                cwd: Some(cwd.into()),
                text: Some("hello".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        let start = Instant::now();
        let token = loop {
            let token = codex.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == id => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token {
                break token;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let grant = host.grant(&token).expect("token valid");
        let start = Instant::now();
        let caller = loop {
            if let Ok(c) = host.caller(&grant).await {
                break c;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        (id, caller)
    }

    #[tokio::test]
    async fn cua_code_cell_approvals_disallow_accept_for_session_escalation() {
        let desk = Arc::new(HostDesk::default());
        let (host, codex, dir) = make_host_with_desk(Some(desk.clone())).await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-codecell-no-session",
            &cwd,
            RuntimeMode::ApprovalRequired,
        )
        .await;

        let cell0 = sample_code_cell("computer_use.request", 0, "cua-no-sess-0");
        let SurfaceResult::NeedsHuman { handoff: h0, .. } =
            crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
                .scope(cell0, async {
                    handle_host(
                        &host,
                        &caller,
                        "computer_use.request",
                        json!({ "purpose": "Inspect window", "apps": ["com.apple.TextEdit"] }),
                    )
                    .await
                    .unwrap()
                })
                .await
        else {
            panic!("expected NeedsHuman for goat_run computer_use.request");
        };

        let opened = host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::RequestOpened(o) if o.request_id.as_str() == h0.handoff_id.as_str() => {
                    Some(o)
                }
                _ => None,
            })
            .expect("RequestOpened must exist");
        assert!(opened.code_cell_approval.is_some());
        assert!(
            !opened
                .context
                .as_deref()
                .unwrap_or_default()
                .contains("Always allow"),
            "goat_run CUA approval context must not offer Always allow: {:?}",
            opened.context
        );
        let item = opened
            .item
            .as_ref()
            .expect("goat_run CUA approval must carry explicit ApprovalRequest options");
        let TurnItemBody::ApprovalRequest { options, .. } = &item.body else {
            panic!("expected ApprovalRequest item body");
        };
        let decisions: Vec<ApprovalDecision> = options
            .as_ref()
            .unwrap()
            .iter()
            .map(|o| o.decision.clone())
            .collect();
        assert!(decisions.contains(&ApprovalDecision::Accept));
        assert!(decisions.contains(&ApprovalDecision::Decline));
        assert!(
            !decisions.contains(&ApprovalDecision::AcceptForSession),
            "goat_run CUA approval must disallow AcceptForSession option: {decisions:?}"
        );

        // Even if a legacy/malicious client resolves the request with AcceptForSession, the
        // host refuses the outcome for a code-cell card; it must NEVER escalate to session-wide
        // AlwaysAllow or authorize the call.
        let escalation = host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: "req-cua-sess-esc".to_owned(),
                client_request_id: "ckey-cua-sess-esc".to_owned(),
                thread_id: tid.clone(),
                request_id: RequestId::new(&h0.handoff_id),
                outcome: RequestOutcome::AcceptForSession,
                text: None,
                answers: None,
                option_id: None,
            })
            .await;
        assert!(
            escalation.is_err(),
            "AcceptForSession on a goat_run code-cell approval must be refused, got {escalation:?}"
        );
        assert!(
            desk.always_allowed_apps(&tid).unwrap().is_empty(),
            "goat_run CUA approval must never populate always_allowed_apps"
        );
        assert!(
            !desk.always_allowed(&tid, "com.apple.TextEdit").await,
            "goat_run CUA approval must never grant always_allowed"
        );
        assert_eq!(
            desk.answer(&tid, &caller.run_id, "com.apple.TextEdit")
                .await,
            None,
            "AcceptForSession on goat_run CUA approval must not authorize the app"
        );

        let retry = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
            .scope(
                sample_code_cell("computer_use.request", 1, "cua-no-sess-1"),
                async {
                    handle_host(
                        &host,
                        &caller,
                        "computer_use.request",
                        json!({ "purpose": "Retry inspect", "apps": ["com.apple.TextEdit"] }),
                    )
                    .await
                    .unwrap()
                },
            )
            .await;
        // The refused outcome leaves the card open, so the retry still needs a person (the
        // still-open card or a fresh one); it is never authorized.
        assert!(
            matches!(retry, SurfaceResult::NeedsHuman { ref handoff, .. } if handoff.kind == "approval"),
            "disallowed AcceptForSession must leave the call needing approval, got {retry:?}"
        );
    }

    #[tokio::test]
    async fn html_preview_registered_route_captures_png_when_browser_configured() {
        if std::env::var_os("GOAT2_TEST_CHROME").is_none() {
            eprintln!("skipping registered preview: GOAT2_TEST_CHROME is unset");
            return;
        }
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread_with_mode(
            &host,
            &codex,
            "html-preview-real",
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;
        let service = crate::mcp::Service::for_test(Arc::new(host.clone()));
        let breaker = crate::mcp::circuit_breaker::McpCircuitBreaker::new(
            crate::mcp::circuit_breaker::CircuitBreakerConfig::default(),
        )
        .unwrap();
        let grant = crate::api::McpGrant {
            thread_id: tid,
            process_generation: caller.process_generation,
            host_generation: 1,
            screen_capable: true,
            driver_kind: Some("codex".to_owned()),
            provider_instance_id: Some("codex".to_owned()),
            code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        };
        let result = service.call(&breaker, grant, "html.preview", json!({"width":320,"html":"<!doctype html><style>html,body{height:400px;margin:0}h1{margin:0}</style><h1>HTML preview</h1><script>console.log('preview ok')</script>"})).await;
        match result {
            SurfaceResult::Ok { value, images, .. } => {
                assert_eq!(value["width"], 320);
                assert_eq!(value["contentHeight"], 400);
                assert!(
                    value["consoleMessages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|entry| entry["text"] == "preview ok")
                );
                assert_eq!(images.len(), 1);
                assert_eq!(images[0].mime_type, "image/png");
                assert!(images[0].bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                if let Some(path) = std::env::var_os("GOAT2_TEST_PREVIEW_OUT") {
                    std::fs::write(path, &images[0].bytes).unwrap();
                }
            }
            other => panic!("registered preview failed: {other:?}"),
        }
    }

    #[tokio::test]
    async fn html_preview_file_access_follows_thread_runtime_mode() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (_, full) =
            start_thread_with_mode(&host, &codex, "html-full", &cwd, RuntimeMode::FullAccess).await;
        let (_, supervised) = start_thread_with_mode(
            &host,
            &codex,
            "html-supervised",
            &cwd,
            RuntimeMode::ApprovalRequired,
        )
        .await;
        let scratch =
            tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))
                .unwrap();
        let image = scratch.path().join("private.png");
        std::fs::write(&image, b"\x89PNG\r\n\x1a\ncontents").unwrap();
        let image = image.to_str().unwrap();
        let args: crate::html_render::preview::PreviewArgs =
            serde_json::from_value(json!({"html":format!("<script>const src='{image}'</script>")}))
                .unwrap();
        let (supervised_page, missing) = prepare_html_preview(&host, &supervised, &args)
            .await
            .unwrap();
        assert_eq!(missing, [image]);
        assert!(!supervised_page.contains("data:image/png;base64,"));
        let (full_page, missing) = prepare_html_preview(&host, &full, &args).await.unwrap();
        assert!(missing.is_empty());
        assert!(full_page.contains("data:image/png;base64,"));
        let path: crate::html_render::preview::PreviewArgs =
            serde_json::from_value(json!({"path":"/test.html"})).unwrap();
        assert!(
            matches!(*prepare_html_preview(&host, &supervised, &path).await.unwrap_err(), SurfaceResult::Error { error } if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied")
        );
    }

    #[tokio::test]
    async fn plan_mode_hard_refuses_cua_and_write_actions_with_plan_mode_read_only() {
        let desk = Arc::new(HostDesk::default());
        let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
        codex.set_supports_plan_mode(true);
        let cwd = dir.path().display().to_string();
        let plan_opts = Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "interactionMode".to_owned(),
            value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".to_owned()),
        }]);
        let (tid, caller) = start_thread_with_options(
            &host,
            &codex,
            "plan-mode-thread",
            &cwd,
            RuntimeMode::FullAccess,
            plan_opts,
            Some(goat2_contracts::ProviderInteractionMode::Plan),
        )
        .await;

        let write_calls = [
            (
                "computer_use.request",
                json!({ "purpose": "Click button", "apps": ["com.apple.calculator"] }),
            ),
            (
                "computer_use.update",
                json!({ "apps": ["com.apple.TextEdit"] }),
            ),
            (
                "pull_request.link",
                json!({ "url": "https://github.com/acme/repo/pull/77" }),
            ),
            ("queue.resume", json!({})),
            ("html.preview", json!({"html": "<p>hello</p>"})),
        ];
        for (path, payload) in write_calls {
            let res = handle_host(&host, &caller, path, payload).await.unwrap();
            assert!(
                matches!(
                    res,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::PermissionDenied
                            && error.reason == "plan_mode_read_only"
                ),
                "{path} in Plan mode must hard-refuse with plan_mode_read_only, got {res:?}"
            );
        }

        let cancel_auth = authorize_task_cancel(&host, &caller).await;
        assert!(
            matches!(
                cancel_auth,
                Err(SurfaceResult::Error { ref error })
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "task.cancel in Plan mode must hard-refuse with plan_mode_read_only, got {cancel_auth:?}"
        );

        // Read-only paths remain allowed in Plan mode.
        let pr_list = handle_host(&host, &caller, "pull_request.list", json!({}))
            .await
            .unwrap();
        assert!(
            pr_list.is_ok(),
            "read-only pull_request.list should succeed in Plan mode: {pr_list:?}"
        );

        // Explicit Plan remains read-only alongside legacy provider options.
        let (_tid2, caller2) = start_thread_with_options(
            &host,
            &codex,
            "plan-flag-mode",
            &cwd,
            RuntimeMode::FullAccess,
            Some(vec![goat2_contracts::ProviderOptionSelection {
                id: "planMode".to_owned(),
                value: goat2_contracts::ProviderOptionSelectionValue::Flag(true),
            }]),
            Some(goat2_contracts::ProviderInteractionMode::Plan),
        )
        .await;
        let cua_plan = handle_host(
            &host,
            &caller2,
            "computer_use.request",
            json!({ "purpose": "Check", "apps": ["com.apple.calculator"] }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                cua_plan,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "planMode: true must hard-refuse with plan_mode_read_only, got {cua_plan:?}"
        );

        // Forward-compatible `RuntimeMode::Unknown("plan")` card is also detected as Plan mode.
        let mut unknown_plan_card = host.store().card(&tid).unwrap();
        unknown_plan_card.engine.interaction_mode = None;
        unknown_plan_card.engine.model_selection.options = None;
        unknown_plan_card.engine.runtime_mode = RuntimeMode::Unknown("plan".to_owned());
        assert!(crate::core::is_plan_mode_card(&unknown_plan_card));

        assert!(
            host.store().fold(&tid).unwrap().open_requests.is_empty(),
            "Plan mode refusals must open 0 approval cards"
        );
    }

    #[tokio::test]
    async fn full_access_computer_use_respects_explicit_deny_person_started_and_post_fence_checks()
    {
        let desk = Arc::new(HostDesk::default());
        let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
        let cwd = dir.path().display().to_string();

        // 1) Explicit AppAnswer::Deny in the current run is respected even in FullAccess.
        let (tid, caller) = start_thread_with_mode(
            &host,
            &codex,
            "fa-explicit-deny",
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;
        let deny_req_id = cua_app_request_id(&tid, &caller.run_id, "com.apple.TextEdit");
        host.append(
            &tid,
            vec![
                LogEvent::RequestOpened(RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    code_cell_approval: None,
                    computer_use_app: Some(ComputerUseApp {
                        app: "com.apple.TextEdit".to_owned(),
                    }),
                    opened_at: None,
                    request_id: deny_req_id.clone(),
                    run_id: Some(caller.run_id.clone()),
                    item_id: None,
                    kind: RequestKind::Approval,
                    summary: "Allow GOAT to use com.apple.TextEdit?".to_owned(),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: Some(RequestOrigin::Engine),
                    expires_at: None,
                    secret: None,
                    handoff: None,
                }),
                LogEvent::RequestResolved(RequestResolved {
                    request_id: deny_req_id,
                    outcome: RequestOutcome::Decline,
                    option_id: None,
                    text: None,
                    answers: None,
                }),
            ],
        )
        .unwrap();

        let denied_req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({ "purpose": "Edit text", "apps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                denied_req,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
            ),
            "FullAccess computer_use.request must respect explicit AppAnswer::Deny, got {denied_req:?}"
        );

        let denied_upd = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({ "apps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                denied_upd,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
            ),
            "FullAccess computer_use.update must respect explicit AppAnswer::Deny, got {denied_upd:?}"
        );

        // 2) Non-person-started runs (e.g., Worker child thread) do NOT auto-admit in FullAccess.
        let (_worker_tid, worker_caller) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "fa-worker-no-auto",
            &cwd,
            Some(tid.clone()),
            "do work",
            RuntimeMode::FullAccess,
        )
        .await;
        assert!(
            !caller_person_started(&host, &worker_caller).await,
            "worker child run must not be person_started"
        );
        let worker_req = handle_host(
            &host,
            &worker_caller,
            "computer_use.request",
            json!({ "purpose": "Worker CUA", "apps": ["com.apple.calculator"] }),
        )
        .await
        .unwrap();
        assert!(
            matches!(worker_req, SurfaceResult::NeedsHuman { .. }),
            "non-person-started FullAccess run must require approval (NeedsHuman), got {worker_req:?}"
        );

        // 3) Post-fence TOCTOU check: holding the thread fence while emergency stop fires
        //    after pre-fence checks must refuse once the fence is acquired.
        let (toctou_tid, toctou_caller) = start_thread_with_mode(
            &host,
            &codex,
            "fa-toctou-fence",
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;
        let held_fence = host.fence_lock(&toctou_tid).lock_owned().await;
        let host_clone = host.clone();
        let caller_clone = toctou_caller.clone();
        let in_flight = tokio::spawn(async move {
            handle_host(
                &host_clone,
                &caller_clone,
                "computer_use.request",
                json!({ "purpose": "TOCTOU race", "apps": ["com.apple.calculator"] }),
            )
            .await
            .unwrap()
        });
        // Give the spawned task time to pass pre-fence checks and block on host.fence().
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !in_flight.is_finished(),
            "FullAccess computer_use.request must wait on the run fence"
        );
        // Flip emergency stop while the caller is waiting for the fence.
        let _ = host.emergency_stop_computer_use("TOCTOU stop").await;
        drop(held_fence);

        let raced_res = in_flight.await.unwrap();
        assert!(
            matches!(
                raced_res,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::Unavailable
                        && error.reason == "computer_use_emergency_stopped"
            ),
            "post-fence check must catch emergency stop racing FullAccess, got {raced_res:?}"
        );
    }

    #[tokio::test]
    async fn plan_parent_without_legacy_options_delegates_plan_task() {
        let (host, codex, dir) = make_host_with_desk(None).await;
        codex.set_supports_plan_mode(true);
        let (tid, caller) = start_thread_with_options(
            &host,
            &codex,
            "plan-inheritance",
            &dir.path().display().to_string(),
            RuntimeMode::FullAccess,
            None,
            None,
        )
        .await;
        host.command(ClientFrame::ChangeThread {
            req_id: "r".into(),
            client_request_id: "plan-inheritance-change".into(),
            thread_id: tid.clone(),
            model_selection: None,
            runtime_mode: None,
            interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
            follow_up_mode: None,
        })
        .await
        .unwrap();
        let service = crate::mcp::Service::for_test(Arc::new(host.clone()));
        let breaker = crate::mcp::circuit_breaker::McpCircuitBreaker::new(
            crate::mcp::circuit_breaker::CircuitBreakerConfig::default(),
        )
        .unwrap();
        let grant = crate::api::McpGrant {
            thread_id: tid,
            process_generation: caller.process_generation,
            host_generation: 1,
            screen_capable: true,
            driver_kind: Some("codex".into()),
            provider_instance_id: Some("codex".into()),
            code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        };
        let result = service
            .call(
                &breaker,
                grant.clone(),
                "task.create",
                json!({
                    "task": "research", "mode": "async", "clientRequestId": "plan-inheritance-task"
                }),
            )
            .await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("delegation failed: {result:?}")
        };
        let id = value["childThreadId"]
            .as_str()
            .or_else(|| value["started"]["childThreadId"].as_str())
            .unwrap();
        assert_eq!(
            host.store()
                .card(&ThreadId::new(id))
                .unwrap()
                .engine
                .interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        );
        let launched = service
            .call(
                &breaker,
                grant.clone(),
                "thread.launch",
                json!({
                    "title": "plan launch", "clientRequestId": "plan-inheritance-launch"
                }),
            )
            .await;
        let SurfaceResult::Ok { value, .. } = launched else {
            panic!("launch failed: {launched:?}")
        };
        let launched_id = value["threadId"].as_str().unwrap();
        assert_eq!(
            host.store()
                .card(&ThreadId::new(launched_id))
                .unwrap()
                .engine
                .interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        );
        for (path, args) in [
            (
                "task.create",
                json!({"task":"escape", "interactionMode":"default", "clientRequestId":"plan-default-task"}),
            ),
            (
                "thread.launch",
                json!({"title":"escape", "interactionMode":"default", "clientRequestId":"plan-default-launch"}),
            ),
        ] {
            let result = service.call(&breaker, grant.clone(), path, args).await;
            assert!(
                matches!(result, SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "interaction_mode_escalation_denied"),
                "{path}: {result:?}"
            );
        }
        for (path, args) in [
            (
                "task.create",
                json!({"task":"remote", "host":"older-peer", "clientRequestId":"remote-plan-parent-task"}),
            ),
            (
                "thread.launch",
                json!({"title":"remote", "host":"older-peer", "clientRequestId":"remote-plan-parent-launch"}),
            ),
        ] {
            let result = service.call(&breaker, grant.clone(), path, args).await;
            assert!(
                matches!(result, SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"),
                "{path}: {result:?}"
            );
        }
        let (default_tid, default_caller) = start_thread_with_options(
            &host,
            &codex,
            "default-inheritance",
            &dir.path().display().to_string(),
            RuntimeMode::FullAccess,
            None,
            None,
        )
        .await;
        let default_grant = crate::api::McpGrant {
            thread_id: default_tid,
            process_generation: default_caller.process_generation,
            ..grant.clone()
        };
        for (mode, expected, suffix) in [
            (
                None,
                goat2_contracts::ProviderInteractionMode::Default,
                "default",
            ),
            (
                Some("inherit"),
                goat2_contracts::ProviderInteractionMode::Default,
                "inherit",
            ),
            (
                Some("plan"),
                goat2_contracts::ProviderInteractionMode::Plan,
                "plan",
            ),
        ] {
            let mut args =
                json!({"task":"research", "clientRequestId":format!("default-task-{suffix}")});
            if let Some(mode) = mode {
                args["interactionMode"] = json!(mode);
            }
            let result = service
                .call(&breaker, default_grant.clone(), "task.create", args)
                .await;
            let SurfaceResult::Ok { value, .. } = result else {
                panic!("task {suffix}: {result:?}")
            };
            let id = value["childThreadId"]
                .as_str()
                .or_else(|| value["started"]["childThreadId"].as_str())
                .unwrap();
            assert_eq!(
                host.store()
                    .card(&ThreadId::new(id))
                    .unwrap()
                    .engine
                    .interaction_mode,
                Some(expected.clone())
            );
            if mode == Some("inherit") {
                continue;
            }
            let mut args =
                json!({"title":"research", "clientRequestId":format!("default-launch-{suffix}")});
            if let Some(mode) = mode {
                args["interactionMode"] = json!(mode);
            }
            let result = service
                .call(&breaker, default_grant.clone(), "thread.launch", args)
                .await;
            let SurfaceResult::Ok { value, .. } = result else {
                panic!("launch {suffix}: {result:?}")
            };
            assert_eq!(
                host.store()
                    .card(&ThreadId::new(value["threadId"].as_str().unwrap()))
                    .unwrap()
                    .engine
                    .interaction_mode,
                Some(expected)
            );
        }
        host.command(ClientFrame::ChangeThread {
            req_id: "r".into(),
            client_request_id: "default-with-plan-option".into(),
            thread_id: default_grant.thread_id.clone(),
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: Some(vec![goat2_contracts::ProviderOptionSelection {
                    id: "interactionMode".into(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".into()),
                }]),
            }),
            runtime_mode: None,
            interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Default),
            follow_up_mode: None,
        })
        .await
        .unwrap();
        let result = service
            .call(
                &breaker,
                default_grant.clone(),
                "task.create",
                json!({
                    "task":"remain default", "clientRequestId":"default-no-inference"
                }),
            )
            .await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("default task: {result:?}")
        };
        let id = value["childThreadId"]
            .as_str()
            .or_else(|| value["started"]["childThreadId"].as_str())
            .unwrap();
        assert_eq!(
            host.store()
                .card(&ThreadId::new(id))
                .unwrap()
                .engine
                .interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Default)
        );
        let (auto_tid, auto_caller) = start_thread_with_options(
            &host,
            &codex,
            "auto-remote",
            &dir.path().display().to_string(),
            RuntimeMode::Auto,
            None,
            None,
        )
        .await;
        let auto_grant = crate::api::McpGrant {
            thread_id: auto_tid,
            process_generation: auto_caller.process_generation,
            ..grant.clone()
        };
        let remote = service
            .call(
                &breaker,
                auto_grant.clone(),
                "task.create",
                json!({
                    "task":"remote", "host":"peer", "clientRequestId":"remote-auto-refused"
                }),
            )
            .await;
        assert!(
            matches!(remote, SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"),
            "{remote:?}"
        );
        let remote_launch = service
            .call(
                &breaker,
                auto_grant,
                "thread.launch",
                json!({
                    "title":"remote", "host":"peer", "clientRequestId":"remote-auto-launch-refused"
                }),
            )
            .await;
        assert!(
            matches!(remote_launch, SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"),
            "{remote_launch:?}"
        );
        codex.set_supports_plan_mode(false);
        for (path, args) in [
            (
                "task.create",
                json!({"task":"unsupported", "interactionMode":"plan", "clientRequestId":"unsupported-task"}),
            ),
            (
                "thread.launch",
                json!({"title":"unsupported", "interactionMode":"plan", "clientRequestId":"unsupported-launch"}),
            ),
        ] {
            let result = service
                .call(&breaker, default_grant.clone(), path, args)
                .await;
            assert!(
                matches!(result, SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed" && error.message.contains("codex")),
                "{path}: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn plan_mode_blocks_mcp_dispatch_writes_terminal_screen_and_child_escalation() {
        let (host, codex, dir) = make_host_with_desk(None).await;
        codex.set_supports_plan_mode(true);
        let cwd = dir.path().display().to_string();

        // Start in Default so a non-Plan child predates the parent's change to Plan.
        let (plan_tid, plan_caller) = start_thread_with_options(
            &host,
            &codex,
            "plan-common-dispatch",
            &cwd,
            RuntimeMode::FullAccess,
            None,
            None,
        )
        .await;
        // Also create a normal (non-Plan) sibling thread as a send/merge target.
        let (non_plan_tid, _non_plan_caller) = start_thread_with_mode(
            &host,
            &codex,
            "normal-target",
            &cwd,
            RuntimeMode::FullAccess,
        )
        .await;
        // And a pre-existing non-Plan child thread owned by `plan_tid` to test `thread.fork`
        // refusal when forking a non-Plan thread from a Plan caller.
        let (non_plan_child_tid, _non_plan_child_caller) = start_thread_with_parent_and_mode(
            &host,
            &codex,
            "legacy-non-plan-child",
            &cwd,
            Some(plan_tid.clone()),
            "legacy child",
            RuntimeMode::FullAccess,
        )
        .await;

        assert!(!crate::core::is_plan_mode_card(
            &host.store().card(&non_plan_child_tid).unwrap()
        ));
        host.command(ClientFrame::ChangeThread {
            req_id: "r".into(),
            client_request_id: "legacy-parent-plan".into(),
            thread_id: plan_tid.clone(),
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: Some(vec![goat2_contracts::ProviderOptionSelection {
                    id: "interactionMode".into(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".into()),
                }]),
            }),
            runtime_mode: None,
            interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
            follow_up_mode: None,
        })
        .await
        .unwrap();
        assert!(host.is_thread_in_plan_mode(&plan_tid));

        let service = crate::mcp::Service::for_test(Arc::new(host.clone()));
        let breaker = crate::mcp::circuit_breaker::McpCircuitBreaker::new(
            crate::mcp::circuit_breaker::CircuitBreakerConfig::default(),
        )
        .expect("breaker");
        let grant = crate::api::McpGrant {
            thread_id: plan_tid.clone(),
            process_generation: plan_caller.process_generation,
            host_generation: 1,
            screen_capable: true,
            driver_kind: Some("codex".to_owned()),
            provider_instance_id: Some("codex".to_owned()),
            code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        };

        // 1) Common MCP dispatch (`Service::call`) refuses terminal, screen.run (screen.tab()),
        //    workspace/worktree writes, thread.send, thread.merge_back, html.render,
        //    bot.notes_change, pull_request.link, and computer_use.request in Plan+FullAccess.
        let blocked_calls: Vec<(&str, serde_json::Value)> = vec![
            (
                "terminal.open",
                json!({ "clientRequestId": "plan-term-open-1" }),
            ),
            (
                "terminal.write",
                json!({
                    "handle": "fake-terminal-handle",
                    "data": "rm -rf /\n",
                    "clientRequestId": "plan-term-write-1"
                }),
            ),
            (
                "screen.run",
                json!({ "code": "await screen.tab().observe();" }),
            ),
            (
                "workspace.write",
                json!({
                    "path": "escape.txt",
                    "contents": "bad",
                    "expectedVersion": null,
                    "clientRequestId": "plan-ws-write-1"
                }),
            ),
            (
                "worktree.handoff",
                json!({
                    "branch": "plan-escape-branch",
                    "clientRequestId": "plan-wt-handoff-1"
                }),
            ),
            (
                "thread.send",
                json!({
                    "threadId": non_plan_tid.as_str(),
                    "message": "do write for me",
                    "clientRequestId": "plan-send-1"
                }),
            ),
            (
                "thread.merge_back",
                json!({
                    "targetThreadId": non_plan_tid.as_str(),
                    "sourcePoint": { "type": "latest_stable" },
                    "clientRequestId": "plan-merge-1"
                }),
            ),
            (
                "html.render",
                json!({ "html": "<p>hi</p>", "title": "t", "height": 200 }),
            ),
            ("html.preview", json!({"html": "<p>hello</p>"})),
            (
                "bot.notes_change",
                json!({
                    "note": "note",
                    "clientRequestId": "plan-notes-1"
                }),
            ),
            (
                "pull_request.link",
                json!({ "url": "https://github.com/org/repo/pull/1" }),
            ),
            (
                "computer_use.request",
                json!({ "purpose": "click", "apps": ["com.apple.calculator"] }),
            ),
        ];

        for (path, args) in blocked_calls {
            let res = service.call(&breaker, grant.clone(), path, args).await;
            assert!(
                matches!(
                    res,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::PermissionDenied
                            && error.reason == "plan_mode_read_only"
                ),
                "Service::call({path}) in Plan+FullAccess must return plan_mode_read_only, got {res:?}"
            );
        }

        // Defense-in-depth: direct terminal operate authorization also refuses Plan mode.
        let term_auth = crate::api::McpHost::authorize_terminal_operate(
            &host,
            &plan_caller,
            "terminal.open",
            None,
        )
        .await;
        assert!(
            matches!(
                term_auth,
                Err(SurfaceResult::Error { ref error })
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "authorize_operate must refuse Plan mode, got {term_auth:?}"
        );

        // 2) Read-only `provider.list` succeeds in Plan mode and accurately reports `"plan"`.
        let providers = service
            .call(&breaker, grant.clone(), "provider.list", json!({}))
            .await;
        let other_model = match providers {
            SurfaceResult::Ok { value, .. } => {
                assert_eq!(value["interactionMode"], json!("plan"));
                value["providers"]
                    .as_array()
                    .and_then(|arr| arr.iter().find(|p| p["providerInstanceId"] == "codex"))
                    .and_then(|p| p["models"].as_array())
                    .and_then(|models| {
                        models
                            .iter()
                            .filter_map(|m| m["id"].as_str())
                            .find(|id| *id != "gpt-6.1-terra")
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "gpt-6.1-terra".to_owned())
            }
            other => panic!("provider.list must succeed in Plan mode, got {other:?}"),
        };

        // 3) Clearing model options does not change the inherited interaction mode.
        let clear_opts = service
            .call(
                &breaker,
                grant.clone(),
                "task.create",
                json!({
                    "task": "clear model options",
                    "target": { "options": [] },
                    "clientRequestId": "plan-esc-clear-1"
                }),
            )
            .await;
        let SurfaceResult::Ok { value, .. } = clear_opts else {
            panic!("clear options: {clear_opts:?}")
        };
        let id = value["childThreadId"]
            .as_str()
            .or_else(|| value["started"]["childThreadId"].as_str())
            .unwrap();
        let card = host.store().card(&ThreadId::new(id)).unwrap();
        assert_eq!(
            card.engine.interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        );
        assert!(
            card.engine
                .model_selection
                .options
                .as_ref()
                .is_some_and(Vec::is_empty)
        );

        //    - Overriding interactionMode to "default" is refused with `interaction_mode_escalation_denied`.
        let override_default = service
            .call(
                &breaker,
                grant.clone(),
                "task.create",
                json!({
                    "task": "escape plan via default option",
                    "target": { "options": [{ "id": "interactionMode", "value": "default" }] },
                    "clientRequestId": "plan-esc-default-1"
                }),
            )
            .await;
        assert!(
            matches!(
                override_default,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "interaction_mode_escalation_denied"
            ),
            "task.create overriding interactionMode=default must fail with interaction_mode_escalation_denied, got {override_default:?}"
        );

        //    - Worktree isolation is refused with `plan_mode_read_only`.
        let worktree_task = service
            .call(
                &breaker,
                grant.clone(),
                "task.create",
                json!({
                    "task": "make a worktree in plan mode",
                    "isolation": "worktree",
                    "clientRequestId": "plan-esc-wt-1"
                }),
            )
            .await;
        assert!(
            matches!(
                worktree_task,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "task.create with isolation=worktree in Plan must fail with plan_mode_read_only, got {worktree_task:?}"
        );

        //    - Switching to a different model still carries Plan mode onto the child card.
        let diff_model = service
            .call(
                &breaker,
                grant.clone(),
                "task.create",
                json!({
                    "task": "research with another model",
                    "target": { "model": other_model },
                    "mode": "async",
                    "clientRequestId": "plan-keep-other-model-1"
                }),
            )
            .await;
        let child_id = match diff_model {
            SurfaceResult::Ok { value, .. } => value["childThreadId"]
                .as_str()
                .or_else(|| value["started"]["childThreadId"].as_str())
                .unwrap_or_else(|| panic!("expected childThreadId in {value}"))
                .to_owned(),
            other => {
                panic!("task.create with another model should stay in Plan mode, got {other:?}")
            }
        };
        let child_card = host
            .store()
            .card(&ThreadId::new(child_id))
            .expect("child card");
        assert!(
            crate::core::is_plan_mode_card(&child_card),
            "child spawned on different model from Plan parent MUST remain in Plan mode: {:?}",
            child_card.engine
        );

        // 4) `thread.launch` also retains Plan when options are cleared.
        let launch_escape = service
            .call(
                &breaker,
                grant.clone(),
                "thread.launch",
                json!({
                    "title": "Clear options",
                    "modelSelection": { "instanceId": "codex", "model": "other-model", "options": [] },
                    "clientRequestId": "plan-launch-esc-1"
                }),
            )
            .await;
        let SurfaceResult::Ok { value, .. } = launch_escape else {
            panic!("clear options launch: {launch_escape:?}")
        };
        let card = host
            .store()
            .card(&ThreadId::new(value["threadId"].as_str().unwrap()))
            .unwrap();
        assert_eq!(
            card.engine.interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        );
        assert!(
            card.engine
                .model_selection
                .options
                .as_ref()
                .is_some_and(Vec::is_empty)
        );

        //    - Worktree strategy is refused with `plan_mode_read_only`.
        let launch_wt = service
            .call(
                &breaker,
                grant.clone(),
                "thread.launch",
                json!({
                    "title": "Worktree Launch",
                    "workspaceStrategy": { "type": "worktree", "baseRef": "HEAD" },
                    "clientRequestId": "plan-launch-wt-1"
                }),
            )
            .await;
        assert!(
            matches!(
                launch_wt,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "thread.launch with worktree in Plan must fail with plan_mode_read_only, got {launch_wt:?}"
        );

        // 5) `thread.fork` escalation prevention:
        //    - Forking with worktree workspace is refused with `plan_mode_read_only`.
        let fork_wt = service
            .call(
                &breaker,
                grant.clone(),
                "thread.fork",
                json!({
                    "sourcePoint": { "type": "latest_stable" },
                    "workspace": { "type": "worktree" },
                    "clientRequestId": "plan-fork-wt-1"
                }),
            )
            .await;
        assert!(
            matches!(
                fork_wt,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "thread.fork with worktree in Plan must fail with plan_mode_read_only, got {fork_wt:?}"
        );

        //    - Forking a non-Plan owned child thread from a Plan caller is refused with
        //      `interaction_mode_escalation_denied`.
        let fork_non_plan = service
            .call(
                &breaker,
                grant.clone(),
                "thread.fork",
                json!({
                    "threadId": non_plan_child_tid.as_str(),
                    "sourcePoint": { "type": "latest_stable" },
                    "clientRequestId": "plan-fork-non-plan-1"
                }),
            )
            .await;
        assert!(
            matches!(
                fork_non_plan,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "interaction_mode_escalation_denied"
            ),
            "thread.fork of non-Plan thread from Plan caller must fail with interaction_mode_escalation_denied, got {fork_non_plan:?}"
        );
    }

    #[tokio::test]
    async fn skill_list_uses_worktree_cwd_and_ignores_main_checkout_when_removed() {
        let (host, codex, _tmp) = make_host().await;
        let scratch = tempfile::tempdir().unwrap();
        let main_checkout = scratch.path().join("main-repo");
        let worktree_dir = scratch.path().join("wt-repo");
        std::fs::create_dir_all(main_checkout.join(".agents/skills/main-only-skill")).unwrap();
        std::fs::write(
            main_checkout.join(".agents/skills/main-only-skill/SKILL.md"),
            "---\nname: Main Only Skill\ndescription: Lives only in main checkout\n---\nMAIN_BODY",
        )
        .unwrap();
        std::fs::create_dir_all(worktree_dir.join(".agents/skills/wt-only-skill")).unwrap();
        std::fs::write(
            worktree_dir.join(".agents/skills/wt-only-skill/SKILL.md"),
            "---\nname: Worktree Only Skill\ndescription: Lives only in worktree\n---\nWT_BODY",
        )
        .unwrap();

        let main_cwd = main_checkout.to_string_lossy().into_owned();
        let wt_cwd = worktree_dir.to_string_lossy().into_owned();
        let (_main_tid, main_caller) =
            start_thread_with_text(&host, &codex, "skill-main", &main_cwd, None, "hi").await;
        let (wt_tid, wt_caller) =
            start_thread_with_text(&host, &codex, "skill-wt", &main_cwd, None, "hi").await;
        host.append(
            &wt_tid,
            vec![crate::worktree::wiring::workspace_changed(
                goat2_contracts::ThreadWorkspace {
                    mode: goat2_contracts::ThreadEnvMode::Worktree,
                    root: main_cwd.clone(),
                    worktree_path: Some(wt_cwd.clone()),
                    branch: Some("goat/skill-wt".into()),
                    base_ref: Some("HEAD".into()),
                    managed: true,
                    preparation: None,
                    note: None,
                    repository: None,
                    same_repository: None,
                },
            )],
        )
        .unwrap();

        let skill_names = |res: Option<SurfaceResult>| -> Vec<String> {
            match res.expect("skill.list handled") {
                SurfaceResult::Ok { value, .. } => value["globalSkills"]
                    .as_array()
                    .expect("globalSkills array")
                    .iter()
                    .filter_map(|entry| entry["name"].as_str().map(ToOwned::to_owned))
                    .collect(),
                other => panic!("expected Ok from skill.list, got {other:?}"),
            }
        };

        let main_skills = skill_names(
            crate::mcp::control_extended::handle_host(
                &host,
                &main_caller,
                "skill.list",
                json!({ "scope": "global", "includeBuiltIn": false }),
            )
            .await,
        );
        assert!(
            main_skills.iter().any(|n| n == "main-only-skill"),
            "main thread should see main-only-skill, got {main_skills:?}"
        );
        assert!(
            !main_skills.iter().any(|n| n == "wt-only-skill"),
            "main thread should not see wt-only-skill, got {main_skills:?}"
        );

        let wt_skills = skill_names(
            crate::mcp::control_extended::handle_host(
                &host,
                &wt_caller,
                "skill.list",
                json!({ "scope": "global", "includeBuiltIn": false }),
            )
            .await,
        );
        assert!(
            wt_skills.iter().any(|n| n == "wt-only-skill"),
            "worktree thread should see wt-only-skill, got {wt_skills:?}"
        );
        assert!(
            !wt_skills.iter().any(|n| n == "main-only-skill"),
            "worktree thread should not see main-only-skill, got {wt_skills:?}"
        );

        // Removing the worktree directory must NOT fall back to main_checkout's skills.
        std::fs::remove_dir_all(&worktree_dir).unwrap();
        let after_remove = skill_names(
            crate::mcp::control_extended::handle_host(
                &host,
                &wt_caller,
                "skill.list",
                json!({ "scope": "global", "includeBuiltIn": false }),
            )
            .await,
        );
        assert!(
            !after_remove.iter().any(|n| n == "wt-only-skill"),
            "removed worktree skill must not appear, got {after_remove:?}"
        );
        assert!(
            !after_remove.iter().any(|n| n == "main-only-skill"),
            "removed worktree must not leak main-only-skill from main checkout, got {after_remove:?}"
        );
    }

    #[tokio::test]
    async fn pr_link_watch_and_detail_refuse_missing_worktree_and_wiring_checks_preparing_and_unreadable()
     {
        let (host, codex, _tmp) = make_host().await;
        let scratch = tempfile::tempdir().unwrap();
        let main_checkout = scratch.path().join("main-repo");
        let existing_wt = scratch.path().join("existing-wt");
        let missing_wt = scratch.path().join("missing-wt");
        std::fs::create_dir_all(&main_checkout).unwrap();
        std::fs::create_dir_all(&existing_wt).unwrap();
        std::fs::create_dir_all(&missing_wt).unwrap();

        let main_cwd = main_checkout.to_string_lossy().into_owned();
        let existing_wt_cwd = existing_wt.to_string_lossy().into_owned();
        let missing_wt_cwd = missing_wt.to_string_lossy().into_owned();

        // 1) Existing worktree thread links the PR with the worktree cwd, not main_checkout.
        let (ok_tid, ok_caller) =
            start_thread_with_text(&host, &codex, "pr-wt-ok", &main_cwd, None, "hi").await;
        host.append(
            &ok_tid,
            vec![crate::worktree::wiring::workspace_changed(
                goat2_contracts::ThreadWorkspace {
                    mode: goat2_contracts::ThreadEnvMode::Worktree,
                    root: main_cwd.clone(),
                    worktree_path: Some(existing_wt_cwd.clone()),
                    branch: Some("goat/pr-wt-ok".into()),
                    base_ref: Some("HEAD".into()),
                    managed: true,
                    preparation: None,
                    note: None,
                    repository: None,
                    same_repository: None,
                },
            )],
        )
        .unwrap();
        let linked = handle_host(
            &host,
            &ok_caller,
            "pull_request.link",
            json!({ "url": "https://github.com/acme/repo/pull/42" }),
        )
        .await;
        assert!(
            matches!(linked, Some(SurfaceResult::Ok { .. })),
            "pull_request.link should succeed for existing worktree, got {linked:?}"
        );
        let stored = lookup_linked_pr(&host, &ok_tid)
            .await
            .expect("lookup_linked_pr")
            .expect("persisted link");
        assert_eq!(stored.0, existing_wt);

        // 2) Removed worktree thread refuses link, watch, read, checks, and activity fail-closed.
        let (missing_tid, missing_caller) =
            start_thread_with_text(&host, &codex, "pr-wt-missing", &main_cwd, None, "hi").await;
        host.append(
            &missing_tid,
            vec![crate::worktree::wiring::workspace_changed(
                goat2_contracts::ThreadWorkspace {
                    mode: goat2_contracts::ThreadEnvMode::Worktree,
                    root: main_cwd.clone(),
                    worktree_path: Some(missing_wt_cwd.clone()),
                    branch: Some("goat/pr-wt-missing".into()),
                    base_ref: Some("HEAD".into()),
                    managed: true,
                    preparation: None,
                    note: None,
                    repository: None,
                    same_repository: None,
                },
            )],
        )
        .unwrap();
        std::fs::remove_dir_all(&missing_wt).unwrap();

        for path in [
            "pull_request.link",
            "pull_request.watch",
            "pull_request.read",
            "pull_request.checks",
            "pull_request.activity",
        ] {
            let res = handle_host(
                &host,
                &missing_caller,
                path,
                json!({ "url": "https://github.com/acme/repo/pull/43" }),
            )
            .await;
            assert!(
                matches!(
                    res,
                    Some(SurfaceResult::Error { ref error })
                        if error.code == ErrorCode::Unavailable
                            && error.reason == "worktree_missing"
                ),
                "{path} must fail closed with worktree_missing when worktree is removed, got {res:?}"
            );
        }

        // 3) Direct resolver checks: WorktreePreparing and WorktreeUnreadable.
        let mut card = host.store().card(&missing_tid).expect("missing_tid card");
        card.workspace = Some(goat2_contracts::ThreadWorkspace {
            mode: goat2_contracts::ThreadEnvMode::Worktree,
            root: main_cwd.clone(),
            worktree_path: None,
            branch: None,
            base_ref: Some("HEAD".into()),
            managed: true,
            preparation: Some(goat2_contracts::WorktreePreparation::Preparing),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(
            crate::worktree::wiring::resolve_existing_thread_cwd(&card),
            Err(crate::worktree::wiring::WorktreeCwdError::WorktreePreparing)
        );

        let regular_file = scratch.path().join("not-a-dir.txt");
        std::fs::write(&regular_file, "file").unwrap();
        card.workspace = Some(goat2_contracts::ThreadWorkspace {
            mode: goat2_contracts::ThreadEnvMode::Worktree,
            root: main_cwd,
            worktree_path: Some(regular_file.to_string_lossy().into_owned()),
            branch: Some("goat/unreadable".into()),
            base_ref: Some("HEAD".into()),
            managed: true,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        });
        assert!(matches!(
            crate::worktree::wiring::resolve_existing_thread_cwd(&card),
            Err(crate::worktree::wiring::WorktreeCwdError::WorktreeUnreadable { .. })
        ));

        // 4) Sending a follow-up message while the worktree is removed refuses with the typed
        //    missing-worktree reason rather than launching a turn that fails with "cwd unavailable".
        let send_err = host
            .command(ClientFrame::SendInput {
                machine: None,
                req_id: "send-missing-wt".into(),
                client_request_id: "send-missing-wt-1".into(),
                thread_id: missing_tid.clone(),
                text: "follow up while worktree is gone".into(),
                mode: InputMode::Followup,
                workspace_strategy: None,
                attachments: None,
                context_records: None,
            })
            .await
            .expect_err("SendInput must refuse when the worktree folder is missing");
        assert_eq!(
            send_err.code,
            goat2_contracts::AgentSurfaceErrorCode::Unavailable
        );
        assert_eq!(send_err.reason, "worktree_missing");
        assert!(!send_err.retryable);
        assert!(
            send_err.message.contains("no longer exists")
                && send_err.message.contains("recreate or restore"),
            "SendInput refusal should explain the missing worktree and recovery path, got: {}",
            send_err.message
        );

        // 5) Child results arriving while the parent's worktree is missing must still be recorded
        //    (`LogEvent::ChildReported`) rather than silently dropped by the actor.
        let child_id = ThreadId::new("child-done-while-parent-wt-missing");
        host.send(
            &missing_tid,
            crate::core::actor::Msg::ChildResult {
                outcome: crate::core::ChildOutcome {
                    child_thread_id: child_id.clone(),
                    child_run_id: None,
                    status: goat2_contracts::ChildResultStatus::Completed,
                    summary: "child finished cleanly".into(),
                    cursor: goat2_contracts::ThreadCursor {
                        epoch: goat2_contracts::Epoch::new("1"),
                        seq: 1,
                    },
                },
                delivered_in_wait: false,
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut recorded_child_report = false;
        while Instant::now() < deadline {
            if host
                .store()
                .read_after(&missing_tid, 0)
                .unwrap()
                .iter()
                .any(|line| {
                    matches!(
                        &line.event,
                        goat2_contracts::LogEvent::ChildReported(rep)
                            if rep.child_thread_id == child_id
                    )
                })
            {
                recorded_child_report = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            recorded_child_report,
            "ChildReported must be persisted on parent even when parent worktree is missing"
        );
    }
}
