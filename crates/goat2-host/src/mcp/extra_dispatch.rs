//! Host-backed MCP handlers and validation/dispatch routing for pull requests,
//! review findings, computer use, thread queues, SSH compatibility aliases, and
//! additional core paths (`decision.request`, `task.read`, `task.cancel`,
//! `thread.search`, `thread.unwatch`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use goat2_contracts::{
    InputId, PullRequestState, PullRequestSummary, ReviewDecision, ReviewEntryInput, ReviewFinding,
    ReviewFindingsRecordMcpInput, ReviewFindingsRecordMcpResult, ReviewId, ReviewOutcome,
    ReviewRecordedDecision, ReviewRecordedEntry, ReviewRecordedOutcome, ThreadCard, ThreadId,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{
    self, AskKind, Caller, Command, ErrorCode, MachineStatusArgs, McpHost, RequestAskArgs,
    SurfaceError, SurfaceResult, ThreadLaunchArgs, WsHost,
};
use crate::core::Host;
use crate::cua::approvals::{AppAnswer, is_excluded};
use crate::cua::engine::ApprovalDesk;
use crate::cua::manifest::app_key;
use crate::forge::host::ForgeHostError;

const PR_LINKS_FILE: &str = "pr-links.json";
const REVIEW_FINDINGS_DIR: &str = "review-findings";
const MAX_CUA_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1_000;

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewFindingsExportArgs {
    pub task_id: String,
}

/// `computer_use.request` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputerUseRequestArgs {
    pub purpose: String,
    #[serde(default)]
    pub apps: Option<Vec<String>>,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueReorderArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    pub queued_run_ids: Vec<InputId>,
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
/// Allows the caller's own thread, a direct child (`parent.thread_id == caller.thread_id`),
/// or a thread locally launched by the caller (`remote_dispatch().is_local_launch_of(...)`).
fn resolve_thread_target(
    host: &Host,
    caller: &Caller,
    opt_tid: Option<&ThreadId>,
) -> Result<ThreadCard, Box<SurfaceError>> {
    let tid = opt_tid.unwrap_or(&caller.thread_id);
    let Some(card) = host.store().card(tid) else {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            format!("Thread '{tid}' was not found."),
            false,
        )));
    };
    let is_self = tid == &caller.thread_id;
    let is_child = card
        .parent
        .as_ref()
        .is_some_and(|parent| parent.thread_id == caller.thread_id);
    let is_launched = host
        .remote_dispatch()
        .is_local_launch_of(&caller.thread_id, tid);
    if !is_self && !is_child && !is_launched {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_your_child",
            "A thread may only act on itself, its children, or threads it launched.",
            false,
        )));
    }
    Ok(card)
}

fn owned_thread_ids(host: &Host, caller: &Caller) -> Vec<ThreadId> {
    let mut ids = vec![caller.thread_id.clone()];
    let remote = host.remote_dispatch();
    for card in host.store().cards() {
        if card.id == caller.thread_id {
            continue;
        }
        let is_child = card
            .parent
            .as_ref()
            .is_some_and(|parent| parent.thread_id == caller.thread_id);
        let is_launched = remote.is_local_launch_of(&caller.thread_id, &card.id);
        if is_child || is_launched {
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

fn load_pr_links(data_dir: &Path) -> std::io::Result<BTreeMap<String, PersistedPrLink>> {
    let path = data_dir.join(PR_LINKS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(err),
    }
}

fn save_pr_link(data_dir: &Path, entry: PersistedPrLink) -> std::io::Result<()> {
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut map = load_pr_links(data_dir)?;
    map.insert(entry.thread_id.to_string(), entry);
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
    let cwd = PathBuf::from(&card.engine.cwd);
    let data_dir = host.options().data_dir.clone();

    // Check run liveness before any forge network I/O, then release the fence across the
    // network round-trip so a Stop never blocks on forge latency; re-acquire the fence
    // below before committing the link.
    if let Err(e) = host.fence(caller).await {
        return *e;
    }

    let summary = if let Some(raw_url) = args.url {
        let parsed = match parse_pr_url(&raw_url) {
            Ok(p) => p,
            Err(msg) => return invalid_params(msg),
        };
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
        let summary = host
            .forge()
            .linked_thread_pr(&tid)
            .map(|l| l.summary)
            .or_else(|| persisted_links.get(tid.as_str()).map(|p| p.summary.clone()));
        let Some(summary) = summary else {
            continue;
        };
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
        rows.push((
            tid.to_string(),
            url.clone(),
            json!({
                "threadId": tid,
                "url": url,
                "host": summary.host,
                "repository": summary.repository,
                "number": summary.number,
                "state": summary.state,
                "title": summary.title,
                "watching": false,
                "pullRequest": summary,
            }),
        ));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let items: Vec<Value> = rows.into_iter().map(|(_, _, v)| v).collect();
    let total = items.len();

    SurfaceResult::ok(json!({
        "pullRequests": items,
        "items": items,
        "total": total,
        "nextCursor": Value::Null,
    }))
}

async fn handle_pr_watch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestWatchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err) = resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        return (*err).into();
    }
    if let Some(ref raw_url) = args.url
        && let Err(msg) = parse_pr_url(raw_url)
    {
        return invalid_params(msg);
    }
    // Honest refusal: GOAT 2 does not yet run a background PR watcher that wakes the thread on
    // check/review/conflict changes. Reporting `watching: true` would cause agents to stall.
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "not_supported",
        "pull_request.watch is not supported yet because no live host PR wake watcher is wired. Use pull_request.read or pull_request.checks to inspect status.",
        false,
    )
}

