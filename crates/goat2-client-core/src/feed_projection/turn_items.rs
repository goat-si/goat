//! Exhaustive 21-variant `TurnItemBody` projection + `DynamicTool.outputMeta` extraction (`P0-09`, `P1-10`).

use super::FeedProjectionError;
use super::approval_options::{project_thread_approval_options, supports_accept_always};
use super::requests::{
    ProjectedApprovalOption, ProjectedProviderRequestKind, ProjectedQuestion,
    parse_approval_options, parse_questions,
};
use crate::indexes::js_trim;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Provider-reported auto-review decision for display only (`goat2_contracts::AutoReviewDecision`).
/// Never grants permission to execute a tool; unknown values deserialize as `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectedAutoReviewDecision {
    Approved,
    Escalated,
    Denied,
}

/// Normalized status of one step in a `todo_list` turn item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectedPlanStepStatus {
    Pending,
    Running,
    Completed,
}

/// One persisted checklist step inside `ProjectedTurnItem::TodoList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedPlanStep {
    pub id: String,
    pub text: String,
    pub status: ProjectedPlanStepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Extracts `item.nativeItemRef.autoReview` (`"approved" | "escalated" | "denied"` only).
pub(crate) fn parse_auto_review_decision(
    item: &serde_json::Map<String, Value>,
) -> Option<ProjectedAutoReviewDecision> {
    let raw = item
        .get("nativeItemRef")
        .and_then(Value::as_object)
        .and_then(|r| r.get("autoReview"))
        .and_then(Value::as_str)?;
    match js_trim(raw) {
        "approved" => Some(ProjectedAutoReviewDecision::Approved),
        "escalated" => Some(ProjectedAutoReviewDecision::Escalated),
        "denied" => Some(ProjectedAutoReviewDecision::Denied),
        _ => None,
    }
}

fn parse_plan_steps(val: Option<&Value>) -> Vec<ProjectedPlanStep> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(arr.len());
    for (index, raw) in arr.iter().enumerate() {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let raw_text = obj
            .get("text")
            .and_then(Value::as_str)
            .or_else(|| obj.get("step").and_then(Value::as_str))
            .unwrap_or_default();
        let text = js_trim(raw_text);
        if text.is_empty() {
            continue;
        }
        let base_id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(js_trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{text}:{index}"));
        let count = seen.entry(base_id.clone()).or_insert(0);
        let id = if *count == 0 {
            base_id
        } else {
            format!("{base_id}:{}", *count)
        };
        *count += 1;
        let status_raw = obj
            .get("status")
            .and_then(Value::as_str)
            .map(js_trim)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let status = match status_raw.as_str() {
            "completed" | "done" => ProjectedPlanStepStatus::Completed,
            "running" | "in_progress" | "inprogress" => ProjectedPlanStepStatus::Running,
            _ => ProjectedPlanStepStatus::Pending,
        };
        let duration_ms = obj.get("durationMs").and_then(Value::as_u64);
        out.push(ProjectedPlanStep {
            id,
            text: text.to_owned(),
            status,
            duration_ms,
        });
    }
    out
}

/// Normalized author role for chat/feed items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedMessageRole {
    Human,
    Assistant,
    Agent,
    System,
    Tool,
}

/// Inherited role provenance extracted from an earlier `input.accepted` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InheritedInputRole {
    pub from_kind: String,
    pub created_by: Option<String>,
    pub creation_source: Option<String>,
    pub sender_thread_id: Option<String>,
}

/// Compact metadata preserved on `DynamicTool.outputMeta` when `outputOmitted: true` (`P1-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedToolOutputMeta {
    pub is_error: Option<bool>,
    pub host: Option<String>,
    pub peer_node_id: Option<String>,
    pub artifact_id: Option<String>,
    pub artifact_title: Option<String>,
    pub artifact_kind: Option<String>,
    pub html_render_attachment_id: Option<String>,
    pub html_render_title: Option<String>,
    pub html_render_mode: Option<String>,
    pub mcp_app_attachment_id: Option<String>,
    pub mcp_app_server: Option<String>,
    pub mcp_app_tool: Option<String>,
    pub mcp_app_resource_uri: Option<String>,
    pub media_gen_present: bool,
    pub screen_run_title: Option<String>,
    pub screen_run_status: Option<String>,
    pub inner_calls_count: u32,
}

