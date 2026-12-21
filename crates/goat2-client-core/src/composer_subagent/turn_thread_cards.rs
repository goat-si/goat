//! `TurnThreadCards` target extraction, lazy `get_turn_item` placement, and cross-machine lookup.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::child_kind::trim_opt;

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnThreadItemInput {
    pub run_id: Option<String>,
    pub item_id: String,
    pub item_type: String,
    pub status: Option<String>,
    pub tool_name: Option<String>,
    pub input_json: Option<String>,
    pub output_json: Option<String>,
    pub output_omitted: bool,
    pub target_thread_id: Option<String>,
    pub title: Option<String>,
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

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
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
        "create_threads" | "goat_thread_create_many" | "thread.create_many" => {
            GoatThreadCallKind::CreateMany
        }
        "goat_ssh_thread_launch" | "t3_ssh_thread_launch" | "ssh.thread_launch" => {
            GoatThreadCallKind::SshLaunch
        }
        "delegate_task" | "goat_task_create" | "task.create" | "task_create" => {
            GoatThreadCallKind::Task
        }
        "goat_thread_send" | "t3_thread_send" | "thread.send" | "thread_send" => {
            GoatThreadCallKind::Send
        }
        _ => return None,
    };
    Some((kind, input_val.cloned()))
}

struct ParsedCall {
    kind: GoatThreadCallKind,
    thread_ids: Vec<String>,
    host: Option<String>,
    node_id: Option<String>,
    title: Option<String>,
    placed: bool,
}

fn read_goat_thread_call(item: &TurnThreadItemInput) -> Option<ParsedCall> {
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

    let records: Vec<&serde_json::Map<String, Value>> = match &result {
        Value::Object(map) => {
            if let Some(Value::Array(arr)) = map.get("threads") {
                arr.iter().filter_map(Value::as_object).collect()
            } else {
                vec![map]
            }
        }
        _ => Vec::new(),
    };

    let mut thread_ids = Vec::new();
    for rec in &records {
        let tid = non_empty_str(rec.get("threadId")).or_else(|| {
            rec.get("thread")
                .and_then(Value::as_object)
                .and_then(|t| non_empty_str(t.get("threadId")))
        });
        if let Some(id) = tid {
            thread_ids.push(id);
        }
    }
    if thread_ids.is_empty() {
        return None;
    }

    let first = records.first().copied();
    let node_id = first.and_then(|f| non_empty_str(f.get("peerNodeId")));
    let host = if kind == GoatThreadCallKind::Send || node_id.is_some() {
        first.and_then(|f| non_empty_str(f.get("host")))
    } else {
        None
    };
    let args_title = args_val
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|m| non_empty_str(m.get("title")));
    let first_title = first.and_then(|f| non_empty_str(f.get("title")));

    Some(ParsedCall {
        kind,
        thread_ids,
        host,
        node_id,
        title: args_title.or(first_title),
        placed: !item.output_omitted,
    })
}

fn same_target(existing: &TurnThreadTarget, next: &TurnThreadTarget) -> bool {
    if existing.thread_id != next.thread_id {
        return false;
    }
    if existing.placed && next.placed {
        return existing.host == next.host && existing.node_id == next.node_id;
    }
    if !existing.placed && !next.placed {
        return true;
    }
    let placed = if existing.placed { existing } else { next };
    placed.via == TurnThreadCardVia::Launch || (placed.host.is_none() && placed.node_id.is_none())
}

fn merge_target(existing: &TurnThreadTarget, next: &TurnThreadTarget) -> TurnThreadTarget {
    let placed_by = if existing.placed {
        Some(existing)
    } else if next.placed {
        Some(next)
    } else {
        None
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
        host: placed_by.unwrap_or(existing).host.clone(),
        node_id: placed_by.unwrap_or(existing).node_id.clone(),
        placed: placed_by.is_some(),
        source_item_id,
    }
}

/// Extracts deduplicated `TurnThreadCards` targets in timeline order per run.
pub fn collect_turn_thread_targets(items: &[TurnThreadItemInput]) -> Vec<TurnThreadTarget> {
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
                push_target(
                    run_id,
                    TurnThreadTarget {
                        run_id: run_id.to_owned(),
                        thread_id: tid.to_owned(),
                        title: trim_opt(item.title.as_deref()).map(str::to_owned),
                        via: TurnThreadCardVia::Launch,
                        call_kind: None,
                        is_subagent: false,
                        host: None,
                        node_id: None,
                        placed: false,
                        source_item_id: None,
                    },
                );
            }
            continue;
        }
        let Some(call) = read_goat_thread_call(item) else {
            continue;
        };
        let multi = call.thread_ids.len() > 1;
        for tid in call.thread_ids {
            let title = if call.kind == GoatThreadCallKind::Send || multi {
                None
            } else {
                call.title.clone()
            };
            push_target(
                run_id,
                TurnThreadTarget {
                    run_id: run_id.to_owned(),
                    thread_id: tid,
                    title,
                    via: if call.kind == GoatThreadCallKind::Send {
                        TurnThreadCardVia::Send
                    } else {
                        TurnThreadCardVia::Launch
                    },
                    call_kind: Some(call.kind),
                    is_subagent: call.kind == GoatThreadCallKind::Task,
                    host: call.host.clone(),
                    node_id: call.node_id.clone(),
                    placed: call.placed,
                    source_item_id: if call.placed {
                        None
                    } else {
                        Some(item.item_id.clone())
                    },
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
    if !call.placed || !call.thread_ids.iter().any(|id| id == thread_id) {
        return None;
    }
    Some((call.host, call.node_id))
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
