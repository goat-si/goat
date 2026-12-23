// Parity-Pair: packages/goat2-client/runtime/shared/goatMcpToolPresentationBase.ts
// Parity-Pair: packages/goat2-client/runtime/shared/turnThreadTargets.ts
//! `TurnThreadCards` target extraction, lazy `get_turn_item` placement, and cross-machine lookup.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::child_kind::trim_opt;
use crate::diagnostics::redact_text;

// ============================================================================
// TurnThreadCards: Target Extraction & Cross-Machine Placement
// ============================================================================

/// Kind of GOAT tool call that spawned or messaged another thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoatThreadCallKind {
    Launch,
    CreateMany,
    SshLaunch,
    Task,
    Send,
}

/// How a turn interacted with a target thread card (`Launch` outranks `Send`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnThreadCardVia {
    Launch,
    Send,
}

/// Minimal turn item input for `TurnThreadCards` target extraction (`turnThreadTargets.ts`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnThreadItemInput {
    pub run_id: Option<String>,
    pub item_id: String,
    pub item_type: String,
    pub status: Option<String>,
    pub tool_name: Option<String>,
    pub input_json: Option<String>,
    /// The output, or the stored `outputMeta` when the output was left out (`output_omitted`).
    pub output_json: Option<String>,
    pub output_omitted: bool,
    pub target_thread_id: Option<String>,
    pub title: Option<String>,
    /// `thread_created`: the item's `targetModel`.
    pub target_model: Option<String>,
    /// `thread_created`: the item's `targetProviderInstanceId`.
    pub target_provider_instance_id: Option<String>,
    /// `thread_created`: `targetMachine.name`, when the thread runs on another machine.
    pub target_machine_name: Option<String>,
    /// `thread_created`: `targetMachine.nodeId`, or `targetPeerNodeId`.
    pub target_machine_node_id: Option<String>,
    /// `thread_created`: how it was launched. `delegate_task` makes it a subagent.
    pub launched_via: Option<String>,
}

/// Deduplicated target thread card attached to a run's answer (`TurnThreadCards`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnThreadTarget {
    pub run_id: String,
    pub thread_id: String,
    pub title: Option<String>,
    pub via: TurnThreadCardVia,
    pub call_kind: Option<GoatThreadCallKind>,
    pub is_subagent: bool,
    pub host: Option<String>,
    pub node_id: Option<String>,
    pub placed: bool,
    /// Originating item ID when `!placed` (caller can hydrate kept output via `get_turn_item`).
    pub source_item_id: Option<String>,
    /// Model the thread was started with, as the result or the call names it.
    pub model_label: Option<String>,
    /// Provider instance the thread was started on.
    pub provider_label: Option<String>,
    /// The bot whose own chat a message reached.
    #[serde(default)]
    pub target_bot_id: Option<String>,
    /// That bot's name when the message was sent.
    #[serde(default)]
    pub target_bot_name: Option<String>,
    /// The thread is a bot's own chat. A thread a bot only started is not one.
    #[serde(default)]
    pub target_is_bot: bool,
    /// The latest message this run sent there, on one line of at most
    /// [goat2_contracts::MESSAGE_PREVIEW_MAX_CHARS] characters.
    #[serde(default)]
    pub message_preview: Option<String>,
}

/// Machine entry in the fleet for `TurnThreadCards` placement resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownMachineEntry {
    pub node_id: String,
    pub name: String,
}

/// Resolved card placement for a [`TurnThreadTarget`] (`turnThreadCards.logic.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnThreadCardLookup {
    /// Raw thread ID (when local) or machine-scoped thread key (`nodeId::threadId` when remote).
    pub thread_id: String,
    pub machine_node_id: Option<String>,
    pub machine_name: Option<String>,
    /// True when the host label matches >1 machine (fail closed).
    pub ambiguous: bool,
    /// Non-empty host label that matched no known machine.
    pub unknown_host: Option<String>,
}

