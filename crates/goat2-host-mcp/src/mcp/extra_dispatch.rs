//! Router half of the extra MCP paths (pull requests, review findings, computer use, thread queues,
//! SSH compatibility aliases, docs, environment, remote update and the extra core paths): argument
//! validation and dispatch into `McpHost`. The host-backed handlers stay in goat2-host
//! `mcp/extra_dispatch.rs` (PART_HOT Wave 2 W2-mcp), which re-exports this module.

use goat2_contracts::ReviewFindingsRecordMcpInput;
use serde_json::Value;

use crate::api::{self, Caller, ErrorCode, SurfaceResult};

// The typed argument structs, `check_decode`, `decode_arg` and `is_approval_gated_write_path` live in
// goat2-host-ports (the router validates with them, the host handlers decode with them).
pub use goat2_host_ports::mcp::extra_dispatch::*;

/// Validate arguments for all extra paths (Subagent A's 5 core paths + Subagent B's 20 paths).
/// Returns `None` if `path` is not handled by `extra_dispatch`.
pub fn validate(path: &str, args: &Value) -> Option<Result<(), serde_json::Error>> {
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
        "pull_request.action" => Some(check_decode::<goat2_contracts::PullRequestActionMcpInput>(
            args,
        )),
        "pull_request.create" => Some(check_decode::<goat2_contracts::PullRequestCreateMcpInput>(
            args,
        )),
        // Review findings
        "review_findings.record" => Some(check_decode::<ReviewFindingsRecordMcpInput>(args)),
        "review_findings.export" => Some(check_decode::<ReviewFindingsExportArgs>(args)),
        // Computer use & consent-gated browser state handoff
        "computer_use.request" => Some(check_decode::<ComputerUseRequestArgs>(args)),
        "computer_use.update" => Some(check_decode::<ComputerUseUpdateArgs>(args)),
        "browser.export_state" => Some(check_decode::<BrowserExportStateArgs>(args)),
        "browser.import_state" => Some(check_decode::<BrowserImportStateArgs>(args)),
        // Queue
        "queue.list" | "thread.queue.list" => Some(check_decode::<QueueListArgs>(args)),
        "queue.read" => Some(check_decode::<QueueReadArgs>(args)),
        "queue.edit" | "thread.queue.edit" => Some(check_decode::<QueueEditArgs>(args)),
        "queue.cancel" | "thread.queue.cancel" => Some(check_decode::<QueueCancelArgs>(args)),
        "queue.reorder" | "thread.queue.reorder" => Some(check_decode::<QueueReorderArgs>(args)),
        "queue.resume" => Some(check_decode::<QueueResumeArgs>(args)),
        "queue.hold" | "thread.queue.hold" => Some(check_decode::<QueueHoldArgs>(args)),
        // Goal control
        "goal.pause" => Some(check_decode::<GoalPauseArgs>(args)),
        "goal.resume" => Some(check_decode::<GoalResumeArgs>(args)),
        // Side chat & 65% pre-compaction context fork
        "thread.side_chat.create" => Some(check_decode::<ThreadSideChatCreateArgs>(args)),
        "thread.pre_compact_fork" => Some(check_decode::<ThreadPreCompactForkArgs>(args)),
        // Background processes
        "process.run" => Some(check_decode::<ProcessRunArgs>(args)),
        "process.read" => Some(check_decode::<ProcessReadArgs>(args)),
        "process.list" => Some(check_decode::<ProcessListArgs>(args)),
        "process.stop" => Some(check_decode::<ProcessStopArgs>(args)),
        "server.start" => Some(check_decode::<ServerStartArgs>(args)),
        "server.list" => Some(check_decode::<ServerListArgs>(args)),
        "server.open" => Some(check_decode::<ServerOpenArgs>(args)),
        "server.logs" => Some(check_decode::<ServerLogsArgs>(args)),
        "server.restart" | "server.stop" => Some(check_decode::<ServerWriteArgs>(args)),
        "server.stop_all" => Some(check_decode::<ServerStopAllArgs>(args)),
        // SSH compatibility
        "ssh.thread_launch" => Some(check_decode::<SshThreadLaunchArgs>(args)),
        "ssh.host_list" => Some(check_decode::<SshHostListArgs>(args)),
        "ssh.host_status" => Some(check_decode::<SshHostStatusArgs>(args)),
        "ssh.host_prepare" => Some(check_decode::<SshHostPrepareArgs>(args)),
        "ssh.host_add" => Some(check_decode::<SshHostAddArgs>(args)),
        "ssh.host_forget" => Some(check_decode::<SshHostForgetArgs>(args)),
        // Docs and environment inspection
        "docs.search" => Some(check_decode::<super::docs::DocsSearchArgs>(args)),
        "docs.read" => Some(check_decode::<super::docs::DocsReadArgs>(args)),
        "environment.read" => Some(check_decode::<super::environment::EnvironmentReadArgs>(
            args,
        )),
        "repo.map" => Some(check_decode::<goat2_host_ports::mcp::repo_map::RepoMapArgs>(args)),
        // Thread groups and force stop (P15-6)
        "thread_group.create" => Some(check_decode::<goat2_contracts::ThreadGroupCreateInput>(
            args,
        )),
        "thread_group.list" => Some(check_decode::<goat2_contracts::ThreadGroupListInput>(args)),
        "thread_group.read" => Some(check_decode::<goat2_contracts::ThreadGroupReadInput>(args)),
        "thread_group.update" => Some(check_decode::<goat2_contracts::ThreadGroupUpdateInput>(
            args,
        )),
        "thread_group.delete" => Some(check_decode::<goat2_contracts::ThreadGroupDeleteInput>(
            args,
        )),
        "thread_group.spawn" => Some(check_decode::<goat2_contracts::ThreadGroupSpawnInput>(args)),
        "thread.force_stop" => Some(check_decode::<goat2_contracts::ThreadForceStopInput>(args)),
        // Thread boards: each input denies unknown fields, so no author, member or partition can be
        // supplied; the host resolves the caller itself.
        "board.read" => Some(check_decode::<goat2_contracts::BoardReadInput>(args)),
        "board.post" => Some(check_decode::<goat2_contracts::BoardPostInput>(args)),
        "board.wait" => Some(check_decode::<goat2_contracts::BoardWaitInput>(args)),
        "board.ack" => Some(check_decode::<goat2_contracts::BoardAckInput>(args)),
        "board.channel" => Some(check_decode::<goat2_contracts::BoardChannelInput>(args)),
        "board.members" => Some(check_decode::<goat2_contracts::BoardMembersInput>(args)),
        "board.join" => Some(check_decode::<goat2_contracts::BoardJoinInput>(args)),
        "board.leave" => Some(check_decode::<goat2_contracts::BoardLeaveInput>(args)),
        "board.plan.read" => Some(check_decode::<goat2_contracts::BoardPlanReadInput>(args)),
        "board.plan.update" => Some(check_decode::<goat2_contracts::BoardPlanUpdateInput>(args)),
        // Cloud agents
        "cloud.capabilities" | "cloud.preflight" | "cloud.status" | "cloud.start"
        | "cloud.sleep" | "cloud.wake" | "cloud.keep_awake" | "cloud.raise_budget"
        | "cloud.stop" => {
            goat2_host_ports::mcp::cloud::step(path, args).map(|step| step.map(|_| ()))
        }
        // Remote update orchestration
        _ => None,
    }
}