/// One parsed step of a read-only shell command (contract `CommandAction`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedCommandAction {
    /// `read`, `list`, `search`, or a future tag.
    pub action: String,
    pub path: Option<String>,
    pub query: Option<String>,
}

/// One changed file of a file change item (contract `FileChangeDetail`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedFileChangeDetail {
    pub operation: String,
    pub path: String,
    pub old_path: Option<String>,
    pub file_type: Option<String>,
    pub mime_type: Option<String>,
}

/// One web search hit (contract `WebSearchResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedWebSearchResult {
    pub title: Option<String>,
    pub url: Option<String>,
    pub snippet: Option<String>,
}

/// One file search hit (contract `FileSearchResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedFileSearchResult {
    pub file_name: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub preview: Option<String>,
}

/// Exhaustive projection of ALL 21 `TurnItemBody` variants (`crates/goat2-contracts/src/turn_item/body.rs`),
/// plus `Unknown` for forward compatibility (NEVER silently dropped!).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectedTurnItem {
    UserMessage {
        role: ProjectedMessageRole,
        is_human: bool,
        channel_source: Option<String>,
        message_id: String,
        created_by: String,
        creation_source: String,
        sender_thread_id: Option<String>,
        text: String,
        attachment_count: u32,
    },
    AssistantMessage {
        message_id: String,
        phase: Option<String>,
        is_commentary_or_partial: bool,
        delivery: Option<String>,
        text: String,
        streaming: bool,
        suppressed_placeholder: bool,
        mirror_dedup_key: Option<String>,
    },
    Reasoning {
        text: String,
        streaming: bool,
    },
    ProposedPlan {
        plan_id: String,
        markdown: String,
        streaming: bool,
    },
    TodoList {
        plan_id: String,
        step_count: u32,
        completed_count: u32,
        explanation: Option<String>,
        #[serde(default)]
        steps: Vec<ProjectedPlanStep>,
    },
    UserInputRequest {
        request_id: String,
        questions: Vec<ProjectedQuestion>,
        restart_message_eligible: bool,
    },
    ApprovalRequest {
        request_id: String,
        request_kind: ProjectedProviderRequestKind,
        approvable: bool,
        supports_accept_always: bool,
        prompt: Option<String>,
        reason: Option<String>,
        options: Vec<ProjectedApprovalOption>,
        #[serde(default)]
        exact: bool,
    },
    FileChange {
        file_name: String,
        additions: Option<u32>,
        deletions: Option<u32>,
        patch_omitted: bool,
        change_count: u32,
        /// The engine's own diff text, or the error of a failed edit. Kept when the patch is omitted.
        #[serde(default)]
        diff_str: Option<String>,
        /// `None` when `patch_omitted` is set.
        #[serde(default)]
        patch: Option<String>,
        #[serde(default)]
        changes: Vec<ProjectedFileChangeDetail>,
    },
    CommandExecution {
        input: String,
        output: Option<String>,
        output_omitted: bool,
        output_indicates_failure: bool,
        exit_code: Option<i32>,
        #[serde(default)]
        command_actions: Vec<ProjectedCommandAction>,
    },
    WebSearch {
        patterns: Vec<String>,
        result_count: u32,
        #[serde(default)]
        results: Vec<ProjectedWebSearchResult>,
    },
    FileSearch {
        pattern: Option<String>,
        result_count: u32,
        #[serde(default)]
        results: Vec<ProjectedFileSearchResult>,
    },
    Checkpoint {
        checkpoint_id: String,
        scope_id: String,
        file_count: u32,
    },
    ThreadCreated {
        target_thread_id: String,
        target_run_id: Option<String>,
        target_provider_instance_id: String,
        target_model: String,
        target_machine_node_id: Option<String>,
        target_machine_name: Option<String>,
        target_peer_node_id: Option<String>,
    },
    DynamicTool {
        tool_name: Option<String>,
        tool_summary: Option<String>,
        output_omitted: bool,
        /// `true` when the line carries an output, also an explicit `null`.
        has_inline_output: bool,
        output_meta: Option<ProjectedToolOutputMeta>,
        /// The call's arguments as sent. `None` when absent or `null`.
        #[serde(default)]
        input: Option<Box<Value>>,
        /// The call's inline output. `None` when absent, `null` or omitted from the log line.
        #[serde(default)]
        output: Option<Box<Value>>,
    },
    Compaction {
        driver: Option<String>,
        summary: Option<String>,
        before_token_count: Option<u64>,
        after_token_count: Option<u64>,
    },
    Handoff {
        context_handoff_id: String,
        from_provider_instance_ids: Vec<String>,
        to_provider_instance_id: String,
        to_model: Option<String>,
        strategy: String,
        summary: Option<String>,
        handoff_status: String,
    },
    SystemNotice {
        message: String,
        severity: String,
    },
    Error {
        failure_class: String,
        message: String,
        code: Option<String>,
        retryable: Option<bool>,
        reset_at: Option<String>,
        retry_attempt: Option<u32>,
    },
    Subagent {
        subagent_id: String,
        origin: String,
        driver: String,
        provider_instance_id: String,
        child_thread_id: Option<String>,
        model: Option<String>,
        duration_ms: Option<u64>,
        prompt: String,
        progress: Option<String>,
        result: Option<String>,
    },
    ScreenCell {
        cell_status: String,
        action: String,
        engine: Option<String>,
        duration_ms: u64,
        image_count: u32,
    },
    WorkspacePreparation {
        error: String,
        can_retry: bool,
        log: Option<String>,
        reason: Option<String>,
        requires_script_approval: bool,
    },
    Unknown {
        raw_type: String,
        summary: String,
    },
}

