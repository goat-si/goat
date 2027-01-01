//! Codex thread item projection.
use crate::contract::{
    AssistantMessagePhase, CommandAction, FileChangeDetail, ItemId, MessageId, NativeItemRef,
    NativeRefStrength, PlanId, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use crate::protocol::server::ThreadItem;
pub use goat2_engine_api::tool_redaction::scrub_unified_patch_with;
use serde_json::{Value, json};

pub struct ItemContext<'a> {
    pub thread_id: &'a ThreadId,
    /// The Codex thread id (the engine's own thread), for `provider_thread_id`.
    pub codex_thread_id: &'a str,
    pub turn_id: &'a str,
    pub ordinal: u32,
    pub started_at_ms: Option<i64>,
    pub completed_at_ms: i64,
    /// Workspace root for making inline `FileChange` patch paths repo-relative.
    pub root: Option<&'a str>,
}

/// Maximum UTF-8 byte length of a unified `patch` carried inline on a `FileChange` item
/// (matches Claude mid-turn inline diff cap).
pub const FILE_CHANGE_PATCH_MAX_BYTES: usize = 64 * 1024;

fn bounded_inline_patch(raw: Option<String>) -> (Option<String>, Option<bool>) {
    let Some(raw) = raw else {
        return (None, Some(true));
    };
    if raw.len() > FILE_CHANGE_PATCH_MAX_BYTES * 2 {
        return (None, Some(true));
    }
    let redacted = scrub_unified_patch_with(&raw, goat2_secret_redaction::redact_text);
    if redacted.len() <= FILE_CHANGE_PATCH_MAX_BYTES {
        (Some(redacted), None)
    } else {
        (None, Some(true))
    }
}

// v1: apps/server/src/orchestration-v2/Adapters/CodexItemProjection.ts:17-40
pub fn item_status(status: Option<&str>) -> TurnItemStatus {
    match status {
        Some("inProgress") => TurnItemStatus::Running,
        Some("failed") => TurnItemStatus::Failed,
        Some("declined") => TurnItemStatus::Cancelled,
        _ => TurnItemStatus::Completed,
    }
}

pub use goat2_engine_api::rfc3339_ms;

// v1: apps/server/src/orchestration-v2/Adapters/CodexWebSearch.ts:13-43
pub fn web_search_patterns(query: &str, action: Option<&Value>) -> Vec<String> {
    let mut values = Vec::new();
    if let Some(a) = action {
        match a.get("type").and_then(Value::as_str) {
            Some("search") => {
                if let Some(queries) = a.get("queries").and_then(Value::as_array) {
                    values.extend(queries.iter().filter_map(Value::as_str));
                }
                values.extend(a.get("query").and_then(Value::as_str));
            }
            Some("openPage") => values.extend(a.get("url").and_then(Value::as_str)),
            Some("findInPage") => {
                values.extend(a.get("pattern").and_then(Value::as_str));
                values.extend(a.get("url").and_then(Value::as_str));
            }
            _ => {}
        }
    }
    values.push(query);
    let mut result = Vec::new();
    for value in values {
        let value = summary_line(value);
        if !value.is_empty() && !result.contains(&value) && result.len() < MAX_SUMMARY_ENTRIES {
            result.push(value);
        }
    }
    result
}

/// Longest summary string a stored tool item keeps (characters).
pub const SUMMARY_MAX_CHARS: usize = 200;

/// Most entries a stored tool item keeps in a list (changed files, search patterns).
pub const MAX_SUMMARY_ENTRIES: usize = 50;