/// An object, or the JSON text of one, as some engines record a call's arguments.
fn as_object(value: Option<&Value>) -> Option<Map<String, Value>> {
    match value? {
        Value::Object(map) => Some(map.clone()),
        Value::String(text) => serde_json::from_str(text).ok(),
        _ => None,
    }
}

type JsonObject = Map<String, Value>;

fn child<'a>(object: &'a JsonObject, key: &str) -> Option<&'a JsonObject> {
    object.get(key).and_then(Value::as_object)
}

fn text_at(object: Option<&JsonObject>, key: &str) -> Option<String> {
    trim_opt(object?.get(key).and_then(Value::as_str)).map(str::to_owned)
}

/// The model a result record or a call's arguments name.
fn model_of(object: &JsonObject) -> Option<String> {
    text_at(Some(object), "model")
        .or_else(|| text_at(child(object, "modelSelection"), "model"))
        .or_else(|| text_at(child(object, "target"), "model"))
}

/// The provider instance a result record or a call's arguments name.
fn provider_of(object: &JsonObject) -> Option<String> {
    let nested = |key: &str| {
        let selection = child(object, key);
        text_at(selection, "providerInstanceId").or_else(|| text_at(selection, "instanceId"))
    };
    text_at(Some(object), "providerInstanceId")
        .or_else(|| nested("modelSelection"))
        .or_else(|| nested("target"))
        .or_else(|| text_at(Some(object), "provider"))
}

fn unwrap_tool_result(val: &Value, depth: u8) -> Option<Value> {
    if depth > 4 {
        return None;
    }
    match val {
        Value::String(s) => {
            let parsed: Value = serde_json::from_str(s).ok()?;
            unwrap_tool_result(&parsed, depth + 1)
        }
        Value::Object(map) => {
            if let Some(sc) = map.get("structuredContent")
                && sc.is_object()
            {
                return unwrap_tool_result(sc, depth + 1);
            }
            if map.get("status").and_then(Value::as_str) == Some("ok")
                && let Some(inner) = map.get("value")
            {
                return unwrap_tool_result(inner, depth + 1);
            }
            if let Some(Value::Array(content)) = map.get("content") {
                return content
                    .first()
                    .and_then(|first| first.get("text"))
                    .and_then(|t| unwrap_tool_result(t, depth + 1));
            }
            Some(val.clone())
        }
        _ => Some(val.clone()),
    }
}

fn normalize_tool_name(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    for prefix in [
        "mcp__goat__",
        "mcp_goat_",
        "mcp__goat-direct__",
        "mcp__goat_direct__",
        "mcp__goatdirect__",
        "mcp__t3-code__",
        "mcp__t3_code__",
        "mcp__t3code__",
        "goat__",
        "goat:",
        "goat.",
        "goat/",
        "goat-direct:",
        "goat_direct:",
        "goatdirect:",
        "t3-code:",
        "t3_code:",
        "t3code:",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.to_owned();
        }
    }
    // OpenCode 2 per-thread dynamic MCP server names: `goat-<threadId>_<tool>` /
    // `t3-code-<threadId>_<tool>`. Thread IDs can contain `_`, so match the longest known suffix
    // preceded by `_` with a non-empty thread id (`goatMcpToolPresentationBase.ts:926-933`).
    const KNOWN_SUFFIXES: &[&str] = &[
        "goat_create_threads",
        "goat_delegate_task",
        "goat_thread_start",
        "thread_create_many",
        "ssh_thread_launch",
        "thread_start",
        "thread.start",
        "goat_thread_create_many",
        "goat_ssh_thread_launch",
        "t3_ssh_thread_launch",
        "goat_thread_launch",
        "t3_thread_launch",
        "goat_thread_send",
        "t3_thread_send",
        "goat_task_create",
        "ssh.thread_launch",
        "thread.create_many",
        "create_threads",
        "thread_launch",
        "thread.launch",
        "delegate_task",
        "thread_send",
        "thread.send",
        "task_create",
        "task.create",
        "goat_call",
        "call",
    ];
    for dyn_prefix in ["goat-", "t3-code-"] {
        if let Some(rest) = trimmed.strip_prefix(dyn_prefix) {
            let mut best: Option<&str> = None;
            for &suffix in KNOWN_SUFFIXES {
                if let Some(prefix_before) = rest.strip_suffix(suffix)
                    && let Some(tid) = prefix_before.strip_suffix('_')
                    && !tid.is_empty()
                    && best.is_none_or(|prev| suffix.len() > prev.len())
                {
                    best = Some(suffix);
                }
            }
            if let Some(matched) = best {
                return matched.to_owned();
            }
        }
    }
    trimmed
}

