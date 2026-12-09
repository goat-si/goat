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
    "goat_project_list",
    "goat_project_read",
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
    "goat_repository_snapshot",
    "goat_review_findings_export",
    "goat_schedule_delivery_list",
    "goat_schedule_list",
    "goat_scheduler_status",
    "goat_secret_list",
    "goat_skill_list",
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
    "project.list",
    "project.read",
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
    "repository.snapshot",
    "review_findings.export",
    "schedule.delivery_list",
    "schedule.list",
    "scheduler.status",
    "secret.list",
    "skill.list",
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

/// Maximum UTF-8 byte length of a unified `patch` carried inline on a `FileChange` item.
pub const FILE_CHANGE_PATCH_MAX_BYTES: usize = 64 * 1024;

/// Most line pairs [line_counts] compares after the common start and end are set aside.
const LINE_DIFF_MAX_CELLS: usize = 4_000_000;

/// Maximum DP table size for computing an ordered LCS edit script in unified diff hunks.
/// Larger changed middles fall back to a single replacement hunk so huge files never stall CPU.
const UNIFIED_DIFF_LCS_MAX_CELLS: usize = 1_000_000;

/// Number of unchanged context lines kept around each change in unified diff hunks.
const UNIFIED_DIFF_CONTEXT_LINES: usize = 3;

type LineCounts = (Option<u32>, Option<u32>);

enum SynthesizedPatch {
    None,
    Patch(String),
    TooLarge,
}

fn raw_input_str<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let map = input.as_object()?;
    for key in keys {
        if let Some(s) = map.get(*key).and_then(Value::as_str) {
            return Some(s);
        }
    }
    None
}

/// Lines added and removed by an ordered line diff (a longest common subsequence), or None when
/// the changed middle is too large to compare.
fn line_counts(old: &str, new: &str) -> Option<(u32, u32)> {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - suffix], &new[..new.len() - suffix]);
    if old.len().saturating_mul(new.len()) > LINE_DIFF_MAX_CELLS {
        return None;
    }
    let mut row = vec![0u32; new.len() + 1];
    for a in old {
        let mut diagonal = 0;
        for (j, b) in new.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if a == b {
                diagonal + 1
            } else {
                above.max(row[j])
            };
            diagonal = above;
        }
    }
    let common = row[new.len()] as usize;
    Some(((new.len() - common) as u32, (old.len() - common) as u32))
}

fn quote_diff_path(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len());
    let mut needs = false;
    for c in path.chars() {
        let code = c as u32;
        let escaped = match c {
            '"' | '\\' => format!("\\{c}"),
            '\t' => "\\t".into(),
            '\n' => "\\n".into(),
            '\r' => "\\r".into(),
            _ if code < 0x20 || code == 0x7f => format!("\\{code:03o}"),
            _ => c.to_string(),
        };
        needs |= escaped.len() != c.len_utf8() || !escaped.starts_with(c);
        quoted.push_str(&escaped);
    }
    if needs {
        format!("\"{quoted}\"")
    } else {
        path.to_owned()
    }
}

fn diff_header_path(prefix: &str, path: &str) -> String {
    let normalized = path.trim_start_matches('/');
    let normalized = if normalized.is_empty() {
        "file"
    } else {
        normalized
    };
    quote_diff_path(&format!("{prefix}{normalized}"))
}