/// Limit summaries to one nonempty line of [SUMMARY_MAX_CHARS] characters including the truncation
/// ellipsis. The locator preserves access to full detail.
pub fn summary_line(text: &str) -> String {
    if text.contains("acp-mcp-call") {
        let mut command = text.to_owned();
        if goat2_contracts::redact_vault_call_text(&mut command) {
            return command;
        }
    }
    let clean = goat2_secret_redaction::live::redact_prefix(
        text,
        goat2_secret_redaction::replacement().as_bytes(),
        true,
    )
    .0;
    let text = clean.as_deref().unwrap_or(text);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else {
        return String::new();
    };
    let more_lines = lines.next().is_some();
    let too_long = first.chars().count() > SUMMARY_MAX_CHARS;
    if !more_lines && !too_long {
        return first.to_owned();
    }
    let keep = if too_long {
        SUMMARY_MAX_CHARS - 1
    } else {
        SUMMARY_MAX_CHARS.min(first.chars().count() + 1) - 1
    };
    let mut out: String = first.chars().take(keep).collect();
    out.push('…');
    out
}

// v1: apps/server/src/provider/CodexCommandActions.ts:17-59. A blank path or query (Codex sends
// `"path": ""` for an `rg` without a directory) is omitted: the contract's fields are non-blank
// strings (OrchestrationV2CommandAction), so a blank one would make the item undecodable.
fn command_actions(actions: &[Value]) -> Vec<CommandAction> {
    if actions.len() > 16 {
        return vec![];
    }
    let field = |action: &Value, key: &str| {
        action
            .get(key)
            .and_then(Value::as_str)
            .map(summary_line)
            .filter(|value| !value.is_empty())
    };
    let mut mapped = Vec::new();
    for action in actions {
        let path = field(action, "path");
        let entry = match action.get("type").and_then(Value::as_str) {
            Some("read") => match path {
                Some(path) => CommandAction::Read { path },
                None => return vec![],
            },
            Some("listFiles") => CommandAction::List { path },
            Some("search") => CommandAction::Search {
                query: field(action, "query"),
                path,
            },
            _ => return vec![],
        };
        mapped.push(entry);
    }
    mapped
}

// Keep prompts and arguments in Codex, except the dispatch target ([goat_call_target]). The host
// stores completed output ([kept_json]) in blobs and compact metadata in the log.
fn dynamic(name: String, summary: Option<String>, completed: bool) -> TurnItemBody {
    tool_call(name, Value::Null, summary, None, None, completed)
}

fn tool_call(
    name: String,
    input: Value,
    summary: Option<String>,
    output: Option<Value>,
    output_meta: Option<Box<goat2_contracts::CompactToolOutput>>,
    completed: bool,
) -> TurnItemBody {
    TurnItemBody::DynamicTool {
        tool_name: Some(name),
        input,
        output_omitted: (completed && output.is_none()).then_some(true),
        output,
        tool_summary: summary,
        output_meta,
    }
}

/// Count UTF-8 bytes including JSON keys against
/// [goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES]. Omit oversized output entirely.
/// Pre-cutting could hide a secret's context from the store's redactor. Only after redaction does
/// the store retain the command tail or tool prefix.
pub const OUTPUT_KEEP_BYTES: usize = goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES;

/// A command's output as the finished item carries it: whole up to [OUTPUT_KEEP_BYTES], else none.
pub fn kept_text(text: &str) -> Option<String> {
    (text.len() <= OUTPUT_KEEP_BYTES).then(|| text.to_owned())
}

/// An MCP or dynamic tool's output (v1's stored shape) whole when its strings and keys fit
/// [OUTPUT_KEEP_BYTES]; a larger one is omitted (never cut, which would also break the JSON) and
/// stays readable from Codex through read_item.
pub fn kept_json(output: Option<Value>) -> Option<Value> {
    output.filter(|v| json_text_bytes(v) <= OUTPUT_KEEP_BYTES)
}

/// UTF-8 bytes of every string and object key in a JSON value.
fn json_text_bytes(value: &Value) -> usize {
    match value {
        Value::String(s) => s.len(),
        Value::Array(items) => items.iter().map(json_text_bytes).sum(),
        Value::Object(map) => map.iter().map(|(k, v)| k.len() + json_text_bytes(v)).sum(),
        _ => 0,
    }
}