fn resolve_call_kind(
    raw_tool_name: &str,
    input_val: Option<&Value>,
) -> Option<(GoatThreadCallKind, Option<Value>)> {
    let norm = normalize_tool_name(raw_tool_name);
    if norm == "goat_call" || norm == "call" {
        let obj = input_val?.as_object()?;
        let target_name = obj
            .get("path")
            .or_else(|| obj.get("name"))
            .or_else(|| obj.get("tool"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_owned())
            .or_else(|| {
                let resource = obj.get("resource").and_then(Value::as_str)?.trim();
                let verb = obj.get("verb").and_then(Value::as_str)?.trim();
                (!resource.is_empty() && !verb.is_empty()).then(|| format!("{resource}.{verb}"))
            })?;
        let args = obj
            .get("args")
            .or_else(|| obj.get("arguments"))
            .or_else(|| obj.get("input"))
            .cloned();
        return resolve_call_kind(&target_name, args.as_ref()).map(|(k, _)| (k, args));
    }
    let kind = match norm.as_str() {
        "goat_thread_launch" | "t3_thread_launch" | "thread.launch" | "thread_launch" => {
            GoatThreadCallKind::Launch
        }
        "create_threads"
        | "goat_create_threads"
        | "goat_thread_create_many"
        | "thread_create_many"
        | "thread.create_many" => GoatThreadCallKind::CreateMany,
        "goat_ssh_thread_launch"
        | "t3_ssh_thread_launch"
        | "ssh_thread_launch"
        | "ssh.thread_launch" => GoatThreadCallKind::SshLaunch,
        "delegate_task" | "goat_delegate_task" | "goat_task_create" | "task.create"
        | "task_create" | "goat_thread_start" | "thread.start" | "thread_start" => {
            GoatThreadCallKind::Task
        }
        "goat_thread_send" | "t3_thread_send" | "thread.send" | "thread_send" => {
            GoatThreadCallKind::Send
        }
        _ => return None,
    };
    Some((kind, input_val.cloned()))
}

pub(super) struct CalledThread {
    pub(super) thread_id: String,
    pub(super) host: Option<String>,
    pub(super) node_id: Option<String>,
    pub(super) title: Option<String>,
    /// The whole result, for a call that asked for no other machine, says the thread runs on this one.
    pub(super) is_here: bool,
    /// The title the result gives the thread, also for a send.
    pub(super) recorded_title: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    bot: SentBot,
    preview: Option<String>,
}

/// The bot a `thread.send` reached, as the stored row (`threadKind`, `botId`, `botName`) or the result
/// itself (`targetKind`, `targetBotId`, `targetBotName`) names it.
#[derive(Default)]
struct SentBot {
    id: Option<String>,
    name: Option<String>,
    is_bot: bool,
}

impl SentBot {
    fn read(record: &JsonObject, result: &JsonObject) -> Self {
        let field = |row: &str, own: &str| {
            text_at(Some(record), row)
                .or_else(|| text_at(Some(record), own))
                .or_else(|| text_at(Some(result), own))
        };
        let kind = field("threadKind", "targetKind");
        // A kind that says otherwise wins over a bot id: a bot's workers carry its id too.
        if kind.as_deref().is_some_and(|kind| kind != "bot") {
            return Self::default();
        }
        let id = field("botId", "targetBotId");
        let name = field("botName", "targetBotName");
        Self {
            is_bot: kind.is_some() || id.is_some(),
            id,
            name,
        }
    }
}

pub(super) struct ParsedCall {
    kind: GoatThreadCallKind,
    pub(super) threads: Vec<CalledThread>,
    placed: bool,
}

pub(super) fn read_goat_thread_call(item: &TurnThreadItemInput) -> Option<ParsedCall> {
    if item.item_type != "dynamic_tool" || item.status.as_deref() != Some("completed") {
        return None;
    }
    let raw_tool = item.tool_name.as_deref()?;
    let input_val: Option<Value> = item
        .input_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let (kind, args_val) = resolve_call_kind(raw_tool, input_val.as_ref())?;
    let output_raw: Value = item
        .output_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())?;
    let result = unwrap_tool_result(&output_raw, 0)?;
    let result = result.as_object()?;
    let records: Vec<&JsonObject> = match result.get("threads") {
        Some(Value::Array(rows)) => rows.iter().filter_map(Value::as_object).collect(),
        _ => vec![result],
    };
    let args = as_object(args_val.as_ref()).unwrap_or_default();
    // create_threads names each thread in its arguments. Rows pair up only when none was dropped.
    let requested: Vec<&JsonObject> = match args.get("threads") {
        Some(Value::Array(rows)) if rows.len() == records.len() => {
            rows.iter().filter_map(Value::as_object).collect()
        }
        _ => Vec::new(),
    };
    let requested = (requested.len() == records.len()).then_some(requested);

    let mut threads = Vec::new();
    for (row, &record) in records.iter().enumerate() {
        let started = child(record, "started");
        let node_id =
            text_at(Some(record), "peerNodeId").or_else(|| text_at(Some(result), "peerNodeId"));
        // A task's id is its thread's id, except on another machine or when it continues an earlier task.
        let task_is_thread = kind == GoatThreadCallKind::Task
            && node_id.is_none()
            && !args.contains_key("continueFrom");
        let Some(thread_id) = text_at(Some(record), "threadId")
            .or_else(|| text_at(child(record, "thread"), "threadId"))
            .or_else(|| text_at(Some(record), "childThreadId"))
            .or_else(|| text_at(started, "childThreadId"))
            .or_else(|| {
                task_is_thread
                    .then(|| text_at(Some(record), "taskId"))
                    .flatten()
            })
        else {
            continue;
        };
        // A local launch's result names this machine without a node id, so it carries no host.
        let host = (kind == GoatThreadCallKind::Send || node_id.is_some())
            .then(|| {
                text_at(Some(record), "host")
                    .or_else(|| text_at(Some(result), "host"))
                    .or_else(|| text_at(Some(&args), "host"))
                    .or_else(|| text_at(child(&args, "target"), "host"))
            })
            .flatten();
        let own_title = text_at(Some(record), "title").or_else(|| text_at(started, "title"));
        let title = match kind {
            GoatThreadCallKind::Send => None,
            _ if records.len() > 1 => own_title.clone(),
            _ => text_at(Some(&args), "title").or_else(|| own_title.clone()),
        };
        let (bot, preview) = if kind == GoatThreadCallKind::Send {
            // The host's preview has every registered secret removed, so it wins. A result from an
            // older host has none, and then the call's own text stands in when the engine kept it. Nothing has
            // checked that text for secrets yet, and a cut token can escape the rules, so redaction comes first.
            let preview = text_at(Some(record), "messagePreview")
                .or_else(|| text_at(Some(result), "messagePreview"))
                .or_else(|| {
                    text_at(Some(&args), "text")
                        .or_else(|| text_at(Some(&args), "message"))
                        .map(|text| redact_text(&text))
                })
                .and_then(|text| goat2_contracts::message_preview(&text));
            (SentBot::read(record, result), preview)
        } else {
            (SentBot::default(), None)
        };
        let asked_host =
            text_at(Some(&args), "host").or_else(|| text_at(child(&args, "target"), "host"));
        let is_here =
            !item.output_omitted && host.is_none() && node_id.is_none() && asked_host.is_none();
        let asked = requested.as_ref().map(|rows| rows[row]);
        let sources = [Some(record), started, asked, Some(&args)];
        threads.push(CalledThread {
            thread_id,
            host,
            node_id,
            title,
            is_here,
            recorded_title: own_title,
            model: sources.iter().flatten().find_map(|o| model_of(o)),
            provider: sources.iter().flatten().find_map(|o| provider_of(o)),
            bot,
            preview,
        });
    }
    (!threads.is_empty()).then_some(ParsedCall {
        kind,
        threads,
        placed: !item.output_omitted,
    })
}

