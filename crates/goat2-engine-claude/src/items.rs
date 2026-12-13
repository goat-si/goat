//! Claude tool calls, questions and plans as GOAT TurnItem bodies.
//!
//! Ported from GOAT v1 (origin/dev 916b5ccc):
//! - tool classification and request kinds: `ClaudeToolFrames.ts:72-128`
//! - command input, file name, request summary, web search patterns/results:
//!   `ClaudeToolFrames.ts:178-183,268-273,455-503`
//! - subagent report text: `ClaudeToolFrames.ts:378-440`
//! - AskUserQuestion questions and answers: `ClaudeAdapterV2.ts:1917-1983`
//! - TodoWrite steps: `ClaudeAdapterV2.ts:1985-2016`
//! - ExitPlanMode plan text: `claudeProposedPlan`, `ClaudeAdapterV2.ts:2166-2175`
//! - approval presentation and removal-check denial: `ClaudeApproval.ts`
//!
//! Tool output is not kept (`outputOmitted`), as the Codex driver does: the log stores tools as
//! name, summary and engine locator only, plus a finished dynamic tool's compact output metadata
//! (v1 compactDynamicToolOutput) and a goat_call's target.

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, FileChangeDetail, PlanStep, PlanStepStatus,
    ProviderRequestKind, TurnItemBody, UserInputOption, UserInputQuestion, WebSearchResult,
};
use serde_json::{Map, Value, json};

mod patch;
mod prompts;

pub use patch::FILE_CHANGE_PATCH_MAX_BYTES;
pub(crate) use patch::scrub_file_change_patch;
// Kept at its original crate path; the current callers live inside the patch module.
#[allow(unused_imports)]
pub(crate) use patch::scrub_unified_patch_with;
use patch::*;
pub use prompts::{
    approval_presentation, proposed_plan, removal_denial, sdk_answers, strip_vt, todo_steps,
    user_input_questions,
};

/// Which TurnItem a tool call becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolItemType {
    CommandExecution,
    FileChange,
    DynamicTool,
    WebSearch,
}

fn normalize_tool_name(tool_name: &str) -> String {
    tool_name
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect()
}

/// v1 `classifyClaudeNativeTool`.
pub fn classify_tool(tool_name: &str) -> (ToolItemType, ProviderRequestKind) {
    use ProviderRequestKind::{Command, FileChange, FileRead};
    use ToolItemType as T;
    let normalized = normalize_tool_name(tool_name);
    match normalized.as_str() {
        "agent" => (T::DynamicTool, Command),
        "bash" => (T::CommandExecution, Command),
        "edit" => (T::FileChange, FileChange),
        "glob" => (T::DynamicTool, FileRead),
        "grep" => (T::DynamicTool, FileRead),
        "ls" => (T::DynamicTool, FileRead),
        "monitor" => (T::DynamicTool, Command),
        "multiedit" => (T::FileChange, FileChange),
        "notebookedit" => (T::FileChange, FileChange),
        "read" => (T::DynamicTool, FileRead),
        "sendmessage" => (T::DynamicTool, Command),
        "task" => (T::DynamicTool, Command),
        "taskstop" => (T::DynamicTool, Command),
        "todowrite" => (T::DynamicTool, Command),
        "toolsearch" => (T::DynamicTool, Command),
        "webfetch" => (T::WebSearch, Command),
        "websearch" => (T::WebSearch, Command),
        "write" => (T::FileChange, FileChange),
        _ => (T::DynamicTool, Command),
    }
}

/// True for the tools that launch a Claude subagent (`Agent`, older `Task`).
pub fn is_subagent_tool(tool_name: &str) -> bool {
    tool_name == "Agent" || tool_name == "Task"
}

fn first_string(input: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        input
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    })
}

fn json_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// v1 `claudeTruncate`: at most `max` characters.
pub fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// v1 `commandInputFromClaudeTool`.
pub fn command_input(tool_name: &str, input: &Value) -> String {
    first_string(input, &["command", "cmd", "script"])
        .unwrap_or_else(|| format!("{tool_name}: {}", json_text(input)))
}