/// Resolve nested dispatchers before discarding arguments. Target aliases must match literally and
/// argument spellings must agree (callArguments.ts:11-13,58-99). Without the surface registry we
/// cannot equate aliases. Keep only a one-line target within [SUMMARY_MAX_CHARS]. An unresolved
/// dispatcher must not classify as a screen call.
fn goat_call_target(server: &str, tool: &str, arguments: &Value) -> Value {
    let is_goat_server = matches!(
        server,
        crate::protocol::client::GOAT_MCP_SERVER | crate::protocol::client::GOAT_DIRECT_MCP_SERVER
    );
    if goat2_contracts::is_vault_call(Some(tool), arguments) {
        return Value::from(goat2_contracts::VAULT_STORE_REDACTED);
    }
    if !is_goat_server || tool != "goat_call" {
        return Value::Null;
    }
    goat2_contracts::goat_call_target(arguments)
}

/// The output v1 stored for a finished MCP or dynamic tool call (Adapters/CodexToolOutput.ts,
/// [crate::detail::tool_output]) as the item carries it ([kept_json]), and its compact metadata.
type ToolOutput = (
    Option<Value>,
    Option<Box<goat2_contracts::CompactToolOutput>>,
);

fn output_meta(stored: Value) -> ToolOutput {
    let Some(output) = crate::detail::tool_output(&stored) else {
        return (None, None);
    };
    let meta = goat2_contracts::tool_output::compact_tool_output(Some(&output));
    (kept_json(Some(output)), meta)
}

// v1: apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts:4301-4844
pub fn completed_item(item: &ThreadItem, ctx: &ItemContext<'_>) -> Option<TurnItem> {
    project(item, ctx, true)
}

/// Explicit detail reads include arguments, patches and output beyond [OUTPUT_KEEP_BYTES]. Keep
/// these details out of the thread log.
pub fn read_item(
    item: &ThreadItem,
    raw: &Value,
    ctx: &ItemContext<'_>,
    root: Option<&str>,
) -> Option<TurnItem> {
    let mut projected = completed_item(item, ctx)?;
    match &mut projected.body {
        TurnItemBody::CommandExecution {
            input,
            output,
            output_omitted,
            ..
        } => {
            if let ThreadItem::CommandExecution { command, .. } = item {
                *input = command.clone();
            }
            match raw.get("aggregatedOutput") {
                Some(Value::String(text)) => {
                    *output = Some(text.clone());
                    *output_omitted = None;
                }
                // On reread, only an explicit empty string confirms no output. Missing or null
                // values preserve output_omitted.
                _ => {
                    *output = None;
                    *output_omitted = Some(true);
                }
            }
        }
        TurnItemBody::FileChange {
            patch,
            patch_omitted,
            ..
        } => {
            // v1 codexFileChangePatch: a git-style patch the client's diff parser reads.
            *patch = raw
                .get("changes")
                .and_then(Value::as_array)
                .and_then(|changes| crate::detail::file_change_patch(changes, root));
            *patch_omitted = patch.is_none().then_some(true);
        }
        TurnItemBody::DynamicTool {
            input,
            output,
            output_omitted,
            ..
        } => {
            if let Some(arguments) = raw.get("arguments") {
                *input = arguments.clone();
            }
            // v1 codexToolOutput: MCP result / error and dynamic content in v1's stored shape.
            *output = crate::detail::tool_output(raw);
            *output_omitted = output.is_none().then_some(true);
        }
        _ => {}
    }
    projected.redact_screen_tool();
    Some(projected)
}

// v1: apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts:4301-4467
pub fn started_item(item: &ThreadItem, ctx: &ItemContext<'_>) -> Option<TurnItem> {
    project(item, ctx, false)
}

/// The decision an automatic review's status stands for. A review that timed out or was aborted
/// decided nothing.
pub fn auto_review_decision(status: &str) -> Option<goat2_contracts::AutoReviewDecision> {
    match status {
        "approved" => Some(goat2_contracts::AutoReviewDecision::Approved),
        "denied" => Some(goat2_contracts::AutoReviewDecision::Denied),
        _ => None,
    }
}