/// Use the same whole-reply rules as the mobile feed, retaining legacy lowercase [silent].
pub fn is_placeholder_reply(text: &str) -> bool {
    let trimmed = js_trim(text);
    (crate::mobile_ui_contracts::is_no_reply_suppressed(trimmed)
        && !crate::mobile_ui_contracts::is_bot_only_control(trimmed))
        || trimmed.eq_ignore_ascii_case("[SILENT]")
}

/// Returns `true` iff `from_kind` is a human input source (`InputSource::is_human()`).
pub fn is_human_input_source_kind(from_kind: &str) -> bool {
    matches!(
        from_kind,
        "user" | "slack" | "discord" | "telegram" | "sidecar"
    )
}

pub(crate) fn mirror_dedup_key(run_id: Option<&str>, text: &str) -> Option<String> {
    let normalized = js_trim(text);
    if normalized.is_empty() || is_placeholder_reply(normalized) {
        return None;
    }
    Some(format!("reply:{}:{}", run_id.unwrap_or("none"), normalized))
}

pub(crate) fn resolve_input_attribution(
    from_kind: Option<&str>,
    created_by: Option<&str>,
    creation_source: Option<&str>,
    sender_thread_id: Option<&str>,
) -> (ProjectedMessageRole, bool) {
    if sender_thread_id.is_some_and(|s| !js_trim(s).is_empty()) {
        return (ProjectedMessageRole::Agent, false);
    }
    if let Some(kind) = from_kind {
        match kind {
            "system" => return (ProjectedMessageRole::System, false),
            "child" => return (ProjectedMessageRole::Agent, false),
            k if !k.is_empty() && !is_human_input_source_kind(k) => {
                return (ProjectedMessageRole::System, false);
            }
            _ => {}
        }
    }
    if let Some(actor) = created_by {
        match actor {
            "system" => return (ProjectedMessageRole::System, false),
            "agent" => return (ProjectedMessageRole::Agent, false),
            "user" | "" => {}
            _ => return (ProjectedMessageRole::System, false),
        }
    }
    if let Some(source) = creation_source {
        match source {
            "mcp" => return (ProjectedMessageRole::Agent, false),
            "server" | "provider" => return (ProjectedMessageRole::System, false),
            "web" | "mobile" | "" => {}
            _ => {}
        }
    }
    (ProjectedMessageRole::Human, true)
}