/// v1 `fileNameFromClaudeTool`.
pub fn file_name(tool_name: &str, input: &Value) -> String {
    first_string(
        input,
        &["file_path", "notebook_path", "path", "filename", "fileName"],
    )
    .unwrap_or_else(|| format!("{tool_name} result"))
}

/// v1 `summarizeClaudeToolRequest`.
pub fn summarize_tool_request(tool_name: &str, input: &Value) -> String {
    if goat2_contracts::is_screen_tool_call(Some(tool_name), input) {
        return "Screen tool".to_string();
    }
    if goat2_contracts::is_code_run_tool_call(Some(tool_name), input) {
        return "Code mode".to_string();
    }
    if tool_name == GOAT_CALL_TOOL {
        let target = goat_call_target(input);
        if let Some(path) = target.get("path").and_then(Value::as_str) {
            return format!("{tool_name}: {}", truncate(path, 400));
        }
        return tool_name.to_string();
    }
    if let Some(command) = first_string(input, &["command", "cmd", "script"]) {
        return format!("{tool_name}: {}", truncate(&command, 400));
    }
    if let Some(path) = first_string(input, &["file_path", "path", "filename", "fileName"]) {
        return format!("{tool_name}: {}", truncate(&path, 400));
    }
    let serialized = json_text(input);
    if serialized.chars().count() <= 400 {
        format!("{tool_name}: {serialized}")
    } else {
        format!("{tool_name}: {}...", truncate(&serialized, 397))
    }
}

