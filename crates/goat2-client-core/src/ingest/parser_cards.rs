//! Canonical `ThreadCard` JSON payload parsing and `(node_id, raw_thread_id)` key normalization.
//!
//! Extracts direct and Hub-relayed metadata (title, owning machine `nodeId`/`name`, workspace
//! `cwd`/`root`/`worktreePath`/`branch`, and engine `providerInstanceId`/`model`/`options`/modes)
//! without ever falling back to `"Thread"`, Hub display names, or `"Pi default"`.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::indexes::{ShellCardRecord, decode_remote_machine_thread_id, js_trim};
use crate::routing::is_valid_host_environment_id;

/// Maximum `ThreadCard` JSON payload size accepted for parsing (2 MiB).
pub const MAX_CARD_PAYLOAD_BYTES: usize = 2 * 1024 * 1024;

/// Maximum number of model options retained per thread card or log line.
pub const MAX_MODEL_OPTIONS: usize = 32;

/// Maximum UTF-8 byte length for extracted display strings (titles, paths, model IDs).
const MAX_FIELD_BYTES: usize = 4096;

/// One normalized option inside `ModelSelection.options` (e.g. `reasoningEffort = "xhigh"` or
/// `persistenceMode = true`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardModelOption {
    pub id: String,
    pub value: String,
    pub is_bool: bool,
}

/// Normalized `(node_id, raw_thread_id)` lookup key derived from raw, host-scoped (`env::tid`),
/// or remote-encoded (`goat2-remote:<enc(nodeId)>:<rawTid>`) inputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedThreadLookupKey {
    /// Owning machine's host `nodeId` (`None` when caller did not supply or encode one).
    pub node_id: Option<String>,
    /// Bare thread ID on the owning machine.
    pub raw_thread_id: String,
    /// `true` when `node_id` was decoded from a `goat2-remote:` composite thread ID.
    pub decoded_remote: bool,
}

/// Canonical metadata extracted from a wire `ThreadCard` JSON payload.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedCardMetadata {
    pub thread_id: Option<String>,
    pub machine_node_id: Option<String>,
    pub machine_display_name: Option<String>,
    pub title: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub workspace_cwd: Option<String>,
    pub workspace_root: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub provider_instance_id: Option<String>,
    pub model_id: Option<String>,
    pub model_options: Vec<CardModelOption>,
    pub interaction_mode: Option<String>,
    pub runtime_mode: Option<String>,
    /// `true` when the wire card carried a forwarding `machine` origin block.
    pub has_machine_origin: bool,
}

/// Normalizes `(node_id, thread_id)` from any client ID encoding:
/// - `goat2-remote:<encodeURIComponent(nodeId)>:<rawThreadId>` (takes precedence over any Hub
///   `node_id` mistakenly passed by the caller)
/// - `<envId>::goat2-remote:<encodeURIComponent(nodeId)>:<rawThreadId>`
/// - `<envId>::<rawThreadId>`
/// - bare `<rawThreadId>`
///
/// Returns `None` when the resulting `raw_thread_id` is empty.
pub fn normalize_thread_lookup_key(
    node_id: Option<&str>,
    thread_id: &str,
) -> Option<NormalizedThreadLookupKey> {
    let explicit_node = clean_ident(node_id);
    let trimmed_tid = js_trim(thread_id);
    if trimmed_tid.is_empty() || trimmed_tid.len() > MAX_FIELD_BYTES {
        return None;
    }

    if let Some(remote) = decode_remote_machine_thread_id(trimmed_tid) {
        let raw = js_trim(&remote.thread_id);
        let node = clean_ident(Some(&remote.node_id));
        if raw.is_empty() {
            return None;
        }
        return Some(NormalizedThreadLookupKey {
            node_id: node.or(explicit_node),
            raw_thread_id: raw.to_owned(),
            decoded_remote: true,
        });
    }

    if let Some((prefix, suffix)) = trimmed_tid.split_once("::") {
        let trimmed_prefix = clean_ident(Some(prefix));
        let trimmed_suffix = js_trim(suffix);
        if !trimmed_suffix.is_empty() {
            if let Some(remote) = decode_remote_machine_thread_id(trimmed_suffix) {
                let raw = js_trim(&remote.thread_id);
                let node = clean_ident(Some(&remote.node_id));
                if raw.is_empty() {
                    return None;
                }
                return Some(NormalizedThreadLookupKey {
                    node_id: node.or(explicit_node).or(trimmed_prefix),
                    raw_thread_id: raw.to_owned(),
                    decoded_remote: true,
                });
            }
            return Some(NormalizedThreadLookupKey {
                node_id: explicit_node.or(trimmed_prefix),
                raw_thread_id: trimmed_suffix.to_owned(),
                decoded_remote: false,
            });
        }
    }

    Some(NormalizedThreadLookupKey {
        node_id: explicit_node,
        raw_thread_id: trimmed_tid.to_owned(),
        decoded_remote: false,
    })
}