/// Whether Codex says a message is not the turn's answer.
pub(crate) fn is_working_note(phase: &str) -> bool {
    matches!(phase, "commentary" | "partial_answer")
}

// v1: apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts:2932-3251,4223-4266,4301-4844
fn project(item: &ThreadItem, ctx: &ItemContext<'_>, completed: bool) -> Option<TurnItem> {
    let id = item.id()?;
    let mut status = if completed {
        TurnItemStatus::Completed
    } else {
        TurnItemStatus::Running
    };
    let mut title = None;
    let body = match item {
        ThreadItem::AgentMessage {
            text,
            phase,
            delivery,
            questions,
            ..
        } if completed || phase.as_deref().is_some_and(is_working_note) => {
            let delivery = match delivery.as_deref() {
                Some("async") => Some(goat2_contracts::AssistantDelivery::Async),
                _ => None,
            };
            let rendered_text = if !text.trim().is_empty() {
                text.clone()
            } else if let Some(qs) = questions.as_deref().filter(|q| !q.is_empty()) {
                qs.iter()
                    .map(|q| {
                        let mut lines = vec![q.title.clone()];
                        if let Some(opts) = &q.options {
                            lines.extend(opts.iter().map(|opt| format!("- {opt}")));
                        }
                        lines.join("\n")
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            } else {
                text.clone()
            };
            TurnItemBody::AssistantMessage {
                phase: match phase.as_deref() {
                    None | Some("final_answer") => Some(AssistantMessagePhase::FinalAnswer),
                    Some("commentary") => Some(AssistantMessagePhase::Commentary),
                    Some("partial_answer") => Some(AssistantMessagePhase::PartialAnswer),
                    _ => None,
                },
                delivery,
                message_id: MessageId::from(id),
                text: rendered_text,
                attachments: None,
                streaming: !completed,
            }
        }
        ThreadItem::Reasoning {
            summary, content, ..
        } if completed => {
            let text = summary
                .iter()
                .chain(content)
                .filter(|s| !s.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            if text.is_empty() {
                return None;
            }
            TurnItemBody::Reasoning {
                text,
                streaming: false,
            }
        }
        ThreadItem::Plan { text, .. } if completed => TurnItemBody::ProposedPlan {
            plan_id: PlanId::from(id),
            markdown: text.clone(),
            streaming: false,
        },
        ThreadItem::CommandExecution {
            command,
            command_actions: actions,
            exit_code,
            status: s,
            aggregated_output,
            ..
        } => {
            if completed {
                status = item_status(s.as_deref());
            }
            let (output, output_omitted) = if !completed {
                (None, None)
            } else {
                match aggregated_output.as_deref() {
                    // At completion, normalize absent or null output to empty. Reserve omission for
                    // oversized output.
                    None | Some("") => (Some(String::new()), None),
                    Some(text) => match kept_text(text) {
                        Some(kept) => (Some(kept), None),
                        None => (None, Some(true)),
                    },
                }
            };
            TurnItemBody::CommandExecution {
                // The command line is the call's summary, bounded (see [summary_line]).
                input: summary_line(command),
                command_actions: Some(command_actions(actions)),
                output_omitted,
                output,
                output_indicates_failure: None,
                exit_code: *exit_code,
            }
        }
        ThreadItem::FileChange {
            changes, status: s, ..
        } if completed => {
            let first = changes.first()?;
            status = item_status(s.as_deref());
            let details = changes
                .iter()
                .take(MAX_SUMMARY_ENTRIES)
                .map(|change| {
                    let kind = change
                        .kind
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let dest = change
                        .kind
                        .get("move_path")
                        .or_else(|| change.kind.get("movePath"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty());
                    FileChangeDetail {
                        operation: if kind == "update" && dest.is_some() {
                            "move"
                        } else {
                            kind
                        }
                        .to_owned(),
                        path: summary_line(
                            dest.filter(|_| kind == "update").unwrap_or(&change.path),
                        ),
                        old_path: dest
                            .filter(|_| kind == "update")
                            .map(|_| summary_line(&change.path)),
                        file_type: None,
                        mime_type: None,
                    }
                })
                .collect();
            let failed = matches!(status, TurnItemStatus::Failed | TurnItemStatus::Cancelled);
            let (additions, deletions) = if failed {
                (None, None)
            } else {
                crate::detail::file_change_line_counts(changes)
                    .map_or((None, None), |(a, d)| (Some(a), Some(d)))
            };
            let (patch, patch_omitted) = if failed {
                (None, Some(true))
            } else {
                bounded_inline_patch(crate::detail::file_change_patch_from_updates(
                    changes, ctx.root,
                ))
            };
            TurnItemBody::FileChange {
                file_name: summary_line(&first.path),
                additions,
                deletions,
                diff_str: None,
                patch,
                patch_omitted,
                changes: Some(details),
            }
        }
        ThreadItem::WebSearch { query, action, .. } => {
            let patterns = web_search_patterns(query, action.as_ref());
            TurnItemBody::WebSearch {
                patterns: (!patterns.is_empty()).then_some(patterns),
                results: None,
            }
        }
        ThreadItem::McpToolCall {
            server,
            tool,
            arguments,
            status: s,
            error,
            result,
            ..
        } => {
            if completed {
                status = item_status(s.as_deref());
            }
            let (output, meta) = if completed {
                output_meta(json!({
                    "type": "mcpToolCall",
                    "result": result,
                    "error": error.as_ref().map(|e| json!({"message": e.message})),
                }))
            } else {
                (None, None)
            };
            tool_call(
                format!("{server}.{tool}"),
                goat_call_target(server, tool, arguments),
                None,
                output,
                meta,
                completed,
            )
        }
        ThreadItem::DynamicToolCall {
            tool,
            namespace,
            arguments,
            status: s,
            success,
            content_items,
            ..
        } => {
            if completed {
                status = item_status(s.as_deref());
            }
            let name = namespace
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| tool.clone(), |ns| format!("{ns}.{tool}"));
            let (output, meta) = if completed {
                output_meta(json!({
                    "type": "dynamicToolCall",
                    "contentItems": content_items,
                    "success": success,
                }))
            } else {
                (None, None)
            };
            let input = if goat2_contracts::is_vault_call(Some(tool), arguments) {
                Value::from(goat2_contracts::VAULT_STORE_REDACTED)
            } else {
                Value::Null
            };
            tool_call(name, input, None, output, meta, completed)
        }
        ThreadItem::ImageView { path, .. } if completed => {
            // The viewed path is the call's one-line summary.
            dynamic("view_image".into(), path.as_deref().map(summary_line), true)
        }
        ThreadItem::ImageGeneration {
            status: s,
            saved_path,
            result,
            failure,
            ..
        } => {
            title = Some("Generate image".into());
            if completed {
                status = if s.as_deref() == Some("cancelled") {
                    TurnItemStatus::Cancelled
                } else if s.as_deref() == Some("failed") || failure.is_some() {
                    TurnItemStatus::Failed
                } else {
                    TurnItemStatus::Completed
                };
            }
            let inline_output = if completed
                && status == TurnItemStatus::Completed
                && saved_path
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(str::is_empty)
                && let Some(data) = result.as_deref().map(str::trim).filter(|d| !d.is_empty())
            {
                kept_json(Some(json!([{
                    "type": "image",
                    "mimeType": "image/png",
                    "data": data,
                }])))
            } else {
                None
            };
            // The prompt is the call's input and is not stored (see [dynamic]).
            tool_call(
                "image_gen.imagegen".into(),
                Value::Null,
                saved_path.as_deref().map(summary_line),
                inline_output,
                None,
                completed,
            )
        }
        ThreadItem::ContextCompaction { .. } => {
            title = Some(
                if completed {
                    "Context compacted"
                } else {
                    "Compacting context"
                }
                .into(),
            );
            TurnItemBody::Compaction {
                driver: Some("codex".into()),
                summary: None,
                before_token_count: None,
                after_token_count: None,
            }
        }
        _ => return None,
    };
    let timestamp = rfc3339_ms(ctx.completed_at_ms);
    Some(TurnItem {
        id: ItemId::from(id),
        thread_id: ctx.thread_id.clone(),
        run_id: None,
        // The context contains the GOAT thread ID, not the native Codex thread ID.
        provider_thread_id: Some(ctx.codex_thread_id.to_string()),
        provider_turn_id: Some(ctx.turn_id.into()),
        native_item_ref: Some(NativeItemRef {
            driver: "codex".into(),
            native_id: Some(id.into()),
            strength: NativeRefStrength::Strong,
            fingerprint: None,
            ordinal: None,
            auto_review: None,
        }),
        parent_item_id: None,
        ordinal: ctx.ordinal,
        status: status.clone(),
        title,
        started_at: ctx.started_at_ms.map(rfc3339_ms),
        completed_at: (status != TurnItemStatus::Running).then(|| timestamp.clone()),
        updated_at: timestamp,
        body,
    })
}

#[cfg(test)]
mod async_delivery_tests {
    use super::*;
    use crate::protocol::server::CodexAsyncQuestion;

    fn test_ctx<'a>(thread_id: &'a ThreadId) -> ItemContext<'a> {
        ItemContext {
            thread_id,
            codex_thread_id: "codex-thr-1",
            turn_id: "turn-1",
            ordinal: 1,
            started_at_ms: Some(1_700_000_000_000),
            completed_at_ms: 1_700_000_001_000,
            root: None,
        }
    }

    #[test]
    fn projects_async_delivery_and_questions_on_agent_message() {
        let tid = ThreadId::new("thr_async");
        let item = ThreadItem::AgentMessage {
            id: "msg-async-1".into(),
            text: String::new(),
            phase: Some("final_answer".into()),
            delivery: Some("async".into()),
            questions: Some(vec![CodexAsyncQuestion {
                title: "Target environment?".into(),
                options: Some(vec!["Staging".into(), "Production".into()]),
            }]),
        };
        let projected = completed_item(&item, &test_ctx(&tid)).expect("projected");
        match projected.body {
            TurnItemBody::AssistantMessage { delivery, text, .. } => {
                assert_eq!(delivery, Some(goat2_contracts::AssistantDelivery::Async));
                assert!(text.contains("Target environment?"));
                assert!(text.contains("- Staging"));
                assert!(text.contains("- Production"));
            }
            other => panic!("expected AssistantMessage, got {other:?}"),
        }
    }

    #[test]
    fn a_message_that_starts_as_commentary_is_a_running_item_and_an_answer_is_not() {
        let tid = ThreadId::new("thr_phase");
        let started = |phase: Option<&str>| {
            let item = ThreadItem::AgentMessage {
                id: "msg-1".into(),
                text: String::new(),
                phase: phase.map(str::to_owned),
                delivery: None,
                questions: None,
            };
            started_item(&item, &test_ctx(&tid)).map(|item| item.body)
        };
        for (name, phase) in [
            ("commentary", AssistantMessagePhase::Commentary),
            ("partial_answer", AssistantMessagePhase::PartialAnswer),
        ] {
            match started(Some(name)) {
                Some(TurnItemBody::AssistantMessage {
                    phase: found,
                    streaming,
                    ..
                }) => {
                    assert_eq!(found, Some(phase));
                    assert!(streaming);
                }
                other => panic!("{name}: {other:?}"),
            }
        }
        assert!(started(Some("final_answer")).is_none());
        assert!(started(None).is_none());
    }
}