/// Split `text` into `(line, has_trailing_newline)` pairs, preserving whether the final line
/// ended with `\n`.
fn split_diff_lines(text: &str) -> Vec<(&str, bool)> {
    if text.is_empty() {
        return Vec::new();
    }
    let trailing_nl = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut lines: Vec<(&str, bool)> = body.split('\n').map(|line| (line, true)).collect();
    if !trailing_nl && let Some(last) = lines.last_mut() {
        last.1 = false;
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Equal(&'a str, bool),
    Delete(&'a str, bool),
    Insert(&'a str, bool),
}

/// Build unified diff hunks (`@@ -<old> +<new> @@\n...`) between `old` and `new`, applying a
/// 1-based `old_start_offset` / `new_start_offset` for snippet edits (`1, 1` for full-file diffs).
fn build_unified_hunks(
    old: &str,
    new: &str,
    old_start_offset: usize,
    new_start_offset: usize,
) -> Option<String> {
    if old == new {
        return None;
    }
    let old_lines = split_diff_lines(old);
    let new_lines = split_diff_lines(new);
    let prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let rem_old = &old_lines[prefix..];
    let rem_new = &new_lines[prefix..];
    let suffix = rem_old
        .iter()
        .rev()
        .zip(rem_new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mid_old = &rem_old[..rem_old.len() - suffix];
    let mid_new = &rem_new[..rem_new.len() - suffix];
    if mid_old.is_empty() && mid_new.is_empty() {
        return None;
    }

    let mut ops: Vec<DiffOp<'_>> =
        Vec::with_capacity(old_lines.len().saturating_add(new_lines.len()));
    for &(line, has_nl) in &old_lines[..prefix] {
        ops.push(DiffOp::Equal(line, has_nl));
    }

    if mid_old.len().saturating_mul(mid_new.len()) <= UNIFIED_DIFF_LCS_MAX_CELLS {
        let m = mid_old.len();
        let n = mid_new.len();
        let cols = n + 1;
        let mut dp = vec![0u32; (m + 1) * cols];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * cols + j] = if mid_old[i] == mid_new[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if mid_old[i] == mid_new[j] {
                ops.push(DiffOp::Equal(mid_old[i].0, mid_old[i].1));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(mid_old[i].0, mid_old[i].1));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(mid_new[j].0, mid_new[j].1));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(mid_old[i].0, mid_old[i].1));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(mid_new[j].0, mid_new[j].1));
            j += 1;
        }
    } else {
        for &(line, has_nl) in mid_old {
            ops.push(DiffOp::Delete(line, has_nl));
        }
        for &(line, has_nl) in mid_new {
            ops.push(DiffOp::Insert(line, has_nl));
        }
    }

    for &(line, has_nl) in &old_lines[old_lines.len() - suffix..] {
        ops.push(DiffOp::Equal(line, has_nl));
    }

    let mut old_pos = Vec::with_capacity(ops.len() + 1);
    let mut new_pos = Vec::with_capacity(ops.len() + 1);
    let (mut oi, mut ni) = (0usize, 0usize);
    for op in &ops {
        old_pos.push(oi);
        new_pos.push(ni);
        match op {
            DiffOp::Equal(_, _) => {
                oi += 1;
                ni += 1;
            }
            DiffOp::Delete(_, _) => oi += 1,
            DiffOp::Insert(_, _) => ni += 1,
        }
    }
    old_pos.push(oi);
    new_pos.push(ni);

    let mut hunk_ranges: Vec<(usize, usize)> = Vec::new();
    let mut k = 0usize;
    while k < ops.len() {
        if matches!(ops[k], DiffOp::Equal(_, _)) {
            k += 1;
            continue;
        }
        let change_start = k;
        while k < ops.len() && !matches!(ops[k], DiffOp::Equal(_, _)) {
            k += 1;
        }
        let change_end = k;
        let hunk_start = change_start.saturating_sub(UNIFIED_DIFF_CONTEXT_LINES);
        let hunk_end = (change_end + UNIFIED_DIFF_CONTEXT_LINES).min(ops.len());
        if let Some(last) = hunk_ranges.last_mut()
            && hunk_start <= last.1
        {
            last.1 = hunk_end;
        } else {
            hunk_ranges.push((hunk_start, hunk_end));
        }
    }
    if hunk_ranges.is_empty() {
        return None;
    }

    let old_base = old_start_offset.max(1);
    let new_base = new_start_offset.max(1);
    let mut out_lines: Vec<String> = Vec::new();
    for (hunk_start, hunk_end) in hunk_ranges {
        let old_count = old_pos[hunk_end] - old_pos[hunk_start];
        let new_count = new_pos[hunk_end] - new_pos[hunk_start];
        let old_start = if old_count == 0 {
            old_pos[hunk_start] + old_base - 1
        } else {
            old_pos[hunk_start] + old_base
        };
        let new_start = if new_count == 0 {
            new_pos[hunk_start] + new_base - 1
        } else {
            new_pos[hunk_start] + new_base
        };
        out_lines.push(format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        ));
        for &op in &ops[hunk_start..hunk_end] {
            match op {
                DiffOp::Equal(line, has_nl) => {
                    out_lines.push(format!(" {line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
                DiffOp::Delete(line, has_nl) => {
                    out_lines.push(format!("-{line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
                DiffOp::Insert(line, has_nl) => {
                    out_lines.push(format!("+{line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
            }
        }
    }
    Some(out_lines.join("\n"))
}

/// Build a single git-style unified diff section (`diff --git a/<p> b/<p>\n...`).
fn build_unified_diff_section(
    path: &str,
    operation: &str,
    old: Option<&str>,
    new: &str,
    start_line_offset: usize,
) -> Option<String> {
    let a_path = diff_header_path("a/", path);
    let b_path = diff_header_path("b/", path);
    if operation == "add" || old.is_none() {
        let new_lines = split_diff_lines(new);
        let mut lines = vec![
            format!("diff --git {a_path} {b_path}"),
            "new file mode 100644".to_owned(),
            "--- /dev/null".to_owned(),
            format!("+++ {b_path}"),
        ];
        if !new_lines.is_empty() {
            lines.push(format!("@@ -0,0 +1,{} @@", new_lines.len()));
            for (line, has_nl) in new_lines {
                lines.push(format!("+{line}"));
                if !has_nl {
                    lines.push("\\ No newline at end of file".to_owned());
                }
            }
        }
        return Some(lines.join("\n"));
    }
    let old_text = old.unwrap_or("");
    if operation == "delete" && new.is_empty() {
        let old_lines = split_diff_lines(old_text);
        let mut lines = vec![
            format!("diff --git {a_path} {b_path}"),
            "deleted file mode 100644".to_owned(),
            format!("--- {a_path}"),
            "+++ /dev/null".to_owned(),
        ];
        if !old_lines.is_empty() {
            lines.push(format!("@@ -1,{} +0,0 @@", old_lines.len()));
            for (line, has_nl) in old_lines {
                lines.push(format!("-{line}"));
                if !has_nl {
                    lines.push("\\ No newline at end of file".to_owned());
                }
            }
        }
        return Some(lines.join("\n"));
    }
    let hunks = build_unified_hunks(old_text, new, start_line_offset, start_line_offset)?;
    Some(format!(
        "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{hunks}"
    ))
}

/// Redacts a unified diff patch through `redact`.
///
/// Within each hunk:
/// 1. Each body line has its 1-byte `+`/`-`/` ` prefix stripped before redaction so rules whose
///    boundary excludes `-` (such as `sk-...` and `eyJ...`) still catch column-0 deleted secrets.
/// 2. The hunk's reconstructed old-side view (` ` + `-` lines) and new-side view (` ` + `+` lines)
///    are each passed through `redact` so multi-line patterns (such as `"api_key":\n"secret"` across
///    context and added/deleted lines, or across consecutive `+`/`-` lines) are redacted too.
/// 3. Header lines and the final assembled patch also pass through `redact`.
pub(crate) fn scrub_unified_patch_with(
    patch: &str,
    mut redact: impl FnMut(&str) -> String,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut hunk_body_indices: Vec<usize> = Vec::new();

    let scrub_hunk_sides =
        |lines: &mut [String], indices: &mut Vec<usize>, redact: &mut dyn FnMut(&str) -> String| {
            if indices.is_empty() {
                return;
            }
            for include_prefix in [b'-', b'+'] {
                let side: Vec<(usize, u8)> = indices
                    .iter()
                    .copied()
                    .filter_map(|idx| {
                        let first = lines[idx].as_bytes().first().copied()?;
                        (first == b' ' || first == include_prefix).then_some((idx, first))
                    })
                    .collect();
                if side.len() < 2 {
                    continue;
                }
                let view = side
                    .iter()
                    .map(|&(idx, _)| &lines[idx][1..])
                    .collect::<Vec<_>>()
                    .join("\n");
                let scrubbed = redact(&view);
                if scrubbed == view {
                    continue;
                }
                let scrubbed_lines: Vec<&str> = scrubbed.split('\n').collect();
                if scrubbed_lines.len() == side.len() {
                    for (&(idx, prefix), new_body) in side.iter().zip(scrubbed_lines) {
                        if &lines[idx][1..] != new_body {
                            let mut rebuilt = String::with_capacity(1 + new_body.len());
                            rebuilt.push(prefix as char);
                            rebuilt.push_str(new_body);
                            lines[idx] = rebuilt;
                        }
                    }
                }
            }
            indices.clear();
        };

    for line in patch.split('\n') {
        let is_header = line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("diff --git ")
            || line.starts_with("@@ ");
        if !is_header
            && let Some(first) = line.as_bytes().first().copied()
            && matches!(first, b'+' | b'-' | b' ')
        {
            let scrubbed = redact(&line[1..]);
            let mut rebuilt = String::with_capacity(1 + scrubbed.len());
            rebuilt.push(first as char);
            rebuilt.push_str(&scrubbed);
            hunk_body_indices.push(lines.len());
            lines.push(rebuilt);
        } else {
            if is_header {
                scrub_hunk_sides(&mut lines, &mut hunk_body_indices, &mut redact);
            }
            lines.push(redact(line));
        }
    }
    scrub_hunk_sides(&mut lines, &mut hunk_body_indices, &mut redact);
    redact(&lines.join("\n"))
}

fn scrub_unified_patch(patch: &str) -> String {
    scrub_unified_patch_with(patch, goat2_secret_redaction::redact_text)
}

/// Scrub a `FileChange` body's inline `patch` through `redact` (for example the session's
/// `ToolRedaction` carrying MCP bearer and instance-specific needles) and re-check
/// [FILE_CHANGE_PATCH_MAX_BYTES].
pub(crate) fn scrub_file_change_patch(body: &mut TurnItemBody, redact: impl FnMut(&str) -> String) {
    if let TurnItemBody::FileChange {
        patch,
        patch_omitted,
        ..
    } = body
        && let Some(text) = patch.take()
    {
        let scrubbed = scrub_unified_patch_with(&text, redact);
        if scrubbed.len() <= FILE_CHANGE_PATCH_MAX_BYTES {
            *patch = Some(scrubbed);
        } else {
            *patch_omitted = Some(true);
        }
    }
}

fn format_structured_patch(path: &str, hunks: &[Value], is_create: bool) -> SynthesizedPatch {
    use std::fmt::Write as _;

    if hunks.is_empty() {
        return SynthesizedPatch::None;
    }
    let a_path = diff_header_path("a/", path);
    let b_path = diff_header_path("b/", path);
    let new_file_header = is_create
        && hunks
            .iter()
            .all(|hunk| hunk.get("oldLines").and_then(Value::as_u64) == Some(0));
    let mut out = if new_file_header {
        format!("diff --git {a_path} {b_path}\nnew file mode 100644\n--- /dev/null\n+++ {b_path}")
    } else {
        format!("diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}")
    };
    let mut hunk_count = 0usize;
    let max_raw = FILE_CHANGE_PATCH_MAX_BYTES * 2;
    for hunk in hunks {
        let Some(lines) = hunk.get("lines").and_then(Value::as_array) else {
            continue;
        };
        let body: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
        if body.is_empty() {
            continue;
        }
        let old_lines = hunk
            .get("oldLines")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                body.iter()
                    .filter(|l| !l.starts_with('+') && !l.starts_with('\\'))
                    .count() as u64
            });
        let new_lines = hunk
            .get("newLines")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                body.iter()
                    .filter(|l| !l.starts_with('-') && !l.starts_with('\\'))
                    .count() as u64
            });
        let old_start = hunk
            .get("oldStart")
            .and_then(Value::as_u64)
            .unwrap_or(if old_lines == 0 { 0 } else { 1 });
        let new_start = hunk
            .get("newStart")
            .and_then(Value::as_u64)
            .unwrap_or(if new_lines == 0 { 0 } else { 1 });
        let _ = write!(
            out,
            "\n@@ -{old_start},{old_lines} +{new_start},{new_lines} @@"
        );
        for line in body {
            out.push('\n');
            if line.is_empty() {
                out.push(' ');
            } else {
                out.push_str(line);
            }
            if out.len() > max_raw {
                return SynthesizedPatch::TooLarge;
            }
        }
        hunk_count += 1;
    }
    if hunk_count == 0 {
        SynthesizedPatch::None
    } else {
        SynthesizedPatch::Patch(out)
    }
}

fn synthesize_input_file_change(
    normalized_tool: &str,
    diff_path: &str,
    input: &Value,
) -> (SynthesizedPatch, LineCounts) {
    match normalized_tool {
        "edit" => {
            let old = raw_input_str(input, &["old_string", "oldString"]);
            let new = raw_input_str(input, &["new_string", "newString"]);
            if old.is_none() && new.is_none() {
                return (SynthesizedPatch::None, (None, None));
            }
            let old_text = old.unwrap_or("");
            let new_text = new.unwrap_or("");
            if old_text == new_text {
                return (SynthesizedPatch::None, (None, None));
            }
            let counts = match line_counts(old_text, new_text) {
                Some((a, d)) => (Some(a), Some(d)),
                None => (None, None),
            };
            let patch = match build_unified_diff_section(
                diff_path,
                "modify",
                Some(old_text),
                new_text,
                1,
            ) {
                Some(section) => SynthesizedPatch::Patch(section),
                None => SynthesizedPatch::None,
            };
            (patch, counts)
        }
        "multiedit" => {
            let Some(edits) = input.get("edits").and_then(Value::as_array) else {
                return (SynthesizedPatch::None, (None, None));
            };
            let mut file_hunks = Vec::new();
            let mut total_add = 0u32;
            let mut total_del = 0u32;
            let mut counted = true;
            let mut any_changed = false;
            let mut approx_bytes = 0usize;
            let mut too_large = false;
            let max_raw = FILE_CHANGE_PATCH_MAX_BYTES * 2;
            for edit in edits {
                let old = raw_input_str(edit, &["old_string", "oldString"]);
                let new = raw_input_str(edit, &["new_string", "newString"]);
                if old.is_none() && new.is_none() {
                    continue;
                }
                let old_text = old.unwrap_or("");
                let new_text = new.unwrap_or("");
                if old_text == new_text {
                    continue;
                }
                any_changed = true;
                match line_counts(old_text, new_text) {
                    Some((a, d)) => {
                        total_add = total_add.saturating_add(a);
                        total_del = total_del.saturating_add(d);
                    }
                    None => counted = false,
                }
                if !too_large && let Some(hunks) = build_unified_hunks(old_text, new_text, 1, 1) {
                    approx_bytes = approx_bytes.saturating_add(hunks.len() + 1);
                    if approx_bytes > max_raw {
                        too_large = true;
                        file_hunks.clear();
                    } else {
                        file_hunks.push(hunks);
                    }
                }
            }
            if !any_changed {
                return (SynthesizedPatch::None, (None, None));
            }
            let counts = if counted {
                (Some(total_add), Some(total_del))
            } else {
                (None, None)
            };
            let patch = if too_large {
                SynthesizedPatch::TooLarge
            } else if file_hunks.is_empty() {
                SynthesizedPatch::None
            } else {
                let a_path = diff_header_path("a/", diff_path);
                let b_path = diff_header_path("b/", diff_path);
                SynthesizedPatch::Patch(format!(
                    "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{}",
                    file_hunks.join("\n")
                ))
            };
            (patch, counts)
        }
        "write" => {
            let Some(content) = raw_input_str(input, &["content"]) else {
                return (SynthesizedPatch::None, (None, None));
            };
            let counts = match line_counts("", content) {
                Some((a, d)) => (Some(a), Some(d)),
                None => (None, None),
            };
            let patch = if content.len() > FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                SynthesizedPatch::TooLarge
            } else {
                match build_unified_diff_section(diff_path, "add", None, content, 1) {
                    Some(section) => SynthesizedPatch::Patch(section),
                    None => SynthesizedPatch::None,
                }
            };
            (patch, counts)
        }
        _ => (SynthesizedPatch::None, (None, None)),
    }
}

fn finalize_patch(raw_patch: SynthesizedPatch) -> (Option<String>, Option<bool>) {
    match raw_patch {
        SynthesizedPatch::None => (None, None),
        SynthesizedPatch::TooLarge => (None, Some(true)),
        SynthesizedPatch::Patch(raw) => {
            if raw.len() > FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                return (None, Some(true));
            }
            let redacted = scrub_unified_patch(&raw);
            if redacted.len() <= FILE_CHANGE_PATCH_MAX_BYTES {
                (Some(redacted), None)
            } else {
                (None, Some(true))
            }
        }
    }
}

fn file_change_patch_and_counts(
    normalized_tool: &str,
    diff_path: &str,
    input: &Value,
    structured: Option<&Value>,
    is_error: bool,
) -> (Option<String>, Option<bool>, LineCounts) {
    let staged = structured
        .and_then(|result| result.get("staged"))
        .and_then(Value::as_bool)
        == Some(true);
    let structured_counts = structured.map(patch_line_counts).unwrap_or((None, None));
    if staged {
        return (None, None, structured_counts);
    }
    let structured_patch = if let Some(result) = structured {
        let is_create = result.get("type").and_then(Value::as_str) == Some("create");
        let from_hunks = result
            .get("structuredPatch")
            .and_then(Value::as_array)
            .filter(|hunks| !hunks.is_empty())
            .map(|hunks| format_structured_patch(diff_path, hunks, is_create))
            .unwrap_or(SynthesizedPatch::None);
        if !matches!(from_hunks, SynthesizedPatch::None) {
            from_hunks
        } else if is_create && let Some(content) = result.get("content").and_then(Value::as_str) {
            if content.len() > FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                SynthesizedPatch::TooLarge
            } else {
                match build_unified_diff_section(diff_path, "add", None, content, 1) {
                    Some(section) => SynthesizedPatch::Patch(section),
                    None => SynthesizedPatch::None,
                }
            }
        } else {
            SynthesizedPatch::None
        }
    } else {
        SynthesizedPatch::None
    };

    let (raw_patch, counts) = if !matches!(structured_patch, SynthesizedPatch::None) {
        (structured_patch, structured_counts)
    } else if is_error {
        // v1 ClaudeAdapterV2.ts:3533: do not synthesize an unapplied diff from tool input when
        // the file change failed, was denied, or was interrupted.
        (SynthesizedPatch::None, structured_counts)
    } else {
        let (input_patch, input_counts) =
            synthesize_input_file_change(normalized_tool, diff_path, input);
        let counts = if structured_counts.0.is_some() || structured_counts.1.is_some() {
            structured_counts
        } else {
            input_counts
        };
        (input_patch, counts)
    };

    let (patch, patch_omitted) = finalize_patch(raw_patch);
    (patch, patch_omitted, counts)
}

/// v1 `claudeFileChangeLineCounts`: `+`/`-` lines in the structured patch.
fn patch_line_counts(result: &Value) -> (Option<u32>, Option<u32>) {
    if let Some(hunks) = result
        .get("structuredPatch")
        .and_then(Value::as_array)
        .filter(|hunks| !hunks.is_empty())
    {
        let mut saw_lines = false;
        let (mut added, mut removed) = (0u32, 0u32);
        for lines in hunks
            .iter()
            .filter_map(|hunk| hunk.get("lines").and_then(Value::as_array))
        {
            saw_lines = true;
            for line in lines.iter().filter_map(Value::as_str) {
                if line.starts_with('+') {
                    added = added.saturating_add(1);
                } else if line.starts_with('-') {
                    removed = removed.saturating_add(1);
                }
            }
        }
        if saw_lines {
            return (Some(added), Some(removed));
        }
    }
    if result.get("type").and_then(Value::as_str) == Some("create")
        && let Some(content) = result.get("content").and_then(Value::as_str)
    {
        return (Some(content.lines().count() as u32), Some(0));
    }
    (None, None)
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

/// v1 `claudeUserInputQuestions`: AskUserQuestion input as GOAT questions; the question text is
/// its id, as Claude keys answers by it.
pub fn user_input_questions(input: &Value) -> Vec<UserInputQuestion> {
    let Some(questions) = input.get("questions").and_then(Value::as_array) else {
        return Vec::new();
    };
    questions
        .iter()
        .enumerate()
        .filter_map(|(index, record)| {
            let question = record.get("question")?.as_str()?.trim().to_string();
            if question.is_empty() {
                return None;
            }
            let header = record
                .get("header")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Question {}", index + 1));
            let options = record
                .get("options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .filter_map(|option| {
                            let label = option.get("label")?.as_str()?.trim().to_string();
                            if label.is_empty() {
                                return None;
                            }
                            let description = option
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|d| !d.is_empty())
                                .map(str::to_owned)
                                .unwrap_or_else(|| label.clone());
                            Some(UserInputOption {
                                label,
                                description,
                                value: None,
                                preview: option
                                    .get("preview")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(UserInputQuestion {
                id: question.clone(),
                header,
                question,
                options,
                multi_select: Some(
                    record.get("multiSelect").and_then(Value::as_bool) == Some(true),
                ),
                allow_custom_answer: None,
                initial_answer: None,
                required: None,
            })
        })
        .collect()
}

/// v1 `claudeSdkUserInputAnswers`: every answer as one string (lists joined with ", ").
pub fn sdk_answers(answers: &Map<String, Value>) -> Map<String, Value> {
    answers
        .iter()
        .map(|(question, answer)| {
            let text = match answer {
                Value::Array(values) => values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            (question.clone(), json!(text))
        })
        .collect()
}

/// v1 `claudeTodoSteps`.
pub fn todo_steps(input: &Value) -> Vec<PlanStep> {
    let Some(todos) = input.get("todos").and_then(Value::as_array) else {
        return Vec::new();
    };
    todos
        .iter()
        .enumerate()
        .filter_map(|(index, todo)| {
            let text = todo.get("content")?.as_str()?.trim().to_string();
            if text.is_empty() {
                return None;
            }
            let status = match todo.get("status").and_then(Value::as_str) {
                Some("completed") => PlanStepStatus::Completed,
                Some("in_progress") => PlanStepStatus::Running,
                _ => PlanStepStatus::Pending,
            };
            Some(PlanStep {
                id: format!("todo-{index}"),
                text,
                status,
                duration_anchor_at: None,
                duration_ms: None,
            })
        })
        .collect()
}

/// v1 `claudeProposedPlan`: ExitPlanMode's `plan` text.
pub fn proposed_plan(input: &Value) -> Option<String> {
    input
        .get("plan")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .map(str::to_owned)
}

/// Remove ANSI/VT control sequences (v1 `NodeUtil.stripVTControlCharacters`).
pub fn strip_vt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                } else if chars.peek() == Some(&']') {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\u{9b}' => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// v1 `claudeApprovalPresentation`: reason (when it adds something) and the no-standing-grant
/// options.
pub fn approval_presentation(
    prompt: &str,
    decision_reason: Option<&str>,
    suppress_always_allow_rule: bool,
) -> (Option<String>, Option<Vec<ApprovalOption>>) {
    let reason = strip_vt(decision_reason.unwrap_or_default())
        .trim()
        .to_string();
    let reason = (!reason.is_empty() && reason != prompt).then_some(reason);
    let options = suppress_always_allow_rule.then(|| {
        vec![
            ApprovalOption {
                decision: ApprovalDecision::Decline,
                label: "Decline".into(),
                warning: None,
            },
            ApprovalOption {
                decision: ApprovalDecision::Accept,
                label: "Approve".into(),
                warning: None,
            },
        ]
    });
    (reason, options)
}

/// v1 `claudeRemovalDecision`: under bypass, Claude's own removal safety check is answered with
/// a denial the model can act on, without asking the person.
pub fn removal_denial(
    tool_name: &str,
    bypass: bool,
    matched_ask_rule: bool,
    decision_reason: Option<&str>,
) -> Option<String> {
    let reason = strip_vt(decision_reason.unwrap_or_default())
        .trim()
        .to_string();
    let lower = reason.to_lowercase();
    // v1 /^Dangerous rm(?:dir)?\b/i
    let dangerous_rm = ["dangerous rmdir", "dangerous rm"].iter().any(|prefix| {
        lower.starts_with(prefix)
            && lower[prefix.len()..]
                .chars()
                .next()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    });
    let matches = dangerous_rm
        || lower.contains("dangerous removal")
        || reason == "This shell -c script runs rm and could not be checked"
        || reason == "A permission rule denies a command in this shell -c script";
    if tool_name != "Bash" || !bypass || matched_ask_rule || !matches {
        return None;
    }
    Some(format!(
        "Claude Code's removal safety check denied this command; the user did not reject it. The command did not run. Do not bypass the check by splitting the removal, putting it in a script, or using another tool or shell. If the warning below supplies a safe rewrite, use it and let the same check evaluate it. Otherwise continue the rest of the task without the removal and tell the user what you needed to delete and why. Warning: {reason}"
    ))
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
mod file_change_patch_tests {
    use super::*;

    #[test]
    fn edit_mid_turn_synthesizes_inline_patch_and_counts() {
        let body = tool_body(
            "Edit",
            &json!({
                "file_path": "/repo/src/lib.rs",
                "old_string": "fn main() {\n    old();\n}\n",
                "new_string": "fn main() {\n    new_a();\n    new_b();\n}\n"
            }),
            None,
            false,
        );
        match body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                patch,
                patch_omitted,
                changes,
                ..
            } => {
                assert_eq!(file_name, "/repo/src/lib.rs");
                assert_eq!((additions, deletions), (Some(2), Some(1)));
                assert_eq!(patch_omitted, None);
                assert_eq!(
                    changes
                        .as_ref()
                        .and_then(|c| c.first())
                        .map(|c| c.operation.as_str()),
                    Some("update")
                );
                let patch = patch.expect("inline patch on mid-turn Edit");
                assert!(
                    patch.contains("diff --git a/repo/src/lib.rs b/repo/src/lib.rs"),
                    "{patch}"
                );
                assert!(patch.contains("--- a/repo/src/lib.rs"), "{patch}");
                assert!(patch.contains("+++ b/repo/src/lib.rs"), "{patch}");
                assert!(patch.contains("@@ -1,3 +1,4 @@"), "{patch}");
                assert!(
                    patch.contains("\n-    old();\n+    new_a();\n+    new_b();\n"),
                    "{patch}"
                );
            }
            other => panic!("expected FileChange: {other:?}"),
        }

        // Insert into empty old_string.
        let inserted = tool_body(
            "Edit",
            &json!({
                "file_path": "/repo/src/empty.rs",
                "old_string": "",
                "new_string": "line1\nline2\n"
            }),
            None,
            false,
        );
        match inserted {
            TurnItemBody::FileChange {
                additions,
                deletions,
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                assert_eq!((additions, deletions), (Some(2), Some(0)));
                assert!(patch.contains("@@ -0,0 +1,2 @@\n+line1\n+line2"), "{patch}");
            }
            other => panic!("expected FileChange insert patch: {other:?}"),
        }

        // Delete all lines with empty new_string.
        let deleted = tool_body(
            "Edit",
            &json!({
                "file_path": "/repo/src/gone.rs",
                "old_string": "line1\nline2\n",
                "new_string": ""
            }),
            None,
            false,
        );
        match deleted {
            TurnItemBody::FileChange {
                additions,
                deletions,
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                assert_eq!((additions, deletions), (Some(0), Some(2)));
                assert!(patch.contains("@@ -1,2 +0,0 @@\n-line1\n-line2"), "{patch}");
            }
            other => panic!("expected FileChange delete patch: {other:?}"),
        }
    }

    #[test]
    fn multi_edit_mid_turn_synthesizes_combined_patch_and_counts() {
        let body = tool_body(
            "MultiEdit",
            &json!({
                "file_path": "/repo/src/multi.rs",
                "edits": [
                    {
                        "old_string": "let a = 1;\n",
                        "new_string": "let a = 10;\nlet a2 = 11;\n"
                    },
                    {
                        "old_string": "same\n",
                        "new_string": "same\n"
                    },
                    {},
                    {
                        "old_string": "let b = 2;\n",
                        "new_string": "let b = 20;\n"
                    }
                ]
            }),
            None,
            false,
        );
        match body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                assert_eq!(file_name, "/repo/src/multi.rs");
                assert_eq!((additions, deletions), (Some(3), Some(2)));
                assert_eq!(patch.matches("diff --git ").count(), 1, "{patch}");
                assert!(
                    patch.starts_with(
                        "diff --git a/repo/src/multi.rs b/repo/src/multi.rs\n--- a/repo/src/multi.rs\n+++ b/repo/src/multi.rs\n"
                    ),
                    "{patch}"
                );
                assert!(
                    patch.contains("-let a = 1;\n+let a = 10;\n+let a2 = 11;"),
                    "{patch}"
                );
                assert!(patch.contains("-let b = 2;\n+let b = 20;"), "{patch}");
                assert!(!patch.contains("same"), "{patch}");
            }
            other => panic!("expected MultiEdit FileChange with patch: {other:?}"),
        }
    }

    #[test]
    fn write_mid_turn_synthesizes_new_file_patch_and_counts() {
        let body = tool_body(
            "Write",
            &json!({
                "file_path": "/repo/src/new.rs",
                "content": "pub fn hi() {}\npub fn bye() {}\n"
            }),
            None,
            false,
        );
        match body {
            TurnItemBody::FileChange {
                file_name,
                additions,
                deletions,
                patch: Some(patch),
                patch_omitted: None,
                changes,
                ..
            } => {
                assert_eq!(file_name, "/repo/src/new.rs");
                assert_eq!((additions, deletions), (Some(2), Some(0)));
                assert_eq!(
                    changes
                        .as_ref()
                        .and_then(|c| c.first())
                        .map(|c| c.operation.as_str()),
                    Some("update")
                );
                assert_eq!(
                    patch,
                    "diff --git a/repo/src/new.rs b/repo/src/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/repo/src/new.rs\n@@ -0,0 +1,2 @@\n+pub fn hi() {}\n+pub fn bye() {}"
                );
            }
            other => panic!("expected Write FileChange with patch: {other:?}"),
        }

        // Empty content still emits a valid new-file header without an empty hunk.
        let empty = tool_body(
            "Write",
            &json!({
                "file_path": "/repo/empty.txt",
                "content": ""
            }),
            None,
            false,
        );
        match empty {
            TurnItemBody::FileChange {
                additions,
                deletions,
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                assert_eq!((additions, deletions), (Some(0), Some(0)));
                assert_eq!(
                    patch,
                    "diff --git a/repo/empty.txt b/repo/empty.txt\nnew file mode 100644\n--- /dev/null\n+++ b/repo/empty.txt"
                );
            }
            other => panic!("expected empty Write FileChange with header: {other:?}"),
        }
    }

    #[test]
    fn completion_with_structured_patch_and_create_result() {
        let structured_edit = json!({
            "structuredPatch": [
                {
                    "oldStart": 42,
                    "oldLines": 3,
                    "newStart": 42,
                    "newLines": 4,
                    "lines": [
                        " fn f() {",
                        "-    old();",
                        "+    new_one();",
                        "+    new_two();",
                        " }"
                    ]
                }
            ]
        });
        let body = tool_body(
            "Edit",
            &json!({
                "file_path": "/repo/src/lib.rs",
                "old_string": "    old();",
                "new_string": "    new_one();\n    new_two();"
            }),
            Some(&structured_edit),
            false,
        );
        match body {
            TurnItemBody::FileChange {
                additions,
                deletions,
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                assert_eq!((additions, deletions), (Some(2), Some(1)));
                assert!(
                    patch.contains("diff --git a/repo/src/lib.rs b/repo/src/lib.rs"),
                    "{patch}"
                );
                assert!(patch.contains("@@ -42,3 +42,4 @@"), "{patch}");
                assert!(
                    patch.contains(" fn f() {\n-    old();\n+    new_one();\n+    new_two();\n }"),
                    "{patch}"
                );
            }
            other => panic!("expected structuredPatch FileChange: {other:?}"),
        }

        // Create completion with empty structuredPatch synthesizes from structured.content.
        let structured_create = json!({
            "type": "create",
            "content": "line 1\nline 2\n",
            "structuredPatch": []
        });
        let created = tool_body(
            "Write",
            &json!({"file_path": "/repo/src/created.rs"}),
            Some(&structured_create),
            false,
        );
        match created {
            TurnItemBody::FileChange {
                additions,
                deletions,
                patch: Some(patch),
                patch_omitted: None,
                changes,
                ..
            } => {
                assert_eq!((additions, deletions), (Some(2), Some(0)));
                assert_eq!(
                    changes
                        .as_ref()
                        .and_then(|c| c.first())
                        .map(|c| c.operation.as_str()),
                    Some("create")
                );
                assert!(patch.contains("new file mode 100644"), "{patch}");
                assert!(patch.contains("--- /dev/null"), "{patch}");
                assert!(
                    patch.contains("@@ -0,0 +1,2 @@\n+line 1\n+line 2"),
                    "{patch}"
                );
            }
            other => panic!("expected create FileChange: {other:?}"),
        }
    }

    #[test]
    fn file_change_patch_redacts_secrets_across_added_deleted_and_structured() {
        let deleted_sk = format!("sk-{}", "C".repeat(24));
        let deleted_jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl";
        let gh_token = format!("ghp_{}", "A".repeat(36));
        let sk_token = format!("sk-{}", "B".repeat(24));
        let aws_key = "AKIAIOSFODNN7EXAMPLE";
        let bearer_secret = "super_secret_bearer_token_12345";
        let json_secret = "super_secret_api_key_value_99";

        let old_string = format!("{deleted_sk}\n{deleted_jwt}\nconst keep = 1;\n");
        let new_string = format!(
            "const gh = \"{gh_token}\";\nconst oa = \"{sk_token}\";\nconst aws = \"{aws_key}\";\nAuthorization: Bearer {bearer_secret}\n\"api_key\": \"{json_secret}\"\nconst keep = 1;\n"
        );
        let body = tool_body(
            "Edit",
            &json!({
                "file_path": "/repo/cfg.ts",
                "old_string": old_string,
                "new_string": new_string
            }),
            None,
            false,
        );
        match body {
            TurnItemBody::FileChange {
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                for leak in [
                    deleted_sk.as_str(),
                    deleted_jwt,
                    gh_token.as_str(),
                    sk_token.as_str(),
                    aws_key,
                    bearer_secret,
                    json_secret,
                ] {
                    assert!(!patch.contains(leak), "{leak} leaked in {patch}");
                }
                assert!(patch.contains("-[REDACTED]\n-[REDACTED]\n"), "{patch}");
                assert!(patch.contains("[REDACTED]"), "{patch}");
            }
            other => panic!("expected redacted Edit patch: {other:?}"),
        }

        // Structured patches also go through prefix-stripping redaction.
        let structured = json!({
            "structuredPatch": [{
                "oldStart": 1,
                "oldLines": 1,
                "newStart": 1,
                "newLines": 1,
                "lines": [
                    format!("-{deleted_sk}"),
                    format!("+{gh_token}")
                ]
            }]
        });
        let structured_body = tool_body(
            "Edit",
            &json!({"file_path": "/repo/cfg.ts"}),
            Some(&structured),
            false,
        );
        match structured_body {
            TurnItemBody::FileChange {
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                assert!(!patch.contains(&deleted_sk), "{patch}");
                assert!(!patch.contains(&gh_token), "{patch}");
                assert!(patch.contains("-[REDACTED]\n+[REDACTED]"), "{patch}");
            }
            other => panic!("expected redacted structuredPatch: {other:?}"),
        }

        // Contiguous same-prefix runs catch multi-line patterns in real prefixed `+` and `-` hunks.
        let multiline_body = tool_body(
            "Edit",
            &json!({
                "file_path": "/repo/secrets.json",
                "old_string": "{\n  \"api_key\":\n  \"old_multiline_secret_12345\"\n}\n",
                "new_string": "{\n  \"api_key\":\n  \"new_multiline_secret_67890\"\n}\n"
            }),
            None,
            false,
        );
        match multiline_body {
            TurnItemBody::FileChange {
                patch: Some(patch),
                patch_omitted: None,
                ..
            } => {
                assert!(
                    !patch.contains("old_multiline_secret_12345"),
                    "deleted multi-line secret leaked in {patch}"
                );
                assert!(
                    !patch.contains("new_multiline_secret_67890"),
                    "added multi-line secret leaked in {patch}"
                );
                assert!(patch.contains("[REDACTED]"), "{patch}");
            }
            other => panic!("expected redacted multi-line Edit patch: {other:?}"),
        }
    }

    #[test]
    fn failed_and_staged_file_changes_omit_unapplied_patches() {
        let edit_input = json!({
            "file_path": "/repo/app.rs",
            "old_string": "let a = 1;\n",
            "new_string": "let a = 2;\n"
        });
        let failed = tool_body("Edit", &edit_input, None, true);
        assert!(
            matches!(
                failed,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: None,
                    ..
                }
            ),
            "failed Edit must not synthesize an unapplied diff: {failed:?}"
        );

        let staged_result = json!({
            "staged": true,
            "filePath": "/repo/app.rs",
            "structuredPatch": [{
                "oldStart": 1,
                "oldLines": 1,
                "newStart": 1,
                "newLines": 1,
                "lines": ["-let a = 1;", "+let a = 2;"]
            }]
        });
        let staged = tool_body("Edit", &edit_input, Some(&staged_result), false);
        assert!(
            matches!(
                staged,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: None,
                    ..
                }
            ),
            "staged Edit must not emit a patch: {staged:?}"
        );
    }

    #[test]
    fn file_change_patch_enforces_size_caps() {
        // Just over 64 KiB (goes through redaction then size cap).
        let medium = format!("{}\n", "x".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024));
        let medium_body = tool_body(
            "Write",
            &json!({"file_path": "/repo/medium.txt", "content": medium}),
            None,
            false,
        );
        assert!(
            matches!(
                medium_body,
                TurnItemBody::FileChange {
                    additions: Some(1),
                    deletions: Some(0),
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "{medium_body:?}"
        );

        // Over 128 KiB (fast-path cap before redaction).
        let huge = format!("{}\n", "y".repeat(FILE_CHANGE_PATCH_MAX_BYTES * 2 + 1024));
        let huge_body = tool_body(
            "Write",
            &json!({"file_path": "/repo/huge.txt", "content": huge}),
            None,
            false,
        );
        assert!(
            matches!(
                huge_body,
                TurnItemBody::FileChange {
                    additions: Some(1),
                    deletions: Some(0),
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "{huge_body:?}"
        );

        // Structured patches enforce both caps too.
        let medium_structured = json!({
            "structuredPatch": [{
                "oldStart": 1,
                "oldLines": 0,
                "newStart": 1,
                "newLines": 1,
                "lines": [format!("+{}", "z".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024))]
            }]
        });
        let structured_over_64 = tool_body(
            "Edit",
            &json!({"file_path": "/repo/s64.txt"}),
            Some(&medium_structured),
            false,
        );
        assert!(
            matches!(
                structured_over_64,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "{structured_over_64:?}"
        );

        let huge_structured = json!({
            "structuredPatch": [{
                "oldStart": 1,
                "oldLines": 0,
                "newStart": 1,
                "newLines": 1,
                "lines": [format!("+{}", "w".repeat(FILE_CHANGE_PATCH_MAX_BYTES * 2 + 1024))]
            }]
        });
        let structured_over_128 = tool_body(
            "Edit",
            &json!({"file_path": "/repo/s128.txt"}),
            Some(&huge_structured),
            false,
        );
        assert!(
            matches!(
                structured_over_128,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "{structured_over_128:?}"
        );
    }

    #[test]
    fn file_change_non_synthesizable_and_noop_return_no_patch() {
        for (tool, input) in [
            (
                "Edit",
                json!({
                    "file_path": "/repo/same.rs",
                    "old_string": "same\n",
                    "new_string": "same\n"
                }),
            ),
            (
                "MultiEdit",
                json!({
                    "file_path": "/repo/same.rs",
                    "edits": [{"old_string": "same", "new_string": "same"}]
                }),
            ),
            (
                "NotebookEdit",
                json!({
                    "notebook_path": "/repo/nb.ipynb",
                    "new_source": "print('hi')"
                }),
            ),
            ("Edit", json!({})),
        ] {
            let body = tool_body(tool, &input, None, false);
            assert!(
                matches!(
                    body,
                    TurnItemBody::FileChange {
                        additions: None,
                        deletions: None,
                        patch: None,
                        patch_omitted: None,
                        ..
                    }
                ),
                "{tool} {input}: {body:?}"
            );
        }
    }
}

#[cfg(test)]
mod goat_mcp_read_only_tests {
    use super::*;

    #[test]
    fn read_only_target_table_is_strictly_sorted_and_excludes_dispatchers_and_writes() {
        for pair in GOAT_READ_ONLY_TARGETS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "GOAT_READ_ONLY_TARGETS must be strictly sorted without duplicates: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
        for forbidden in [
            "goat_call",
            "surface.call",
            "goat_surface_call",
            "goat_screen_run",
            "screen.run",
            "worktree.remove",
            "goat_worktree_remove",
            "worktree.cleanup",
            "terminal.write",
            "terminal.open",
            "thread.start",
            "thread.send",
            "thread.fork",
            "thread.merge_back",
            "thread.organize",
            "workspace.write",
            "project.create",
            "project.update",
            "memory.remember",
            "memory.edit",
            "memory.forget",
            "environment.settings_update",
            "appearance.theme_set",
            "goat_appearance_theme_set",
            "theme.set",
            "goat_theme_set",
            "machine.color_set",
            "goat_machine_color_set",
            "machine.cordon",
            "goat_machine_cordon",
            "machine.uncordon",
            "goat_machine_uncordon",
            "machine.drain",
            "goat_machine_drain",
            "machine.complete_drain",
            "goat_machine_complete_drain",
            "bot.create",
            "bot.wait_until",
            "bot.cancel_wait",
            "goat_bot_wait_until",
            "goat_bot_cancel_wait",
            "goat_bot_create",
            "bot.update",
            "goat_bot_update",
            "skill.set_enabled",
            "goat_skill_set_enabled",
            "decision.answer",
            "handoff.create",
            "html.render",
            "task.create",
            "thread.launch",
        ] {
            assert!(
                !is_read_only_goat_target(forbidden),
                "non-read tool {forbidden} must never be in GOAT_READ_ONLY_TARGETS"
            );
        }
    }

    #[test]
    fn classifies_read_only_vs_approval_required_goat_mcp_calls_fail_closed() {
        // Direct read-only tools.
        assert!(is_read_only_goat_mcp_call(
            "mcp__goat__goat_describe",
            &json!({"query": "thread"})
        ));
        assert!(is_read_only_goat_mcp_call(
            "mcp__goat__goat_thread_read",
            &json!({"threadId": "t1"})
        ));
        assert!(is_read_only_goat_mcp_call(
            "mcp__goat__goat_task_read",
            &json!({"taskId": "t1"})
        ));
        assert!(is_read_only_goat_mcp_call(
            "mcp__goat__goat_host_diagnostics",
            &json!({})
        ));
        assert!(is_read_only_goat_mcp_call(
            "mcp__goat__goat_machine_placement",
            &json!({})
        ));

        // Direct write / screen / unknown / non-GOAT tools require approval.
        for (tool, input) in [
            ("mcp__goat__goat_screen_run", json!({"code": "1+1"})),
            ("mcp__goat__goat_worktree_remove", json!({})),
            ("mcp__goat__goat_terminal_write", json!({})),
            ("mcp__goat__goat_machine_cordon", json!({})),
            ("mcp__goat__goat_machine_uncordon", json!({})),
            ("mcp__goat__goat_machine_drain", json!({})),
            ("mcp__goat__goat_machine_complete_drain", json!({})),
            ("mcp__goat__unknown_future_tool", json!({})),
            ("mcp__goat__", json!({})),
            ("mcp__other__goat_describe", json!({})),
            ("Bash", json!({"command": "ls"})),
        ] {
            assert!(
                !is_read_only_goat_mcp_call(tool, &input),
                "{tool} {input} must require approval"
            );
        }

        // `goat_call` with unambiguous read-only paths/aliases (including nested `surface.call`).
        for input in [
            json!({"path": "appearance.theme_read", "args": {}}),
            json!({"path": "goat_appearance_theme_read", "args": {}}),
            json!({"path": "thread.read", "args": {"threadId": "t1"}}),
            json!({"path": "task.read", "args": {"taskId": "t1"}}),
            json!({"path": "goat_task_read", "args": {"taskId": "t1"}}),
            json!({"path": "memory.search", "args": {"query": "foo"}}),
            json!({"path": "memory.recall", "args": {"query": "foo"}}),
            json!({"path": "memory_search", "args": {"query": "foo"}}),
            json!({"path": "memory.source", "args": {}}),
            json!({"path": "memory.status", "args": {}}),
            json!({"path": "bot.notes_read", "args": {}}),
            json!({"path": "bot.list_waits", "args": {}}),
            json!({"path": "goat_bot_list_waits", "args": {}}),
            json!({"path": "bot.list", "args": {}}),
            json!({"path": "goat_bot_list", "args": {}}),
            json!({"path": "bot.read", "args": {"botId": "goat"}}),
            json!({"path": "goat_bot_read", "args": {"botId": "goat"}}),
            json!({"path": "channel.list", "args": {}}),
            json!({"path": "goat_channel_list", "args": {}}),
            json!({"path": "channel.status", "args": {}}),
            json!({"path": "goat_channel_status", "args": {}}),
            json!({"path": "environment.settings_schema", "args": {}}),
            json!({"path": "goat_environment_settings_schema", "args": {}}),
            json!({"path": "mcp_server.list", "args": {}}),
            json!({"path": "goat_mcp_server_list", "args": {}}),
            json!({"path": "mcp_server.status", "args": {}}),
            json!({"path": "goat_mcp_server_status", "args": {}}),
            json!({"path": "secret.list", "args": {}}),
            json!({"path": "goat_secret_list", "args": {}}),
            json!({"path": "skill.list", "args": {}}),
            json!({"path": "goat_skill_list", "args": {}}),
            json!({"path": "appearance.theme_read", "args": {}}),
            json!({"path": "goat_appearance_theme_read", "args": {}}),
            json!({"path": "machine.placement", "args": {}}),
            json!({"path": "goat_machine_placement", "args": {}}),
            json!({"path": "machine.status", "args": {}}),
            json!({"path": "host.diagnostics", "args": {}}),
            json!({"path": "goat_host_diagnostics", "args": {}}),
            json!({"path": "project.list", "args": {}}),
            json!({"path": "worktree.inventory", "args": {}}),
            json!({"path": "terminal.read", "args": {}}),
            json!({"path": "orchestrator_capabilities", "args": {}}),
            json!({"name": "thread.list", "arguments": {}}),
            json!({"resource": "thread", "verb": "status"}),
            json!({"path": "surface.call", "args": {"path": "thread.read", "args": {"threadId": "t1"}}}),
        ] {
            assert!(
                is_read_only_goat_mcp_call(GOAT_CALL_TOOL, &input),
                "expected read-only auto-allow for {input}"
            );
        }

        // `goat_call` with write/destructive, screen, empty, unknown, conflicting, or nested destructive targets.
        for input in [
            json!({"path": "appearance.theme_set", "args": {"themeId": "midnight", "clientRequestId": "k1"}}),
            json!({"path": "theme.set", "args": {"themeId": "midnight", "clientRequestId": "k2"}}),
            json!({"path": "goat_theme_set", "args": {"themeId": "midnight", "clientRequestId": "k3"}}),
            json!({"path": "machine.color_set", "args": {"color": "#0169cc", "clientRequestId": "k4"}}),
            json!({"path": "machine.cordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k5"}}),
            json!({"path": "goat_machine_cordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k6"}}),
            json!({"path": "machine.uncordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k7"}}),
            json!({"path": "goat_machine_uncordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k8"}}),
            json!({"path": "machine.drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k9"}}),
            json!({"path": "goat_machine_drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k10"}}),
            json!({"path": "machine.complete_drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k11"}}),
            json!({"path": "goat_machine_complete_drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k12"}}),
            json!({"path": "worktree.remove", "args": {"worktreeId": "w1"}}),
            json!({"path": "terminal.write", "args": {"data": "rm -rf /"}}),
            json!({"path": "thread.start", "args": {"task": "hi"}}),
            json!({"path": "task.cancel", "args": {"taskId": "t1"}}),
            json!({"path": "workspace.write", "args": {"path": "a.txt", "content": "x"}}),
            json!({"path": "project.create", "args": {"name": "p"}}),
            json!({"path": "bot.create", "args": {"name": "b", "clientRequestId": "c1"}}),
            json!({"path": "goat_bot_create", "args": {"name": "b", "clientRequestId": "c1"}}),
            json!({"path": "bot.update", "args": {"botId": "goat", "instructions": "x", "clientRequestId": "u1"}}),
            json!({"path": "goat_bot_update", "args": {"botId": "goat", "instructions": "x", "clientRequestId": "u1"}}),
            json!({"path": "skill.set_enabled", "args": {"name": "browser", "enabled": false, "clientRequestId": "s1"}}),
            json!({"path": "goat_skill_set_enabled", "args": {"name": "browser", "enabled": false, "clientRequestId": "s1"}}),
            json!({"path": "screen.run", "args": {"code": "screen.tab()"}}),
            json!({"path": "goat_screen_run", "args": {"code": "screen.tab()"}}),
            json!({"path": "unknown.tool", "args": {}}),
            json!({"path": "thread.read", "name": "worktree.remove"}),
            json!({"path": "thread.read", "tool": "worktree.remove"}),
            json!({"path": "thread.read", "resource": "worktree", "verb": "remove"}),
            json!({"path": "thread.read", "resource": "worktree"}),
            json!({"path": "thread.read", "args": {"a": 1}, "arguments": {"a": 2}}),
            json!({"path": "surface.call", "args": {"path": "worktree.remove"}}),
            json!({"path": "surface.call", "args": {"path": "screen.run"}}),
            json!({"path": "surface.call"}),
            json!({"path": "goat_call"}),
            json!({}),
            json!({"path": ""}),
            json!({"path": " thread.read "}),
            json!({"path": "THREAD.READ"}),
        ] {
            assert!(
                !is_read_only_goat_mcp_call(GOAT_CALL_TOOL, &input),
                "expected approval required (fail-closed) for {input}"
            );
        }
    }

    #[test]
    fn summarize_tool_request_redacts_screen_and_goat_call_args() {
        assert_eq!(
            summarize_tool_request(
                "mcp__goat__goat_screen_run",
                &json!({"code": "secret_js()"})
            ),
            "Screen tool"
        );
        assert_eq!(
            summarize_tool_request(
                GOAT_CALL_TOOL,
                &json!({"path": "screen.run", "args": {"code": "secret_js()"}})
            ),
            "Screen tool"
        );
        assert_eq!(
            summarize_tool_request(
                GOAT_CALL_TOOL,
                &json!({"name": "worktree.remove", "args": {"token": "secret-val"}})
            ),
            "mcp__goat__goat_call: worktree.remove"
        );
        // Ambiguous/unresolved `goat_call` fails closed under screen redaction (no raw args leaked).
        let ambiguous = summarize_tool_request(
            GOAT_CALL_TOOL,
            &json!({"path": "thread.read", "name": "worktree.remove", "args": {"token": "secret-val"}}),
        );
        assert_eq!(ambiguous, "Screen tool");
        assert!(!ambiguous.contains("secret-val"));

        // Universal Code Mode (`goat_run` / `code.run`) summarizes as "Code mode" and never leaks raw JS.
        let code_direct =
            summarize_tool_request("mcp__goat__goat_run", &json!({"code": "secret_js()"}));
        assert_eq!(code_direct, "Code mode");
        assert!(!code_direct.contains("secret_js"));

        let code_dispatched = summarize_tool_request(
            GOAT_CALL_TOOL,
            &json!({"path": "code.run", "args": {"code": "secret_js()"}}),
        );
        assert_eq!(code_dispatched, "Code mode");
        assert!(!code_dispatched.contains("secret_js"));
    }
}