/// Parses wire `ThreadCard` JSON bytes into [`ParsedCardMetadata`].
/// Returns `None` when `payload` is empty, exceeds [`MAX_CARD_PAYLOAD_BYTES`], or is not a JSON
/// object.
pub fn parse_card_metadata_bytes(payload: &[u8]) -> Option<ParsedCardMetadata> {
    if payload.is_empty() || payload.len() > MAX_CARD_PAYLOAD_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(payload).ok()?;
    parse_card_metadata_value(&value)
}

/// Parses a wire `ThreadCard` JSON string into [`ParsedCardMetadata`].
pub fn parse_card_metadata_json(raw_json: &str) -> Option<ParsedCardMetadata> {
    parse_card_metadata_bytes(raw_json.as_bytes())
}

/// Extracts [`ParsedCardMetadata`] from a parsed wire `ThreadCard` JSON [`Value`].
pub fn parse_card_metadata_value(value: &Value) -> Option<ParsedCardMetadata> {
    let obj = value.as_object()?;
    let mut out = ParsedCardMetadata::default();

    if let Some(raw_id) = clean_text(obj.get("id").and_then(Value::as_str)) {
        if let Some(remote) = decode_remote_machine_thread_id(&raw_id) {
            out.thread_id = clean_text(Some(&remote.thread_id));
            if let Some(node) = clean_ident(Some(&remote.node_id)) {
                out.machine_node_id = Some(node);
                out.has_machine_origin = true;
            }
        } else {
            out.thread_id = Some(raw_id);
        }
    }

    if let Some(machine) = obj.get("machine").and_then(Value::as_object) {
        if let Some(node_id) = clean_ident(machine.get("nodeId").and_then(Value::as_str)) {
            out.machine_node_id = Some(node_id);
            out.has_machine_origin = true;
        }
        if let Some(name) = clean_display_name(machine.get("name").and_then(Value::as_str)) {
            out.machine_display_name = Some(name);
            out.has_machine_origin = true;
        }
    }

    out.title = clean_text(obj.get("title").and_then(Value::as_str));
    out.project_id = clean_text(obj.get("projectId").and_then(Value::as_str));
    out.parent_thread_id = obj
        .get("parent")
        .and_then(Value::as_object)
        .and_then(|parent| clean_text(parent.get("threadId").and_then(Value::as_str)));

    if let Some(workspace) = obj.get("workspace").and_then(Value::as_object) {
        out.workspace_root = clean_text(workspace.get("root").and_then(Value::as_str));
        out.worktree_path = clean_text(workspace.get("worktreePath").and_then(Value::as_str));
        out.branch = clean_text(workspace.get("branch").and_then(Value::as_str));
    }

    let effective_cwd = clean_text(obj.get("effectiveCwd").and_then(Value::as_str));
    let mut engine_cwd = None;

    if let Some(engine) = obj.get("engine").and_then(Value::as_object) {
        engine_cwd = clean_text(engine.get("cwd").and_then(Value::as_str));
        out.provider_instance_id =
            clean_text(engine.get("providerInstanceId").and_then(Value::as_str));
        out.runtime_mode = clean_text(engine.get("runtimeMode").and_then(Value::as_str));
        out.interaction_mode = clean_text(engine.get("interactionMode").and_then(Value::as_str));
        if let Some(selection) = engine.get("modelSelection").and_then(Value::as_object) {
            if out.provider_instance_id.is_none() {
                out.provider_instance_id =
                    clean_text(selection.get("instanceId").and_then(Value::as_str));
            }
            out.model_id = clean_text(selection.get("model").and_then(Value::as_str));
            if let Some(opts) = selection.get("options") {
                out.model_options = parse_model_options_value(opts);
            }
        }
    }

    // Top-level effective `interactionMode` (host-projected) takes precedence over `engine.interactionMode`.
    if let Some(top_mode) = clean_text(obj.get("interactionMode").and_then(Value::as_str)) {
        out.interaction_mode = Some(top_mode);
    }

    out.workspace_cwd = effective_cwd
        .or(engine_cwd)
        .or_else(|| out.worktree_path.clone())
        .or_else(|| out.workspace_root.clone());

    Some(out)
}

/// Parses `ModelSelection.options` (either the canonical array `[{ id, value }]` or a legacy/policy
/// object `{ id: value }`) into deduplicated, bounded [`CardModelOption`] entries.
pub fn parse_model_options_value(value: &Value) -> Vec<CardModelOption> {
    let mut out: Vec<CardModelOption> = Vec::new();
    match value {
        Value::Array(items) => {
            for item in items {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let Some(id) = clean_text(obj.get("id").and_then(Value::as_str)) else {
                    continue;
                };
                let Some((val_str, is_bool)) = parse_option_scalar(obj.get("value")) else {
                    continue;
                };
                upsert_option(&mut out, id, val_str, is_bool);
            }
        }
        Value::Object(map) => {
            for (raw_id, raw_val) in map {
                let Some(id) = clean_text(Some(raw_id.as_str())) else {
                    continue;
                };
                let Some((val_str, is_bool)) = parse_option_scalar(Some(raw_val)) else {
                    continue;
                };
                upsert_option(&mut out, id, val_str, is_bool);
            }
        }
        _ => {}
    }
    out
}