/// Whether two mentions of one thread id are one card: yes, unless both name machines and the machines differ. A launch
/// that names no machine is the same thread as a launch in this run that names one.
fn same_target(existing: &TurnThreadTarget, next: &TurnThreadTarget) -> bool {
    if existing.thread_id != next.thread_id {
        return false;
    }
    let names_machine = |t: &TurnThreadTarget| t.host.is_some() || t.node_id.is_some();
    let nodes_differ = matches!((&existing.node_id, &next.node_id), (Some(a), Some(b)) if a != b);
    if existing.placed && next.placed {
        let both_launch =
            existing.via == TurnThreadCardVia::Launch && next.via == TurnThreadCardVia::Launch;
        let same_machine = existing.node_id == next.node_id
            && (existing.node_id.is_some() || existing.host == next.host);
        return same_machine || (both_launch && names_machine(existing) != names_machine(next));
    }
    if !existing.placed && !next.placed {
        return !nodes_differ;
    }
    let placed = if existing.placed { existing } else { next };
    placed.via == TurnThreadCardVia::Launch || !names_machine(placed)
}

fn merge_target(existing: &TurnThreadTarget, next: &TurnThreadTarget) -> TurnThreadTarget {
    let names_machine = |t: &TurnThreadTarget| t.host.is_some() || t.node_id.is_some();
    let placed_by = match (existing.placed, next.placed) {
        (true, true) if !names_machine(existing) => Some(next),
        (true, _) => Some(existing),
        (false, true) => Some(next),
        (false, false) => None,
    };
    // Until a whole result places the thread, whatever machine either mention names is the best label there is.
    let (host, node_id) = match placed_by {
        Some(by) => (by.host.clone(), by.node_id.clone()),
        None => (
            existing.host.clone().or_else(|| next.host.clone()),
            existing.node_id.clone().or_else(|| next.node_id.clone()),
        ),
    };
    let source_item_id = if placed_by.is_some() {
        None
    } else {
        existing
            .source_item_id
            .clone()
            .or_else(|| next.source_item_id.clone())
    };
    TurnThreadTarget {
        run_id: existing.run_id.clone(),
        thread_id: existing.thread_id.clone(),
        title: existing.title.clone().or_else(|| next.title.clone()),
        via: if existing.via == TurnThreadCardVia::Launch || next.via == TurnThreadCardVia::Launch {
            TurnThreadCardVia::Launch
        } else {
            TurnThreadCardVia::Send
        },
        call_kind: existing.call_kind.or(next.call_kind),
        is_subagent: existing.is_subagent || next.is_subagent,
        host,
        node_id,
        placed: placed_by.is_some(),
        source_item_id,
        model_label: existing
            .model_label
            .clone()
            .or_else(|| next.model_label.clone()),
        provider_label: existing
            .provider_label
            .clone()
            .or_else(|| next.provider_label.clone()),
        target_bot_id: existing
            .target_bot_id
            .clone()
            .or_else(|| next.target_bot_id.clone()),
        target_bot_name: existing
            .target_bot_name
            .clone()
            .or_else(|| next.target_bot_name.clone()),
        target_is_bot: existing.target_is_bot || next.target_is_bot,
        // Items come in timeline order, so the later message is the one the card shows.
        message_preview: next
            .message_preview
            .clone()
            .or_else(|| existing.message_preview.clone()),
    }
}