fn opt_str(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn req_str_or_empty(obj: &serde_json::Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn flag(o: &serde_json::Map<String, Value>, key: &str) -> bool {
    o.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn opt_u32(o: &serde_json::Map<String, Value>, key: &str) -> Option<u32> {
    o.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

/// The first of `keys` that holds a value; `null` counts as absent.
fn first_value(o: &serde_json::Map<String, Value>, keys: [&str; 2]) -> Option<Box<Value>> {
    keys.iter()
        .find_map(|key| o.get(*key).filter(|v| !v.is_null()))
        .map(|v| Box::new(v.clone()))
}

/// Projects every object of a JSON array; entries that are malformed are left out.
fn project_objects<T>(
    val: Option<&Value>,
    project: impl Fn(&serde_json::Map<String, Value>) -> Option<T>,
) -> Vec<T> {
    val.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .filter_map(project)
        .collect()
}

fn parse_tool_output_meta(val: Option<&Value>) -> Option<ProjectedToolOutputMeta> {
    let obj = val?.as_object()?;
    let artifact = obj.get("artifact").and_then(Value::as_object);
    let html_render = obj.get("htmlRender").and_then(Value::as_object);
    let mcp_app = obj.get("goatMcpApp").and_then(Value::as_object);
    let screen_run = obj.get("screenRun").and_then(Value::as_object);
    let inner_calls_count = obj
        .get("innerCalls")
        .and_then(Value::as_array)
        .map(|a| a.len() as u32)
        .unwrap_or(0);

    Some(ProjectedToolOutputMeta {
        is_error: obj.get("isError").and_then(Value::as_bool),
        host: opt_str(obj, "host"),
        peer_node_id: opt_str(obj, "peerNodeId"),
        artifact_id: artifact.and_then(|a| opt_str(a, "artifactId")),
        artifact_title: artifact.and_then(|a| opt_str(a, "title")),
        artifact_kind: artifact.and_then(|a| opt_str(a, "kind")),
        html_render_attachment_id: html_render.and_then(|h| opt_str(h, "attachmentId")),
        html_render_title: html_render.and_then(|h| opt_str(h, "title")),
        html_render_mode: html_render.and_then(|h| opt_str(h, "mode")),
        mcp_app_attachment_id: mcp_app.and_then(|m| opt_str(m, "attachmentId")),
        mcp_app_server: mcp_app.and_then(|m| opt_str(m, "server")),
        mcp_app_tool: mcp_app.and_then(|m| opt_str(m, "tool")),
        mcp_app_resource_uri: mcp_app.and_then(|m| opt_str(m, "resourceUri")),
        media_gen_present: obj.get("mediaGen").is_some_and(Value::is_object),
        screen_run_title: screen_run.and_then(|s| opt_str(s, "title")),
        screen_run_status: screen_run.and_then(|s| opt_str(s, "status")),
        inner_calls_count,
    })
}

pub(crate) fn project_turn_item(
    o: &serde_json::Map<String, Value>,
    run_id: Option<&str>,
    inherited_roles: &BTreeMap<String, InheritedInputRole>,
) -> Result<ProjectedTurnItem, FeedProjectionError> {
    let item_type = o
        .get("type")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("item.type"))?;

    let projected = match item_type {
        "user_message" => {
            let item_id = o.get("id").and_then(Value::as_str).unwrap_or_default();
            let message_id = o
                .get("messageId")
                .and_then(Value::as_str)
                .unwrap_or(item_id)
                .to_owned();
            let created_by = o
                .get("createdBy")
                .and_then(Value::as_str)
                .unwrap_or("user")
                .to_owned();
            let creation_source = req_str_or_empty(o, "creationSource");
            let sender_thread_id = opt_str(o, "senderThreadId");
            let inherited = inherited_roles
                .get(&message_id)
                .or_else(|| inherited_roles.get(item_id));
            let effective_sender = sender_thread_id
                .as_deref()
                .or_else(|| inherited.and_then(|r| r.sender_thread_id.as_deref()));
            let (role, is_human) = resolve_input_attribution(
                inherited.map(|r| r.from_kind.as_str()),
                inherited
                    .and_then(|r| r.created_by.as_deref())
                    .or(Some(created_by.as_str())),
                inherited
                    .and_then(|r| r.creation_source.as_deref())
                    .or(Some(creation_source.as_str())),
                effective_sender,
            );
            ProjectedTurnItem::UserMessage {
                role,
                is_human,
                channel_source: inherited
                    .map(|r| r.from_kind.clone())
                    .filter(|s| !s.is_empty()),
                message_id,
                created_by,
                creation_source,
                sender_thread_id: effective_sender.map(str::to_owned),
                text: req_str_or_empty(o, "text"),
                attachment_count: o
                    .get("attachments")
                    .and_then(Value::as_array)
                    .map(|a| a.len() as u32)
                    .unwrap_or(0),
            }
        }
        "assistant_message" => {
            let phase = opt_str(o, "phase");
            let text = req_str_or_empty(o, "text");
            ProjectedTurnItem::AssistantMessage {
                message_id: req_str_or_empty(o, "messageId"),
                is_commentary_or_partial: matches!(
                    phase.as_deref(),
                    Some("commentary" | "partial_answer")
                ),
                phase,
                delivery: opt_str(o, "delivery"),
                suppressed_placeholder: is_placeholder_reply(&text),
                mirror_dedup_key: mirror_dedup_key(run_id, &text),
                text,
                streaming: o.get("streaming").and_then(Value::as_bool).unwrap_or(false),
            }
        }
        "reasoning" => ProjectedTurnItem::Reasoning {
            text: req_str_or_empty(o, "text"),
            streaming: o.get("streaming").and_then(Value::as_bool).unwrap_or(false),
        },
        "proposed_plan" => ProjectedTurnItem::ProposedPlan {
            plan_id: req_str_or_empty(o, "planId"),
            markdown: req_str_or_empty(o, "markdown"),
            streaming: o.get("streaming").and_then(Value::as_bool).unwrap_or(false),
        },
        "todo_list" => {
            let steps = parse_plan_steps(o.get("steps"));
            let completed_count = steps
                .iter()
                .filter(|st| st.status == ProjectedPlanStepStatus::Completed)
                .count() as u32;
            ProjectedTurnItem::TodoList {
                plan_id: req_str_or_empty(o, "planId"),
                step_count: steps.len() as u32,
                completed_count,
                explanation: opt_str(o, "explanation"),
                steps,
            }
        }
        "user_input_request" => ProjectedTurnItem::UserInputRequest {
            request_id: req_str_or_empty(o, "requestId"),
            questions: parse_questions(o.get("questions")),
            restart_message_eligible: o
                .get("restartMessageEligible")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "approval_request" => {
            let rk = ProjectedProviderRequestKind::from_wire(
                o.get("requestKind")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown"),
            );
            let single_call_only = o.get("codeCellApproval").is_some_and(|v| !v.is_null());
            let raw_options = parse_approval_options(o.get("options"));
            let options = project_thread_approval_options(&raw_options, single_call_only);
            ProjectedTurnItem::ApprovalRequest {
                request_id: req_str_or_empty(o, "requestId"),
                approvable: rk.is_approvable(),
                request_kind: rk,
                supports_accept_always: supports_accept_always(&options, single_call_only),
                prompt: opt_str(o, "prompt"),
                reason: opt_str(o, "reason"),
                options,
                exact: o.get("exact").and_then(Value::as_bool).unwrap_or(false),
            }
        }
        "file_change" => ProjectedTurnItem::FileChange {
            file_name: req_str_or_empty(o, "fileName"),
            additions: o
                .get("additions")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            deletions: o
                .get("deletions")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            patch_omitted: o
                .get("patchOmitted")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            change_count: o
                .get("changes")
                .and_then(Value::as_array)
                .map(|a| a.len() as u32)
                .unwrap_or(0),
            diff_str: opt_str(o, "diffStr"),
            patch: if flag(o, "patchOmitted") {
                None
            } else {
                opt_str(o, "patch")
            },
            changes: project_objects(o.get("changes"), |c| {
                Some(ProjectedFileChangeDetail {
                    operation: req_str_or_empty(c, "operation"),
                    path: opt_str(c, "path")?,
                    old_path: opt_str(c, "oldPath"),
                    file_type: opt_str(c, "fileType"),
                    mime_type: opt_str(c, "mimeType"),
                })
            }),
        },
        "command_execution" => ProjectedTurnItem::CommandExecution {
            input: req_str_or_empty(o, "input"),
            output: opt_str(o, "output"),
            output_omitted: o
                .get("outputOmitted")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            output_indicates_failure: o
                .get("outputIndicatesFailure")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            exit_code: o
                .get("exitCode")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok()),
            command_actions: project_objects(o.get("commandActions"), |a| {
                Some(ProjectedCommandAction {
                    action: opt_str(a, "type")?,
                    path: opt_str(a, "path"),
                    query: opt_str(a, "query"),
                })
            }),
        },
        "web_search" => ProjectedTurnItem::WebSearch {
            patterns: o
                .get("patterns")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            result_count: o
                .get("results")
                .and_then(Value::as_array)
                .map(|a| a.len() as u32)
                .unwrap_or(0),
            results: project_objects(o.get("results"), |r| {
                Some(ProjectedWebSearchResult {
                    title: opt_str(r, "title"),
                    url: opt_str(r, "url"),
                    snippet: opt_str(r, "snippet"),
                })
            }),
        },
        "file_search" => ProjectedTurnItem::FileSearch {
            pattern: opt_str(o, "pattern"),
            result_count: o
                .get("results")
                .and_then(Value::as_array)
                .map(|a| a.len() as u32)
                .unwrap_or(0),
            results: project_objects(o.get("results"), |r| {
                Some(ProjectedFileSearchResult {
                    file_name: opt_str(r, "fileName")?,
                    line: opt_u32(r, "line"),
                    column: opt_u32(r, "column"),
                    preview: opt_str(r, "preview"),
                })
            }),
        },
        "checkpoint" => ProjectedTurnItem::Checkpoint {
            checkpoint_id: req_str_or_empty(o, "checkpointId"),
            scope_id: req_str_or_empty(o, "scopeId"),
            file_count: o
                .get("files")
                .and_then(Value::as_array)
                .map(|a| a.len() as u32)
                .unwrap_or(0),
        },
        "thread_created" => {
            let tm = o.get("targetMachine").and_then(Value::as_object);
            ProjectedTurnItem::ThreadCreated {
                target_thread_id: req_str_or_empty(o, "targetThreadId"),
                target_run_id: opt_str(o, "targetRunId"),
                target_provider_instance_id: req_str_or_empty(o, "targetProviderInstanceId"),
                target_model: req_str_or_empty(o, "targetModel"),
                target_machine_node_id: tm.and_then(|m| opt_str(m, "nodeId")),
                target_machine_name: tm.and_then(|m| opt_str(m, "name")),
                target_peer_node_id: opt_str(o, "targetPeerNodeId"),
            }
        }
        "dynamic_tool" => ProjectedTurnItem::DynamicTool {
            tool_name: opt_str(o, "toolName"),
            tool_summary: opt_str(o, "toolSummary"),
            output_omitted: o
                .get("outputOmitted")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            has_inline_output: o.contains_key("output") || o.contains_key("result"),
            output_meta: parse_tool_output_meta(o.get("outputMeta")),
            input: first_value(o, ["input", "arguments"]),
            output: if flag(o, "outputOmitted") {
                None
            } else {
                first_value(o, ["output", "result"])
            },
        },
        "compaction" => ProjectedTurnItem::Compaction {
            driver: opt_str(o, "driver"),
            summary: opt_str(o, "summary"),
            before_token_count: o.get("beforeTokenCount").and_then(Value::as_u64),
            after_token_count: o.get("afterTokenCount").and_then(Value::as_u64),
        },
        "handoff" => ProjectedTurnItem::Handoff {
            context_handoff_id: req_str_or_empty(o, "contextHandoffId"),
            from_provider_instance_ids: o
                .get("fromProviderInstanceIds")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            to_provider_instance_id: req_str_or_empty(o, "toProviderInstanceId"),
            to_model: opt_str(o, "toModel"),
            strategy: req_str_or_empty(o, "strategy"),
            summary: opt_str(o, "summary"),
            handoff_status: req_str_or_empty(o, "handoffStatus"),
        },
        "system_notice" => ProjectedTurnItem::SystemNotice {
            message: req_str_or_empty(o, "message"),
            severity: o
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_owned(),
        },
        "error" => {
            let f = o.get("failure").and_then(Value::as_object);
            let r = o.get("retry").and_then(Value::as_object);
            ProjectedTurnItem::Error {
                failure_class: f
                    .and_then(|x| x.get("class"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned(),
                message: f
                    .map(|x| req_str_or_empty(x, "message"))
                    .unwrap_or_default(),
                code: f.and_then(|x| opt_str(x, "code")),
                retryable: f.and_then(|x| x.get("retryable")).and_then(Value::as_bool),
                reset_at: f.and_then(|x| opt_str(x, "resetAt")),
                retry_attempt: r
                    .and_then(|x| x.get("attempt"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok()),
            }
        }
        "subagent" => ProjectedTurnItem::Subagent {
            subagent_id: req_str_or_empty(o, "subagentId"),
            origin: req_str_or_empty(o, "origin"),
            driver: req_str_or_empty(o, "driver"),
            provider_instance_id: req_str_or_empty(o, "providerInstanceId"),
            child_thread_id: opt_str(o, "childThreadId"),
            model: opt_str(o, "model"),
            duration_ms: o.get("durationMs").and_then(Value::as_u64),
            prompt: req_str_or_empty(o, "prompt"),
            progress: opt_str(o, "progress"),
            result: opt_str(o, "result"),
        },
        "screen_cell" => ProjectedTurnItem::ScreenCell {
            cell_status: req_str_or_empty(o, "cellStatus"),
            action: req_str_or_empty(o, "action"),
            engine: opt_str(o, "engine"),
            duration_ms: o.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
            image_count: o
                .get("images")
                .and_then(Value::as_array)
                .map(|a| a.len() as u32)
                .unwrap_or(0),
        },
        "workspace_preparation" => ProjectedTurnItem::WorkspacePreparation {
            error: req_str_or_empty(o, "error"),
            can_retry: o.get("canRetry").and_then(Value::as_bool).unwrap_or(false),
            log: opt_str(o, "log"),
            reason: opt_str(o, "reason"),
            requires_script_approval: o.get("setupScriptApproval").is_some_and(Value::is_object),
        },
        other => ProjectedTurnItem::Unknown {
            raw_type: other.to_owned(),
            summary: o
                .get("title")
                .or_else(|| o.get("message"))
                .or_else(|| o.get("text"))
                .and_then(Value::as_str)
                .unwrap_or(other)
                .to_owned(),
        },
    };
    Ok(projected)
}