fn upsert_option(out: &mut Vec<CardModelOption>, id: String, value: String, is_bool: bool) {
    if let Some(existing) = out.iter_mut().find(|opt| opt.id == id) {
        existing.value = value;
        existing.is_bool = is_bool;
    } else if out.len() < MAX_MODEL_OPTIONS {
        out.push(CardModelOption { id, value, is_bool });
    }
}

fn parse_option_scalar(value: Option<&Value>) -> Option<(String, bool)> {
    match value? {
        Value::String(s) => clean_text(Some(s.as_str())).map(|v| (v, false)),
        Value::Bool(b) => Some((if *b { "true" } else { "false" }.to_owned(), true)),
        _ => None,
    }
}

pub(crate) fn clean_text(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    if trimmed.is_empty() || trimmed.len() > MAX_FIELD_BYTES {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(crate) fn clean_display_name(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > 256
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(crate) fn clean_ident(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(crate) fn clean_host_node_id(raw: Option<&str>) -> Option<String> {
    let trimmed = js_trim(raw?);
    is_valid_host_environment_id(trimmed).then(|| trimmed.to_owned())
}

/// Canonical metadata resolved for a `(node_id, raw_thread_id)` pair across direct and
/// Hub-relayed shell cards (direct always beats relayed; tie-breaks by `card_seq DESC`,
/// `updated_at_ms DESC`, `transport_environment_id ASC`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedCardMetadata {
    pub node_id: String,
    pub raw_thread_id: String,
    pub title: Option<String>,
    pub machine_display_name: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub workspace_cwd: Option<String>,
    pub workspace_root: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub provider_instance_id: Option<String>,
    pub model_id: Option<String>,
    pub model_options: Vec<CardModelOption>,
    pub interaction_mode: Option<String>,
    pub runtime_mode: Option<String>,
    pub is_relayed: bool,
    pub transport_environment_id: String,
    pub card_seq: u64,
    pub updated_at_ms: i64,
}

/// Deterministic candidate precedence: direct ALWAYS beats relayed, then higher `card_seq`,
/// newer `updated_at_ms`, and lexicographically smallest `transport_environment_id`.
pub(crate) fn is_better_card_candidate(
    cand: &ResolvedCardMetadata,
    prev: &ResolvedCardMetadata,
) -> bool {
    (
        !cand.is_relayed,
        cand.card_seq,
        cand.updated_at_ms,
        Reverse(cand.transport_environment_id.as_str()),
    ) > (
        !prev.is_relayed,
        prev.card_seq,
        prev.updated_at_ms,
        Reverse(prev.transport_environment_id.as_str()),
    )
}

/// Combines an indexed [`ShellCardRecord`] and its parsed wire payload into [`ResolvedCardMetadata`].
pub(crate) fn build_resolved_card_metadata(
    card: &ShellCardRecord,
    parsed: ParsedCardMetadata,
    resolved_node: String,
    raw_tid: &str,
    machine_names: &BTreeMap<String, String>,
) -> ResolvedCardMetadata {
    let is_relayed =
        parsed.has_machine_origin || card.thread_id != raw_tid || card.machine_id != resolved_node;
    let machine_display_name = parsed.machine_display_name.or_else(|| {
        machine_names
            .get(&resolved_node)
            .and_then(|n| clean_display_name(Some(n)))
    });
    ResolvedCardMetadata {
        node_id: resolved_node,
        raw_thread_id: raw_tid.to_owned(),
        title: parsed.title.or_else(|| clean_text(Some(&card.title))),
        machine_display_name,
        project_id: parsed
            .project_id
            .or_else(|| clean_text(Some(&card.project_id))),
        parent_thread_id: parsed.parent_thread_id.or_else(|| {
            card.parent_thread_id
                .as_deref()
                .and_then(|p| clean_text(Some(p)))
        }),
        workspace_cwd: parsed.workspace_cwd,
        workspace_root: parsed.workspace_root,
        worktree_path: parsed.worktree_path,
        branch: parsed.branch,
        provider_instance_id: parsed.provider_instance_id,
        model_id: parsed.model_id,
        model_options: parsed.model_options,
        interaction_mode: parsed.interaction_mode,
        runtime_mode: parsed.runtime_mode,
        is_relayed,
        transport_environment_id: card.machine_id.clone(),
        card_seq: card.card_seq,
        updated_at_ms: card.updated_at_ms,
    }
}