/// Extracts deduplicated `TurnThreadCards` targets in timeline order per run.
pub fn collect_turn_thread_targets(items: &[TurnThreadItemInput]) -> Vec<TurnThreadTarget> {
    collect_targets(items)
}

pub(super) fn collect_targets<'a>(
    items: impl IntoIterator<Item = &'a TurnThreadItemInput>,
) -> Vec<TurnThreadTarget> {
    let mut run_order: Vec<String> = Vec::new();
    let mut by_run: HashMap<String, Vec<TurnThreadTarget>> = HashMap::new();

    let mut push_target = |run_id: &str, candidate: TurnThreadTarget| {
        if !by_run.contains_key(run_id) {
            run_order.push(run_id.to_owned());
        }
        let list = by_run.entry(run_id.to_owned()).or_default();
        if let Some(pos) = list.iter().position(|e| same_target(e, &candidate)) {
            list[pos] = merge_target(&list[pos], &candidate);
        } else {
            list.push(candidate);
        }
    };

    for item in items {
        let Some(run_id) = trim_opt(item.run_id.as_deref()) else {
            continue;
        };
        if item.item_type == "thread_created" {
            if let Some(tid) = trim_opt(item.target_thread_id.as_deref()) {
                let owned = |value: &Option<String>| trim_opt(value.as_deref()).map(str::to_owned);
                let host = owned(&item.target_machine_name);
                let node_id = owned(&item.target_machine_node_id);
                push_target(
                    run_id,
                    TurnThreadTarget {
                        run_id: run_id.to_owned(),
                        thread_id: tid.to_owned(),
                        title: trim_opt(item.title.as_deref()).map(str::to_owned),
                        via: TurnThreadCardVia::Launch,
                        call_kind: None,
                        is_subagent: item.launched_via.as_deref().map(str::trim)
                            == Some("delegate_task"),
                        placed: host.is_some() || node_id.is_some(),
                        host,
                        node_id,
                        source_item_id: None,
                        model_label: owned(&item.target_model),
                        provider_label: owned(&item.target_provider_instance_id),
                        target_bot_id: None,
                        target_bot_name: None,
                        target_is_bot: false,
                        message_preview: None,
                    },
                );
            }
            continue;
        }
        let Some(call) = read_goat_thread_call(item) else {
            continue;
        };
        for thread in call.threads {
            push_target(
                run_id,
                TurnThreadTarget {
                    run_id: run_id.to_owned(),
                    thread_id: thread.thread_id,
                    title: thread.title,
                    via: if call.kind == GoatThreadCallKind::Send {
                        TurnThreadCardVia::Send
                    } else {
                        TurnThreadCardVia::Launch
                    },
                    call_kind: Some(call.kind),
                    is_subagent: call.kind == GoatThreadCallKind::Task,
                    host: thread.host,
                    node_id: thread.node_id,
                    placed: call.placed,
                    source_item_id: if call.placed {
                        None
                    } else {
                        Some(item.item_id.clone())
                    },
                    model_label: thread.model,
                    provider_label: thread.provider,
                    target_bot_id: thread.bot.id,
                    target_bot_name: thread.bot.name,
                    target_is_bot: thread.bot.is_bot,
                    message_preview: thread.preview,
                },
            );
        }
    }

    let mut out = Vec::new();
    for run_id in run_order {
        if let Some(list) = by_run.remove(&run_id) {
            out.extend(list);
        }
    }
    out
}