async fn handle_pr_unwatch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: PullRequestUnwatchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Err(err) = resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        return (*err).into();
    }
    if let Some(ref raw_url) = args.url
        && let Err(msg) = parse_pr_url(raw_url)
    {
        return invalid_params(msg);
    }
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "not_supported",
        "pull_request.unwatch is not supported yet because no live host PR wake watcher is wired.",
        false,
    )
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
    let cwd = linked
        .as_ref()
        .map(|(c, _)| c.clone())
        .unwrap_or_else(|| PathBuf::from(&card.engine.cwd));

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
                    "activity": reviewers,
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
}

/// Validate `task_id` has no path traversal or unsafe characters and map `(owner, task_id)` to a
/// collision-free, case-safe JSON filename.
pub(crate) fn safe_review_task_filename(
    owner_thread_id: &str,
    task_id: &str,
) -> Result<String, Box<SurfaceError>> {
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
        crate::util::stable_id(&[owner_thread_id, trimmed])
    ))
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
        }),
        Err(err) => Err(err),
    }
}

async fn handle_review_findings_record(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let input: ReviewFindingsRecordMcpInput = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let task_tid = ThreadId::new(input.task_id.0.trim());
    let task_card = match resolve_thread_target(host, caller, Some(&task_tid)) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let filename = match safe_review_task_filename(caller.thread_id.as_str(), task_card.id.as_str())
    {
        Ok(name) => name,
        Err(err) => return (*err).into(),
    };
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let task_id_str = task_card.id.to_string();
    let ledger_path = host
        .options()
        .data_dir
        .join(REVIEW_FINDINGS_DIR)
        .join(filename);
    let run_id = caller.run_id.to_string();

    let result = tokio::task::spawn_blocking(
        move || -> Result<ReviewFindingsRecordMcpResult, Box<SurfaceResult>> {
            let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
            let mut ledger = load_review_ledger(&ledger_path, &task_id_str).map_err(|err| {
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
                return Ok(ReviewFindingsRecordMcpResult {
                    task_id: input.task_id,
                    review_ledger: ledger.entries,
                    findings,
                });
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
                    let Some(prior_decision) = decisions_by_finding.get(&o.finding_id.0).copied() else {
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

        ledger.entries.extend(appended);
        if let Some(ref req_id) = input.client_request_id {
            ledger
                .applied_requests
                .insert(req_id.0.clone(), input.entries);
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
        Ok(ReviewFindingsRecordMcpResult {
            task_id: input.task_id,
            review_ledger: ledger.entries,
            findings,
        })
    },
    )
    .await;

    match result {
        Ok(Ok(payload)) => SurfaceResult::ok(payload),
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
    let task_tid = ThreadId::new(args.task_id.trim());
    let task_card = match resolve_thread_target(host, caller, Some(&task_tid)) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let filename = match safe_review_task_filename(caller.thread_id.as_str(), task_card.id.as_str())
    {
        Ok(name) => name,
        Err(err) => return (*err).into(),
    };
    let task_id = task_card.id.to_string();
    let ledger_path = host
        .options()
        .data_dir
        .join(REVIEW_FINDINGS_DIR)
        .join(filename);

    let ledger = match tokio::task::spawn_blocking(move || {
        let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
        load_review_ledger(&ledger_path, &task_id)
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())))
    {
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

    let findings = materialize_review_findings(&ledger.entries);
    let count = findings.len();
    SurfaceResult::ok(json!({
        "taskId": ledger.task_id,
        "reviewLedger": ledger.entries,
        "findings": findings,
        "count": count,
    }))
}

// ------------------------------------------------------------------ Computer Use

fn clean_cua_apps(apps: Option<Vec<String>>) -> Result<Vec<String>, Box<SurfaceResult>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in apps.unwrap_or_default() {
        let trimmed = raw.trim().to_owned();
        if trimmed.is_empty() {
            return Err(Box::new(invalid_params(
                "Application names in apps must not be empty.",
            )));
        }
        if is_excluded(&trimmed) {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "app_excluded",
                format!("Application '{trimmed}' cannot be controlled by computer use."),
                false,
            )));
        }
        if seen.insert(app_key(&trimmed)) {
            out.push(trimmed);
        }
    }
    Ok(out)
}

async fn current_always_allowed(host: &Host, thread_id: &ThreadId) -> Vec<String> {
    let Some(desk) = host.cua_desk().cloned() else {
        return Vec::new();
    };
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || desk.always_allowed_apps(&tid).unwrap_or_default())
        .await
        .unwrap_or_default()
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
    let requested_apps = match clean_cua_apps(args.apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    let expires_at = if let Some(ms) = args.timeout_ms {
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

    let serves_cua = WsHost::serves_computer_use_apps(host);
    let always_allowed = current_always_allowed(host, &caller.thread_id).await;
    let always_keys: HashSet<String> = always_allowed.iter().map(|a| app_key(a)).collect();

    let mut unapproved = Vec::new();
    if let Some(desk) = host.cua_desk() {
        let person_started = desk.person_started(&caller.thread_id, &caller.run_id).await;
        for app in &requested_apps {
            match desk.answer(&caller.thread_id, &caller.run_id, app).await {
                Some(AppAnswer::Deny) => {
                    return SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "app_denied",
                        format!("Computer use for '{app}' was declined in this run."),
                        false,
                    );
                }
                Some(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => {}
                None if person_started && always_keys.contains(&app_key(app)) => {}
                None => unapproved.push(app.clone()),
            }
        }
        if !requested_apps.is_empty() && unapproved.is_empty() {
            return SurfaceResult::ok(json!({
                "granted": true,
                "purpose": purpose,
                "apps": requested_apps,
                "alwaysAllowedApps": always_allowed,
                "servesComputerUseApps": serves_cua,
            }));
        }
    } else {
        unapproved = requested_apps.clone();
    }

    let summary = if unapproved.is_empty() {
        format!("Allow computer use: {purpose}")
    } else {
        format!(
            "Allow computer use for {}: {purpose}",
            unapproved.join(", ")
        )
    };
    let detail = if unapproved.is_empty() {
        format!("Requested computer use for this thread.\nPurpose: {purpose}")
    } else {
        format!(
            "Requested computer use for apps: {}.\nPurpose: {purpose}",
            unapproved.join(", ")
        )
    };

    let ask_result = McpHost::request_ask(
        host,
        caller,
        RequestAskArgs {
            kind: AskKind::Approval,
            summary,
            detail: Some(detail),
            options: Vec::new(),
            recommended: None,
            questions: Vec::new(),
            expires_at,
            client_request_id: args.client_request_id,
        },
    )
    .await;

    match ask_result {
        SurfaceResult::NeedsHuman {
            mut handoff,
            next,
            cell_abort,
        } => {
            handoff.target_path = "computer_use.request".to_owned();
            SurfaceResult::NeedsHuman {
                handoff,
                next,
                cell_abort,
            }
        }
        other => other,
    }
}

async fn handle_computer_use_update(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ComputerUseUpdateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let requested_apps = match clean_cua_apps(args.apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    let revoke_apps: Vec<String> = args
        .revoke_apps
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    let mut revoked = Vec::new();
    {
        // Hold the run fence across revocations, then release before `McpHost::request_ask`
        // (which acquires the same fence lock).
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Some(desk) = host.cua_desk().cloned() {
            for app in &revoke_apps {
                let desk_clone = desk.clone();
                let tid = caller.thread_id.clone();
                let app_clone = app.clone();
                match tokio::task::spawn_blocking(move || desk_clone.revoke(&tid, &app_clone)).await
                {
                    Ok(Ok(_)) => revoked.push(app.clone()),
                    Ok(Err(err)) => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "cua_revoke_failed",
                            format!("Failed to revoke computer use for '{app}': {err:?}"),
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

    let mut needs_approval = Vec::new();
    if let Some(desk) = host.cua_desk() {
        let person_started = desk.person_started(&caller.thread_id, &caller.run_id).await;
        for app in &requested_apps {
            match desk.answer(&caller.thread_id, &caller.run_id, app).await {
                Some(AppAnswer::Deny) => {
                    return SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "app_denied",
                        format!("Computer use for '{app}' was declined in this run."),
                        false,
                    );
                }
                Some(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => {}
                None if person_started && always_keys.contains(&app_key(app)) => {}
                None => needs_approval.push(app.clone()),
            }
        }
    } else {
        needs_approval = requested_apps;
    }

    if !needs_approval.is_empty() {
        let ask_result = McpHost::request_ask(
            host,
            caller,
            RequestAskArgs {
                kind: AskKind::Approval,
                summary: format!("Allow computer use for {}", needs_approval.join(", ")),
                detail: Some(format!(
                    "Requested additional computer use access for apps: {}.",
                    needs_approval.join(", ")
                )),
                options: Vec::new(),
                recommended: None,
                questions: Vec::new(),
                expires_at: None,
                client_request_id: args.client_request_id,
            },
        )
        .await;
        return match ask_result {
            SurfaceResult::NeedsHuman {
                mut handoff,
                next,
                cell_abort,
            } => {
                handoff.target_path = "computer_use.update".to_owned();
                SurfaceResult::NeedsHuman {
                    handoff,
                    next,
                    cell_abort,
                }
            }
            other => other,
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
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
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
            input_ids: args.queued_run_ids,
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

    // Fall back to name lookup across fleet machines if target was given by display name.
    if let SurfaceResult::Ok { value, .. } =
        McpHost::machine_status(host, caller, MachineStatusArgs { node_id: None }).await
        && let Some(machines) = value.get("machines").and_then(Value::as_array)
    {
        let matched: Vec<Value> = machines
            .iter()
            .filter(|m| {
                m.pointer("/status/machine/name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.eq_ignore_ascii_case(&target))
                    || m.pointer("/status/machine/nodeId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| id == target)
            })
            .cloned()
            .collect();
        if !matched.is_empty() {
            return SurfaceResult::ok(json!({
                "host": target,
                "status": {
                    "thisMachine": value.get("thisMachine").cloned().unwrap_or(Value::Null),
                    "machines": matched,
                },
            }));
        }
    }

    direct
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
        ClientFrame, InputMode, MachineRef, ModelSelection, ProviderProbeResult, RuntimeMode,
        ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
        ThreadKind,
    };

    use super::*;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    fn sample_probe() -> ProviderProbeResult {
        ProviderProbeResult {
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

    async fn make_host() -> (Host, FakeEngine, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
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
            req_id: "init".to_owned(),
            client_request_id: "init-refresh".to_owned(),
            instance_id: None,
            refresh_models: Some(true),
        })
        .await
        .unwrap();
        (host, codex, dir)
    }

    async fn start_thread(
        host: &Host,
        codex: &FakeEngine,
        key: &str,
        cwd: &str,
    ) -> (ThreadId, Caller) {
        let id = host
            .command(ClientFrame::StartThread {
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
                runtime_mode: Some(RuntimeMode::FullAccess),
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
    fn safe_review_task_filename_rejects_path_traversal_and_isolates_owners() {
        let a = safe_review_task_filename("thr_a", "task_review-1").unwrap();
        let b = safe_review_task_filename("thr_b", "task_review-1").unwrap();
        let upper = safe_review_task_filename("thr_a", "TASK_REVIEW-1").unwrap();
        assert!(a.ends_with(".json"));
        assert_ne!(a, b);
        assert_ne!(a, upper);
        assert!(safe_review_task_filename("thr_a", "../escape").is_err());
        assert!(safe_review_task_filename("thr_a", "a/b").is_err());
        assert!(safe_review_task_filename("thr_a", "a\\b").is_err());
        assert!(safe_review_task_filename("thr_a", "").is_err());
    }

    #[tokio::test]
    async fn review_findings_record_replay_ownership_and_export() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread(&host, &codex, "rev-thread", &cwd).await;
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
            make_entry(tid.as_str(), "req-stale"),
        )
        .await
        .unwrap();
        assert!(matches!(
            fenced,
            SurfaceResult::Error { ref error } if error.reason == "no_active_run"
        ));

        let input = make_entry(tid.as_str(), "req-1");
        let first = handle_host(&host, &caller, "review_findings.record", input.clone())
            .await
            .unwrap();
        assert!(first.is_ok(), "{first:?}");
        let SurfaceResult::Ok { value: v1, .. } = first else {
            unreachable!()
        };
        assert_eq!(v1["findings"].as_array().unwrap().len(), 1);
        assert_eq!(v1["reviewLedger"].as_array().unwrap().len(), 1);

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
                "taskId": tid,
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

        // Export matches persisted state.
        let exported = handle_host(
            &host,
            &caller,
            "review_findings.export",
            json!({ "taskId": tid }),
        )
        .await
        .unwrap();
        let SurfaceResult::Ok { value: ve, .. } = exported else {
            panic!("expected ok export: {exported:?}");
        };
        assert_eq!(ve["count"], json!(1));
        assert_eq!(ve["reviewLedger"].as_array().unwrap().len(), 2);

        // Corrupt ledger file must surface storage_failed rather than silently overwriting.
        let fname = safe_review_task_filename(caller.thread_id.as_str(), tid.as_str()).unwrap();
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
            json!({ "taskId": tid }),
        )
        .await
        .unwrap();
        assert!(matches!(
            corrupt,
            SurfaceResult::Error { ref error } if error.reason == "storage_failed"
        ));
    }

    #[tokio::test]
    async fn pull_request_link_list_fencing_and_honest_watch_refusal() {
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

        // Link PR on caller's thread.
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

        // List PRs shows linked PR with watching: false.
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
        assert_eq!(list_v["total"], json!(1));
        assert_eq!(list_v["pullRequests"][0]["watching"], json!(false));

        // Watch / unwatch honestly return Unavailable/not_supported instead of pretending to watch.
        for path in ["pull_request.watch", "pull_request.unwatch"] {
            let res = handle_host(&host, &caller, path, json!({})).await.unwrap();
            assert!(
                matches!(
                    res,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::Unavailable && error.reason == "not_supported"
                ),
                "{path} must return Unavailable/not_supported, got {res:?}"
            );
        }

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

    #[tokio::test]
    async fn queue_list_read_edit_reorder_cancel_and_resume() {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread(&host, &codex, "queue-thread", &cwd).await;

        // Enqueue two inputs while the first run is active.
        for (i, text) in ["first queued", "second queued"].into_iter().enumerate() {
            host.command(ClientFrame::SendInput {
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

        // queue.reorder
        let reordered = handle_host(
            &host,
            &caller,
            "queue.reorder",
            json!({ "queuedRunIds": [id2.clone(), id1.clone()], "clientRequestId": "ro1" }),
        )
        .await
        .unwrap();
        assert!(reordered.is_ok(), "{reordered:?}");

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
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (_, caller) = start_thread(&host, &codex, "cua-thread", &cwd).await;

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

        // Normal app opens person-only approval handoff.
        let req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Check document layout",
                "apps": ["com.apple.TextEdit"],
                "clientRequestId": "cua-1"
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
}