/// The finished body of a root tool call. `structured` is the user frame's `tool_use_result`.
pub fn tool_body(
    tool_name: &str,
    input: &Value,
    structured: Option<&Value>,
    is_error: bool,
) -> TurnItemBody {
    match classify_tool(tool_name).0 {
        ToolItemType::CommandExecution => TurnItemBody::CommandExecution {
            input: command_input(tool_name, input),
            command_actions: None,
            output: None,
            output_omitted: None,
            output_indicates_failure: is_error.then_some(true),
            exit_code: None,
        },
        ToolItemType::FileChange => {
            let name = file_name(tool_name, input);
            let diff_path = first_string(
                input,
                &["file_path", "notebook_path", "path", "filename", "fileName"],
            )
            .or_else(|| structured.and_then(|s| first_string(s, &["filePath", "file_path"])))
            .unwrap_or_else(|| name.clone());
            let normalized = normalize_tool_name(tool_name);
            let (patch, patch_omitted, (additions, deletions)) =
                file_change_patch_and_counts(&normalized, &diff_path, input, structured, is_error);
            let operation = match structured
                .and_then(|s| s.get("type"))
                .and_then(Value::as_str)
            {
                Some("create") => "create",
                _ => "update",
            };
            TurnItemBody::FileChange {
                file_name: name.clone(),
                additions,
                deletions,
                diff_str: None,
                patch,
                patch_omitted,
                changes: Some(vec![FileChangeDetail {
                    operation: operation.to_string(),
                    path: name,
                    old_path: None,
                    file_type: None,
                    mime_type: None,
                }]),
            }
        }
        ToolItemType::WebSearch => {
            let pattern = first_string(input, &["query", "url", "pattern"]).or_else(|| {
                structured
                    .and_then(|s| s.get("query"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
            TurnItemBody::WebSearch {
                patterns: Some(pattern.into_iter().collect()),
                results: Some(structured.map(web_search_results).unwrap_or_default()),
            }
        }
        ToolItemType::DynamicTool => TurnItemBody::DynamicTool {
            tool_name: Some(tool_name.to_string()),
            // A goat_call to GOAT's own server keeps only the target it names (its args are
            // never kept), as the Codex driver does. Universal Code Mode (`goat_run`) strips raw
            // JS `code` while keeping safe structural fields (`path`, `title`, `lineageId`, `reset`).
            input: if goat2_contracts::is_code_run_tool_call(Some(tool_name), input) {
                goat2_contracts::sanitize_code_run_input(input)
            } else if tool_name == GOAT_CALL_TOOL {
                goat_call_target(input)
            } else {
                input.clone()
            },
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        },
    }
}

/// Prefix of every tool exposed by GOAT's built-in MCP server (`goat`) in Claude Code.
pub const GOAT_MCP_TOOL_PREFIX: &str = "mcp__goat__";

/// The goat_call tool of the GOAT MCP server the driver registers as `goat`.
pub const GOAT_CALL_TOOL: &str = "mcp__goat__goat_call";
/// The goat_run tool (Universal Code Mode) of the GOAT MCP server the driver registers as `goat`.
pub const GOAT_RUN_TOOL: &str = "mcp__goat__goat_run";

/// Complete sorted set of read-only GOAT MCP targets (every `effect: "read"` entry from GOAT 2's
/// `registry.json` and `catalog/*.json` — its `path`, `name`, `goat_<path>`, and `aliases` — plus
/// GOAT 1's `GOAT_CALL_READ_TARGETS` read-only names).
///
/// Must stay strictly sorted for `binary_search`. Never include `goat_call`, `surface.call`,
/// `goat_screen_run`, `screen.run`, or any write/destructive tool.
/// Generated by `scripts/mcp-catalog-codegen.ts` (the same set as Pi's `GOAT_CALL_READ_TARGETS`);
/// GOAT 1's names come from `crates/goat2-host-mcp-catalog/codegen/v1-legacy-spellings.json`.
pub const GOAT_READ_ONLY_TARGETS: &[&str] = &[
    // @generated begin claude-read-targets: generated from the MCP catalog; edit the catalog JSON, then run node scripts/mcp-catalog-codegen.ts --write
    "acp_session.list",
    "appearance.theme_read",
    "artifact.list",
    "artifact.read",
    "attachment.pending_list",
    "bot.list",
    "bot.list_waits",
    "bot.notes_read",
    "bot.proposals",
    "bot.read",
    "browser_claim.list",
    "browser_site_note.read",
    "channel.bot_home_read",
    "channel.bot_list",
    "channel.input_read",
    "channel.list",
    "channel.status",
    "channel.task_export",
    "channel.task_list",
    "channel.task_read",
    "channel_bot_home",
    "channel_input_get",
    "channel_task_export",
    "channel_task_get",
    "channel_task_list",
    "cloud_agent.holders",
    "cloud_agent.run_list",
    "cloud_machine.list",
    "connection.list",
    "decision.get",
    "decision.list",
    "decision.read",
    "device.list",
    "device.screenshot",
    "device_list",
    "device_screenshot",
    "discord.channels_list",
    "discord.history",
    "discord.members_list",
    "discord.thread_read",
    "discord.user_lookup",
    "docs.read",
    "docs.search",
    "environment.read",
    "environment.settings_read",
    "environment.settings_schema",
    "environment.usage",
    "fallback_chain.get",
    "goal.get",
    "goal.list",
    "goat_acp_session_list",
    "goat_appearance_theme_read",
    "goat_artifact_list",
    "goat_artifact_read",
    "goat_attachment_pending_list",
    "goat_bot_list",
    "goat_bot_list_waits",
    "goat_bot_notes_read",
    "goat_bot_proposals",
    "goat_bot_read",
    "goat_browser_claim_list",
    "goat_browser_site_note_read",
    "goat_channel_bot_home_read",
    "goat_channel_bot_list",
    "goat_channel_input_read",
    "goat_channel_list",
    "goat_channel_status",
    "goat_channel_task_export",
    "goat_channel_task_list",
    "goat_channel_task_read",
    "goat_cloud_agent_holders",
    "goat_cloud_agent_run_list",
    "goat_cloud_holders",
    "goat_cloud_machine_list",
    "goat_cloud_run_list",
    "goat_connection_list",
    "goat_decision_get",
    "goat_decision_list",
    "goat_decision_read",
    "goat_describe",
    "goat_device_list",
    "goat_device_screenshot",
    "goat_discord_channels_list",
    "goat_discord_history",
    "goat_discord_members_list",
    "goat_discord_thread_read",
    "goat_discord_user_lookup",
    "goat_docs_read",
    "goat_docs_search",
    "goat_environment_read",
    "goat_environment_settings_read",
    "goat_environment_settings_schema",
    "goat_environment_usage",
    "goat_fallback_chain_get",
    "goat_goal_get",
    "goat_goal_list",
    "goat_host_diagnostics",
    "goat_host_link_list",
    "goat_host_process_history",
    "goat_host_resource_history",
    "goat_host_status",
    "goat_html_list",
    "goat_html_preview",
    "goat_hub_child_status",
    "goat_hub_device_routes",
    "goat_hub_device_verify",
    "goat_hub_machine_list",
    "goat_machine_decommission_status",
    "goat_machine_placement",
    "goat_machine_status",
    "goat_mailbox_read",
    "goat_mailbox_wait",
    "goat_mcp_server_list",
    "goat_mcp_server_status",
    "goat_memory_binding_read",
    "goat_memory_history",
    "goat_memory_hub_diagnostics",
    "goat_memory_list",
    "goat_memory_read",
    "goat_memory_recall",
    "goat_memory_search",
    "goat_memory_settings_read",
    "goat_memory_source",
    "goat_memory_source_read",
    "goat_memory_status",
    "goat_memory_suggestions",
    "goat_memory_sync_status",
    "goat_message_show",
    "goat_note_list",
    "goat_note_read",
    "goat_operation_read",
    "goat_operation_wait",
    "goat_origin_report_receipt",
    "goat_pending_request_list",
    "goat_pending_request_read",
    "goat_permission_profile_get",
    "goat_permission_profile_read",
    "goat_preview_fetch",
    "goat_preview_list",
    "goat_preview_logs",
    "goat_preview_read",
    "goat_preview_sign_in_state",
    "goat_preview_snapshot",
    "goat_preview_status",
    "goat_preview_wait",
    "goat_process_list",
    "goat_process_read",
    "goat_project_list",
    "goat_project_read",
    "goat_project_secrets_check",
    "goat_provider_addable_list",
    "goat_provider_diagnose",
    "goat_provider_host_matrix",
    "goat_provider_list",
    "goat_provider_login_status",
    "goat_provider_session_receipt",
    "goat_provider_sync_read",
    "goat_provider_sync_status",
    "goat_pull_request_activity",
    "goat_pull_request_checks",
    "goat_pull_request_file",
    "goat_pull_request_filter_options",
    "goat_pull_request_guide_read",
    "goat_pull_request_list",
    "goat_pull_request_read",
    "goat_pull_request_review_thread",
    "goat_pull_request_search",
    "goat_pull_request_stats",
    "goat_queue_list",
    "goat_queue_read",
    "goat_queue_receipt",
    "goat_queued_run_receipt",
    "goat_repo_map",
    "goat_repository_snapshot",
    "goat_review_findings_export",
    "goat_schedule_delivery_list",
    "goat_schedule_list",
    "goat_scheduler_status",
    "goat_secret_list",
    "goat_skill_list",
    "goat_slack_channels_list",
    "goat_slack_history",
    "goat_slack_members_list",
    "goat_slack_search",
    "goat_slack_thread_read",
    "goat_slack_user_lookup",
    "goat_ssh_host_list",
    "goat_ssh_host_status",
    "goat_ssh_reports",
    "goat_storage_usage",
    "goat_surface_describe",
    "goat_task_read",
    "goat_terminal_list",
    "goat_terminal_read",
    "goat_thread_configuration",
    "goat_thread_configuration_read",
    "goat_thread_diff",
    "goat_thread_group_list",
    "goat_thread_group_read",
    "goat_thread_lifecycle_receipt",
    "goat_thread_list",
    "goat_thread_read",
    "goat_thread_replies_inbox",
    "goat_thread_search",
    "goat_thread_status",
    "goat_thread_transfers",
    "goat_thread_turn_diff",
    "goat_thread_wait",
    "goat_thread_watch_list",
    "goat_workspace_list",
    "goat_workspace_read",
    "goat_workspace_search",
    "goat_worktree_diff_file",
    "goat_worktree_diff_preview",
    "goat_worktree_inventory",
    "goat_worktree_list",
    "goat_worktree_status",
    "host.diagnostics",
    "host.process_history",
    "host.resource_history",
    "host.status",
    "host_link.list",
    "html.list",
    "html.preview",
    "html_preview",
    "hub.child_status",
    "hub.device_routes",
    "hub.device_verify",
    "hub.machine_list",
    "list_scheduled_tasks",
    "list_thread_pull_requests",
    "machine.decommission_status",
    "machine.placement",
    "machine.status",
    "mailbox.read",
    "mailbox.wait",
    "mcp_server.list",
    "mcp_server.status",
    "memory.binding_read",
    "memory.history",
    "memory.hub_diagnostics",
    "memory.list",
    "memory.read",
    "memory.read_source",
    "memory.recall",
    "memory.search",
    "memory.settings_get",
    "memory.settings_read",
    "memory.source",
    "memory.source_read",
    "memory.status",
    "memory.suggestions",
    "memory.sync_status",
    "memory_history",
    "memory_list",
    "memory_read",
    "memory_read_source",
    "memory_recall",
    "memory_search",
    "memory_settings_get",
    "memory_source",
    "memory_status",
    "memory_sync_status",
    "message.show",
    "note.list",
    "note.read",
    "operation.read",
    "operation.wait",
    "orchestrator_capabilities",
    "origin.report_receipt",
    "pending_request.list",
    "pending_request.read",
    "permission_profile.get",
    "permission_profile.read",
    "preview.fetch",
    "preview.list",
    "preview.logs",
    "preview.read",
    "preview.sign_in_state",
    "preview.snapshot",
    "preview.status",
    "preview.wait",
    "preview.wait_for",
    "preview_logs",
    "preview_snapshot",
    "preview_status",
    "preview_wait_for",
    "process.list",
    "process.read",
    "project.list",
    "project.read",
    "project.secrets_check",
    "provider.addable_list",
    "provider.diagnose",
    "provider.host_matrix",
    "provider.list",
    "provider.login_status",
    "provider.sync_read",
    "provider.sync_status",
    "provider_session.receipt",
    "pull_request.activity",
    "pull_request.checks",
    "pull_request.file",
    "pull_request.filter_options",
    "pull_request.list",
    "pull_request.read",
    "pull_request.review_thread",
    "pull_request.search",
    "pull_request.stats",
    "pull_request_guide.read",
    "queue.list",
    "queue.read",
    "queue.receipt",
    "queued_run.receipt",
    "read_pull_request_guide",
    "repo.map",
    "repository.snapshot",
    "review_findings.export",
    "schedule.delivery_list",
    "schedule.list",
    "scheduler.status",
    "secret.list",
    "skill.list",
    "slack.channels_list",
    "slack.history",
    "slack.members_list",
    "slack.search",
    "slack.thread_read",
    "slack.user_lookup",
    "ssh.host_list",
    "ssh.host_status",
    "ssh.reports",
    "storage.usage",
    "surface.describe",
    "task.read",
    "terminal.list",
    "terminal.read",
    "thread.configuration",
    "thread.configuration_read",
    "thread.diff",
    "thread.lifecycle_receipt",
    "thread.list",
    "thread.read",
    "thread.replies_inbox",
    "thread.search",
    "thread.status",
    "thread.transfers",
    "thread.turn_diff",
    "thread.wait",
    "thread.watch_list",
    "thread_group.list",
    "thread_group.read",
    "workspace.list",
    "workspace.read",
    "workspace.search",
    "worktree.diff_file",
    "worktree.diff_preview",
    "worktree.inventory",
    "worktree.list",
    "worktree.status",
    // @generated end claude-read-targets
];

/// Returns `true` iff `target` is a known strictly read-only GOAT MCP path/name/alias.
pub fn is_read_only_goat_target(target: &str) -> bool {
    GOAT_READ_ONLY_TARGETS.binary_search(&target).is_ok()
}

/// Returns `true` iff `tool_name` with `input` is an unambiguous strictly read-only GOAT MCP call
/// that may be auto-approved in non-bypass permission modes.
///
/// Fails closed (`false`) for write/destructive paths, `goat_screen_run`, unknown tools, missing
/// targets, or conflicting/ambiguous `goat_call` target/argument spellings.
pub fn is_read_only_goat_mcp_call(tool_name: &str, input: &Value) -> bool {
    let Some(mcp_tool) = tool_name.strip_prefix(GOAT_MCP_TOOL_PREFIX) else {
        return false;
    };
    if mcp_tool == "goat_call" {
        let target = goat_call_target(input);
        let Some(path) = target.get("path").and_then(Value::as_str) else {
            return false;
        };
        return is_read_only_goat_target(path);
    }
    is_read_only_goat_target(mcp_tool)
}

/// Returns `true` iff `tool_name` with `input` is an unambiguous GOAT Universal Code Mode runner
/// invocation (`mcp__goat__goat_run`, `mcp__goat__goat_code_run`, or `mcp__goat__goat_call`
/// targeting `code.run` / `goat_run` / `goat_code_run`).
///
/// Owner policy: the outer `goat_run` runner is sandboxed and every sensitive `goat_call` inside
/// the script enforces approval individually on the host, so `goat_run` is auto-allowed across
/// all runtime modes.
pub fn is_goat_run_mcp_call(tool_name: &str, input: &Value) -> bool {
    let Some(mcp_tool) = tool_name.strip_prefix(GOAT_MCP_TOOL_PREFIX) else {
        return false;
    };
    if matches!(mcp_tool, "goat_run" | "goat_code_run" | "code.run") {
        return true;
    }
    if mcp_tool == "goat_call" {
        let target = goat_call_target(input);
        return matches!(
            target.get("path").and_then(Value::as_str),
            Some("code.run" | "goat_run" | "goat_code_run")
        );
    }
    false
}

/// Resolve the target without retaining the call's arguments.
pub fn goat_call_target(arguments: &Value) -> Value {
    goat2_contracts::goat_call_target(arguments)
}

/// Extract Claude `2.1.346+` `notText` reason from a structured `tool_use_result` (top-level
/// `notText` / `not_text` or nested `file.notText` / `file.not_text`). Accepts non-empty strings,
/// `true` (normalized to `"non-text file"`), or structured objects carrying `reason` / `message` /
/// `kind` / `mimeType` / `mime_type`.
pub fn read_not_text_reason(structured: Option<&Value>) -> Option<String> {
    let extract = |val: &Value| -> Option<String> {
        match val {
            Value::String(s) => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            Value::Bool(true) => Some("non-text file".to_owned()),
            Value::Object(map) => {
                for key in ["reason", "message", "kind", "mimeType", "mime_type"] {
                    if let Some(s) = map
                        .get(key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        return Some(s.to_owned());
                    }
                }
                (!map.is_empty()).then(|| "non-text file".to_owned())
            }
            _ => None,
        }
    };
    let root = structured?.as_object()?;
    for key in ["notText", "not_text"] {
        if let Some(val) = root.get(key)
            && let Some(reason) = extract(val)
        {
            return Some(reason);
        }
    }
    if let Some(file) = root.get("file").and_then(Value::as_object) {
        for key in ["notText", "not_text"] {
            if let Some(val) = file.get(key)
                && let Some(reason) = extract(val)
            {
                return Some(reason);
            }
        }
    }
    None
}

/// The output v1 stored for a finished Claude tool call (`claudeNativeToolOutputValue`,
/// ClaudeToolFrames.ts:302-312, 660-683): the user frame's structured `tool_use_result` when the
/// frame carries this one result, else the result block's content.
pub fn stored_output<'a>(
    content: Option<&'a Value>,
    structured: Option<&'a Value>,
) -> Option<&'a Value> {
    structured.filter(|s| !s.is_null()).or(content)
}

/// The images a finished tool's result block shows the model that its stored output does not
/// carry (lane ENG-MEDIA), as the Codex image block (goat2-engine-api `tool_media`): Claude Code's
/// `Read` of an image keeps the bytes as `{"type": "image", "file": {"base64", ...}}` in
/// `tool_use_result`, which no client reads, and an MCP tool with `structuredContent` keeps that
/// object while its image sits in the result block (GOAT 1 `mcpToolResultWithRawImages`,
/// packages/shared/src/toolOutput.ts:442-451). None when the stored output already holds one.
pub fn result_block_images(content: Option<&Value>, stored: Option<&Value>) -> Vec<Value> {
    use goat2_engine_api::tool_media;
    if stored.is_some_and(tool_media::has_inline_images) {
        return Vec::new();
    }
    let Some(Value::Array(blocks)) = content else {
        return Vec::new();
    };
    let max_chars = (tool_media::MAX_TOTAL_BYTES as usize).div_ceil(3) * 4;
    let mut chars = 0usize;
    let mut images = Vec::new();
    for block in blocks {
        let Some(image) = tool_media::inline_image_block(block) else {
            continue;
        };
        let len = image["data"].as_str().map_or(0, str::len);
        if images.len() >= tool_media::MAX_IMAGES || chars.saturating_add(len) > max_chars {
            break;
        }
        chars += len;
        images.push(image);
    }
    images
}

/// `value` without the image bytes Claude Code's `Read` keeps in `tool_use_result`
/// (`{"type": "image", "file": {"base64", "type", "originalSize", "dimensions"}}`): the bytes
/// travel as an image block instead ([result_block_images]); the rest stays.
pub fn without_read_image_bytes(mut value: Value) -> Value {
    if value.get("type").and_then(Value::as_str) == Some("image")
        && let Some(Value::Object(file)) = value.get_mut("file")
    {
        file.remove("base64");
    }
    value
}

/// v1 `claudeCommandOutputText` (ClaudeToolFrames.ts:366-384): a command's final output text.
/// A structured result's `stdout` then `stderr` (each kept only when it has non-blank text, with a
/// newline between them when stdout lacks one); when both are blank, the result block's text; any
/// other output as v1 `claudeNativeToolOutputText` (a string as is, anything else as JSON). None
/// when that is empty.
pub fn command_output_text(content: Option<&Value>, structured: Option<&Value>) -> Option<String> {
    let value = stored_output(content, structured)?;
    if let Value::Object(map) = value {
        let stdout = map.get("stdout").and_then(Value::as_str);
        let stderr = map.get("stderr").and_then(Value::as_str);
        if stdout.is_some() || stderr.is_some() {
            let out = stdout.filter(|s| !s.trim().is_empty()).unwrap_or("");
            let err = stderr.filter(|s| !s.trim().is_empty()).unwrap_or("");
            let text = if !out.is_empty() && !err.is_empty() && !out.ends_with('\n') {
                format!("{out}\n{err}")
            } else {
                format!("{out}{err}")
            };
            if !text.is_empty() {
                return Some(text);
            }
            let fallback = content.map(tool_result_text).unwrap_or_default();
            return (structured.is_some_and(|s| !s.is_null()) && !fallback.is_empty())
                .then_some(fallback);
        }
    }
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod output_tests {
    use super::*;

    #[test]
    fn command_output_joins_stdout_and_stderr_like_v1() {
        let content = json!("ignored");
        let joined = json!({"stdout": "out", "stderr": "err"});
        assert_eq!(
            command_output_text(Some(&content), Some(&joined)).as_deref(),
            Some("out\nerr")
        );
        let newline = json!({"stdout": "out\n", "stderr": "err"});
        assert_eq!(
            command_output_text(Some(&content), Some(&newline)).as_deref(),
            Some("out\nerr")
        );
        let blank_err = json!({"stdout": "out", "stderr": "  "});
        assert_eq!(
            command_output_text(Some(&content), Some(&blank_err)).as_deref(),
            Some("out")
        );
        // No structured result: the block's content, a string as is, anything else as JSON.
        assert_eq!(
            command_output_text(Some(&json!("plain")), None).as_deref(),
            Some("plain")
        );
        let blocks = json!([{"type": "text", "text": "a"}]);
        assert_eq!(
            command_output_text(Some(&blocks), None),
            Some(blocks.to_string())
        );
        assert_eq!(command_output_text(Some(&json!("")), None), None);
        assert_eq!(command_output_text(None, None), None);
    }
}

/// v1 `webSearchResultsFromClaudeOutput`.
fn web_search_results(output: &Value) -> Vec<WebSearchResult> {
    let Some(results) = output.get("results").and_then(Value::as_array) else {
        return Vec::new();
    };
    results
        .iter()
        .filter_map(|result| result.get("content").and_then(Value::as_array))
        .flatten()
        .map(|content| WebSearchResult {
            title: content
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
            url: content
                .get("url")
                .and_then(Value::as_str)
                .map(str::to_owned),
            snippet: None,
        })
        .collect()
}

/// Text of a `tool_result` content (string, or text parts joined by newlines).
pub fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// v1 `claudeSubagentResultText`: the report without Claude's notes for the parent model.
pub fn subagent_result_text(raw: &str) -> String {
    let mut text = raw.to_string();
    // <tools-used-before-summary>…</tools-used-before-summary> at the start.
    let trimmed = text.trim_start();
    if let Some(rest) = trimmed.strip_prefix("<tools-used-before-summary>")
        && let Some(end) = rest.find("</tools-used-before-summary>")
        && !rest[..end].contains('<')
    {
        text = rest[end + "</tools-used-before-summary>".len()..]
            .trim_start()
            .to_string();
    }
    // Trailing <usage>…</usage>.
    let trimmed_end = text.trim_end();
    if trimmed_end.ends_with("</usage>")
        && let Some(start) = trimmed_end.rfind("<usage>")
        && (start == 0 || trimmed_end[..start].ends_with('\n'))
    {
        text = trimmed_end[..start].trim_end_matches('\n').to_string();
    }
    // Trailing "agentId: <id> (use SendMessage with to: '<id>' …)".
    if let Some(start) = text.rfind("agentId: ") {
        let tail = &text[start..];
        if (start == 0 || text[..start].ends_with('\n'))
            && tail.contains("(use SendMessage with to: '")
            && !tail.trim_end().contains('\n')
        {
            text = text[..start].trim_end_matches('\n').to_string();
        }
    }
    const HAND_BACK: &str =
        "[Subagent hand-back] The text below is the final report of a subagent ";
    if text.starts_with(HAND_BACK)
        && let Some(line_end) = text.find('\n')
        && text[..line_end].ends_with("The report follows:")
    {
        let report = &text[line_end + 1..];
        return report
            .lines()
            .map(|line| line.strip_prefix("  ").unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
    }
    text
}

/// v1 `isClaudeSubagentAsyncLaunchAck`.
pub fn is_async_launch_ack(structured: Option<&Value>, text: &str) -> bool {
    if let Some(value) = structured
        && (value.get("isAsync").and_then(Value::as_bool) == Some(true)
            || value.get("status").and_then(Value::as_str) == Some("async_launched"))
    {
        return true;
    }
    text.trim_start()
        .starts_with("Async agent launched successfully.")
        || subagent_result_text(text).starts_with("Async agent launched successfully.")
}

#[cfg(test)]
mod nested_target_tests {
    use super::*;

    #[test]
    fn nested_routes_preserve_target_or_fail_closed() {
        for (arguments, expected, screen) in [
            (
                json!({"name":"surface.call", "input":{"tool":"html.render"}}),
                json!({"path":"html.render"}),
                false,
            ),
            (
                json!({"tool":"goat_call", "arguments":{"resource":"screen", "verb":"run", "args":{"code":"private"}}}),
                json!({"path":"screen.run"}),
                true,
            ),
            (json!({"path":"surface.call", "args":{}}), Value::Null, true),
            (
                json!({"path":"surface.call", "args":{"path":"html.render", "name":"screen.run"}}),
                Value::Null,
                true,
            ),
            (
                json!({"path":"surface.call", "args":{"path":"html.render"}, "input":{"path":"screen.run"}}),
                Value::Null,
                true,
            ),
        ] {
            let TurnItemBody::DynamicTool {
                tool_name, input, ..
            } = tool_body(GOAT_CALL_TOOL, &arguments, None, false)
            else {
                panic!("expected dynamic tool")
            };
            assert_eq!(input, expected);
            assert_eq!(
                goat2_contracts::is_screen_tool_call(tool_name.as_deref(), &input),
                screen
            );
            // Every fail-closed row is redacted; an unresolved route is named as a goat_call.
            let expected_title =
                if goat2_contracts::is_unresolved_goat_call(tool_name.as_deref(), &input) {
                    goat2_contracts::UNRESOLVED_GOAT_CALL_TITLE
                } else {
                    "Screen tool"
                };
            let mut item: goat2_contracts::TurnItem = serde_json::from_value(json!({
                "id":"item", "threadId":"thread", "ordinal":1, "status":"running",
                "title":"provider title", "updatedAt":"2026-11-30T00:00:00Z",
                "type":"dynamic_tool", "toolName":tool_name, "input":input
            }))
            .unwrap();
            item.redact_screen_tool();
            assert_eq!(item.title.as_deref() == Some(expected_title), screen);
        }
    }
}

#[cfg(test)]
mod file_change_patch_tests;

#[cfg(test)]
mod goat_mcp_read_only_tests;