/// Extracts the concrete `(host, node_id)` machine placement from a lazy-hydrated `get_turn_item`
/// output (`keptResultPlace` in `turnThreadTargets.ts`).
pub fn kept_turn_thread_result_place(
    thread_id: &str,
    item: &TurnThreadItemInput,
) -> Option<(Option<String>, Option<String>)> {
    let call = read_goat_thread_call(item)?;
    if !call.placed {
        return None;
    }
    let thread = call
        .threads
        .into_iter()
        .find(|t| t.thread_id == thread_id)?;
    Some((thread.host, thread.node_id))
}

/// Resolves which machine & store thread key a [`TurnThreadTarget`] names (`lookupMobileTurnThread`
/// / `lookupTurnThreadCard`): exact `node_id` -> unique case-insensitive machine name -> fail closed
/// (`ambiguous: true`) when duplicate machine names collide.
pub fn lookup_turn_thread_card_place(
    thread_id: &str,
    host: Option<&str>,
    node_id: Option<&str>,
    local_node_id: Option<&str>,
    known_machines: &[KnownMachineEntry],
    context_node_id: Option<&str>,
) -> TurnThreadCardLookup {
    let local_node = trim_opt(local_node_id);
    let find_by_node = |nid: &str| -> KnownMachineEntry {
        known_machines
            .iter()
            .find(|m| m.node_id == nid)
            .cloned()
            .unwrap_or_else(|| KnownMachineEntry {
                node_id: nid.to_owned(),
                name: trim_opt(host).unwrap_or(nid).to_owned(),
            })
    };
    let on_machine = |machine: Option<KnownMachineEntry>| -> TurnThreadCardLookup {
        match machine {
            None => TurnThreadCardLookup {
                thread_id: thread_id.to_owned(),
                machine_node_id: None,
                machine_name: None,
                ambiguous: false,
                unknown_host: None,
            },
            Some(m) if local_node == Some(m.node_id.as_str()) => TurnThreadCardLookup {
                thread_id: thread_id.to_owned(),
                machine_node_id: None,
                machine_name: None,
                ambiguous: false,
                unknown_host: None,
            },
            Some(m) => TurnThreadCardLookup {
                thread_id: crate::indexes::encode_remote_machine_thread_id(&m.node_id, thread_id),
                machine_node_id: Some(m.node_id),
                machine_name: Some(m.name),
                ambiguous: false,
                unknown_host: None,
            },
        }
    };

    let clean_host = trim_opt(host);
    let clean_node = trim_opt(node_id);
    let wanted_lower = clean_host.map(str::to_ascii_lowercase);
    let named: Vec<&KnownMachineEntry> = match wanted_lower.as_deref() {
        Some(w) => known_machines
            .iter()
            .filter(|m| m.name.trim().to_ascii_lowercase() == w)
            .collect(),
        None => Vec::new(),
    };

    if let Some(nid) = clean_node {
        if local_node == Some(nid) {
            return on_machine(None);
        }
        if let Some(exact) = known_machines.iter().find(|m| m.node_id == nid) {
            return on_machine(Some(exact.clone()));
        }
        if named.len() == 1 {
            return on_machine(Some(named[0].clone()));
        }
        if named.len() > 1 {
            return TurnThreadCardLookup {
                thread_id: thread_id.to_owned(),
                machine_node_id: None,
                machine_name: None,
                ambiguous: true,
                unknown_host: None,
            };
        }
        return on_machine(Some(find_by_node(nid)));
    }

    if let Some(h) = clean_host {
        if local_node == Some(h) {
            return on_machine(None);
        }
        if let Some(exact) = known_machines.iter().find(|m| m.node_id == h) {
            return on_machine(Some(exact.clone()));
        }
        if named.len() == 1 {
            return on_machine(Some(named[0].clone()));
        }
        if named.len() > 1 {
            return TurnThreadCardLookup {
                thread_id: thread_id.to_owned(),
                machine_node_id: None,
                machine_name: None,
                ambiguous: true,
                unknown_host: None,
            };
        }
        return TurnThreadCardLookup {
            thread_id: thread_id.to_owned(),
            machine_node_id: None,
            machine_name: None,
            ambiguous: false,
            unknown_host: Some(h.to_owned()),
        };
    }

    // No host or node_id: resolves on the timeline's own machine (`context_node_id` if relayed).
    match trim_opt(context_node_id) {
        Some(ctx_nid) => on_machine(Some(find_by_node(ctx_nid))),
        None => on_machine(None),
    }
}