/// Dispatch extra paths from `mcp::Service`. Returns `None` if `path` is not handled here.
pub async fn dispatch(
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
            let _permit = service.history_reads.acquire().await.ok();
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
        | "pull_request.action"
        | "pull_request.create"
        | "review_findings.record"
        | "review_findings.export"
        | "computer_use.request"
        | "computer_use.update"
        | "browser.export_state"
        | "browser.import_state"
        | "queue.list"
        | "queue.read"
        | "queue.hold"
        | "queue.edit"
        | "queue.cancel"
        | "queue.reorder"
        | "queue.resume"
        | "goal.pause"
        | "goal.resume"
        | "thread.side_chat.create"
        | "thread.pre_compact_fork"
        | "process.run"
        | "process.read"
        | "process.list"
        | "process.stop"
        | "server.start"
        | "server.list"
        | "server.open"
        | "server.logs"
        | "server.restart"
        | "server.stop"
        | "server.stop_all"
        | "ssh.thread_launch"
        | "ssh.host_list"
        | "ssh.host_status"
        | "ssh.host_prepare"
        | "ssh.host_add"
        | "ssh.host_forget"
        | "docs.search"
        | "docs.read"
        | "environment.read"
        | "repo.map"
        | "job.create"
        | "job.list"
        | "job.read"
        | "job.stop_running"
        | "thread_group.create"
        | "thread_group.list"
        | "thread_group.read"
        | "thread_group.update"
        | "thread_group.delete"
        | "thread_group.spawn"
        | "thread.force_stop"
        | "project.secrets_check"
        | "board.read"
        | "board.post"
        | "board.wait"
        | "board.ack"
        | "board.channel"
        | "board.members"
        | "board.join"
        | "board.leave"
        | "board.plan.read"
        | "board.plan.update"
        | "cloud.capabilities"
        | "cloud.preflight"
        | "cloud.status"
        | "cloud.start"
        | "cloud.sleep"
        | "cloud.wake"
        | "cloud.keep_awake"
        | "cloud.raise_budget"
        | "cloud.stop" => {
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
