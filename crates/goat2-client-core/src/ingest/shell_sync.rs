//! `read_page` log-line metadata hydration and shell card synchronization (`Wave 19-R / R-19B`).
//!
//! When a remote subthread is opened without a cached `ThreadCard` in `CardIndexes`, scanning
//! `thread.created`, `thread.changed`, `provider.switched`, `checkpoint`, and fallback
//! `run.accepted` (`actualExecution`) lines in `read_page` recovers the real title, owning
//! `machine_node_id`, `provider_instance_id`, `model_id`, `model_options`, and workspace paths —
//! structurally preventing `"Thread"` + Hub-name + `"Pi default"` fallback drift.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::indexes::{CardIndexes, ResolvedCardMetadata, ShellCardRecord};
use crate::ingest::parser_cards::{
    CardModelOption, FallbackExecution, ParsedCardMetadata, SYNTHETIC_HYDRATED_MARKER,
    clean_display_name, clean_host_node_id, clean_text, extract_actual_execution,
    normalize_thread_lookup_key, parse_card_metadata_value, parse_model_options_value,
    resolve_effective_cwd,
};

/// Maximum `read_page` JSON payload accepted for hydration (16 MiB).
pub const MAX_READ_PAGE_JSON_BYTES: usize = 16 * 1024 * 1024;

/// Maximum log lines scanned from a single `read_page` response.
pub const MAX_READ_PAGE_LINES: usize = 10_000;

/// Errors raised while hydrating thread metadata from a `read_page` JSON payload.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReadPageHydrationError {
    #[error("read_page payload exceeds {MAX_READ_PAGE_JSON_BYTES} byte limit")]
    PayloadTooLarge,
    #[error("invalid read_page JSON: {reason}")]
    InvalidJson { reason: String },
    #[error("missing thread identifier for read_page hydration")]
    MissingThreadId,
}

/// Complete hydrated thread metadata produced from `read_page` log lines (optionally merged with
/// an existing cached card or prior pagination page).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HydratedThreadMetadata {
    pub machine_node_id: Option<String>,
    pub machine_display_name: Option<String>,
    pub raw_thread_id: String,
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
    pub title_seq: Option<u64>,
    pub engine_seq: Option<u64>,
    pub mode_seq: Option<u64>,
    pub workspace_seq: Option<u64>,
    pub highest_line_seq: Option<u64>,
    pub hydrated_from_read_page: bool,
    pub has_authoritative_card: bool,
}

impl HydratedThreadMetadata {
    /// Seeds a [`HydratedThreadMetadata`] baseline from a [`ResolvedCardMetadata`], using
    /// `card.applied_seq` (per-thread log seq — NEVER global `card_seq`) for seq-monotonic merges.
    pub fn from_resolved_card(card: &ResolvedCardMetadata) -> Self {
        let log_seq = card.applied_seq.filter(|&s| s > 0);
        let has_engine = card.model_id.is_some() || card.provider_instance_id.is_some();
        let has_mode = card.interaction_mode.is_some() || card.runtime_mode.is_some();
        let has_ws = card.workspace_cwd.is_some()
            || card.workspace_root.is_some()
            || card.worktree_path.is_some();
        Self {
            machine_node_id: Some(card.node_id.clone()),
            machine_display_name: card.machine_display_name.clone(),
            raw_thread_id: card.raw_thread_id.clone(),
            title: card.title.clone(),
            project_id: card.project_id.clone(),
            parent_thread_id: card.parent_thread_id.clone(),
            workspace_cwd: card.workspace_cwd.clone(),
            workspace_root: card.workspace_root.clone(),
            worktree_path: card.worktree_path.clone(),
            branch: card.branch.clone(),
            provider_instance_id: card.provider_instance_id.clone(),
            model_id: card.model_id.clone(),
            model_options: card.model_options.clone(),
            interaction_mode: card.interaction_mode.clone(),
            runtime_mode: card.runtime_mode.clone(),
            title_seq: card.title.as_ref().and(log_seq),
            engine_seq: has_engine.then_some(log_seq).flatten(),
            mode_seq: has_mode.then_some(log_seq).flatten(),
            workspace_seq: has_ws.then_some(log_seq).flatten(),
            highest_line_seq: log_seq,
            hydrated_from_read_page: card.is_synthetic,
            has_authoritative_card: !card.is_synthetic,
        }
    }
}

/// Extracts and hydrates thread metadata from a `read_page` JSON payload, optionally merging on
/// top of an existing cached card (`existing_card`) with per-field seq-monotonic precedence.
///
/// Accepts direct `HostFrame::Page` JSON (`{ type: "page", machine, threadId, lines }`),
/// unwrapped RPC results (`{ lines, ... }`), or envelope-wrapped `{ page | result | value }`.
pub fn hydrate_thread_metadata_from_read_page(
    raw_read_page_json: &str,
    requested_node_id: Option<&str>,
    requested_thread_id: &str,
    existing_card: Option<&ResolvedCardMetadata>,
    machine_names: &BTreeMap<String, String>,
) -> Result<HydratedThreadMetadata, ReadPageHydrationError> {
    if raw_read_page_json.len() > MAX_READ_PAGE_JSON_BYTES {
        return Err(ReadPageHydrationError::PayloadTooLarge);
    }

    let root_value: Value = serde_json::from_str(raw_read_page_json).map_err(|_| {
        ReadPageHydrationError::InvalidJson {
            reason: "malformed JSON payload".into(),
        }
    })?;
    let page_obj =
        unwrap_page_object(&root_value).ok_or_else(|| ReadPageHydrationError::InvalidJson {
            reason: "expected read_page JSON object".into(),
        })?;

    let page_machine = page_obj.get("machine").and_then(Value::as_object);
    let page_machine_node =
        page_machine.and_then(|m| clean_host_node_id(m.get("nodeId").and_then(Value::as_str)));
    let page_machine_name =
        page_machine.and_then(|m| clean_display_name(m.get("name").and_then(Value::as_str)));

    let page_tid_raw = page_obj.get("threadId").and_then(Value::as_str);
    let normalized_req = normalize_thread_lookup_key(requested_node_id, requested_thread_id);
    let normalized_page =
        page_tid_raw.and_then(|tid| normalize_thread_lookup_key(page_machine_node.as_deref(), tid));

    let raw_thread_id = normalized_page
        .as_ref()
        .map(|k| k.raw_thread_id.clone())
        .or_else(|| normalized_req.as_ref().map(|k| k.raw_thread_id.clone()))
        .or_else(|| existing_card.map(|c| c.raw_thread_id.clone()))
        .ok_or(ReadPageHydrationError::MissingThreadId)?;

    let mut page_hydration = HydratedThreadMetadata {
        raw_thread_id,
        ..HydratedThreadMetadata::default()
    };

    // High-confidence machine origin from page.machine or decoded `goat2-remote:` thread ID.
    // Lower-confidence caller `requested_node_id` (often Hub) is applied ONLY after inspecting
    // inline `card`, `checkpoint` lines, and `run.accepted.actualExecution.machine`.
    let decoded_remote_node = normalized_page
        .as_ref()
        .filter(|k| k.decoded_remote)
        .and_then(|k| k.node_id.clone())
        .or_else(|| {
            normalized_req
                .as_ref()
                .filter(|k| k.decoded_remote)
                .and_then(|k| k.node_id.clone())
        });
    let explicit_req_node = normalized_req
        .as_ref()
        .and_then(|k| k.node_id.as_deref())
        .and_then(|id| clean_host_node_id(Some(id)));
    let existing_node = existing_card.and_then(|c| clean_host_node_id(Some(&c.node_id)));

    page_hydration.machine_node_id = page_machine_node.or(decoded_remote_node);
    page_hydration.machine_display_name = page_machine_name;

    if let Some(inline_card) = page_obj.get("card").and_then(parse_card_metadata_value) {
        apply_parsed_card_at_seq(&mut page_hydration, &inline_card, inline_card.applied_seq);
    }

    if let Some(lines) = page_obj.get("lines").and_then(Value::as_array) {
        let mut indexed: Vec<(u64, usize, &Map<String, Value>)> = lines
            .iter()
            .take(MAX_READ_PAGE_LINES)
            .enumerate()
            .filter_map(|(idx, item)| {
                let obj = item.as_object()?;
                let seq = obj.get("seq").and_then(Value::as_u64).unwrap_or(0);
                Some((seq, idx, obj))
            })
            .collect();
        indexed.sort_by_key(|(seq, idx, _)| (*seq, *idx));

        let mut saw_explicit_provider_model = false;
        let mut fallback_actual: Option<(u64, FallbackExecution)> = None;

        for (seq, _, line) in indexed {
            if seq > 0 {
                page_hydration.highest_line_seq = Some(
                    page_hydration
                        .highest_line_seq
                        .map_or(seq, |prev| prev.max(seq)),
                );
            }
            let Some(line_type) = line.get("type").and_then(Value::as_str) else {
                continue;
            };
            match line_type {
                "thread.created" => {
                    saw_explicit_provider_model |=
                        apply_thread_created(&mut page_hydration, seq, line);
                }
                "thread.changed" => {
                    saw_explicit_provider_model |=
                        apply_thread_changed(&mut page_hydration, seq, line);
                }
                "provider.switched" => {
                    saw_explicit_provider_model |=
                        apply_provider_switched(&mut page_hydration, seq, line);
                }
                "checkpoint" => {
                    if let Some(card) = line.get("card").and_then(parse_card_metadata_value) {
                        saw_explicit_provider_model |=
                            apply_parsed_card_at_seq(&mut page_hydration, &card, non_zero(seq));
                    }
                }
                "run.accepted" => {
                    if let Some(exec) = extract_actual_execution(line) {
                        if page_hydration.machine_node_id.is_none()
                            && let Some(machine) = exec.machine_node_id.clone()
                        {
                            page_hydration.machine_node_id = Some(machine);
                            page_hydration.hydrated_from_read_page = true;
                        }
                        fallback_actual = Some((seq, exec));
                    }
                }
                _ => {}
            }
        }

        if !saw_explicit_provider_model && let Some((seq, exec)) = fallback_actual {
            apply_fallback_execution(&mut page_hydration, seq, exec);
        }
    }

    // Only fall back to caller's requested_node_id / existing_card.node_id if page/card/log lines
    // carried no stronger remote owning machine identity.
    if page_hydration.machine_node_id.is_none() {
        page_hydration.machine_node_id = explicit_req_node.or(existing_node);
    }

    resolve_display_name_from_map(&mut page_hydration, machine_names);

    match existing_card {
        Some(existing) => {
            let base = HydratedThreadMetadata::from_resolved_card(existing);
            let mut merged = merge_hydrated_thread_metadata(&base, &page_hydration);
            resolve_display_name_from_map(&mut merged, machine_names);
            Ok(merged)
        }
        None => Ok(page_hydration),
    }
}

/// Merges `incoming` hydration metadata into `current` using per-field seq monotonicity:
/// - Missing fields in `current` are ALWAYS backfilled by `incoming`.
/// - Present fields in `current` are overwritten ONLY when `incoming` carries a newer-or-equal
///   per-field seq (`title_seq`, `engine_seq`, `mode_seq`, `workspace_seq`), so older scroll-back
///   pages never clobber a newer rename, model switch, or mode toggle.
pub fn merge_hydrated_thread_metadata(
    current: &HydratedThreadMetadata,
    incoming: &HydratedThreadMetadata,
) -> HydratedThreadMetadata {
    let mut out = current.clone();
    if out.raw_thread_id.is_empty() && !incoming.raw_thread_id.is_empty() {
        out.raw_thread_id = incoming.raw_thread_id.clone();
    }
    if out.machine_node_id.is_none() && incoming.machine_node_id.is_some() {
        out.machine_node_id = incoming.machine_node_id.clone();
    }
    if out.machine_display_name.is_none() && incoming.machine_display_name.is_some() {
        out.machine_display_name = incoming.machine_display_name.clone();
    }
    if out.project_id.is_none() && incoming.project_id.is_some() {
        out.project_id = incoming.project_id.clone();
    }
    if out.parent_thread_id.is_none() && incoming.parent_thread_id.is_some() {
        out.parent_thread_id = incoming.parent_thread_id.clone();
    }

    if should_replace_field(
        out.title.is_some(),
        out.title_seq,
        incoming.title.is_some(),
        incoming.title_seq,
    ) {
        out.title = incoming.title.clone();
        out.title_seq = incoming.title_seq.or(out.title_seq);
    }

    let cur_engine = out.provider_instance_id.is_some() || out.model_id.is_some();
    let inc_engine = incoming.provider_instance_id.is_some() || incoming.model_id.is_some();
    if should_replace_field(cur_engine, out.engine_seq, inc_engine, incoming.engine_seq) {
        if incoming.provider_instance_id.is_some() {
            out.provider_instance_id = incoming.provider_instance_id.clone();
        }
        if incoming.model_id.is_some() {
            out.model_id = incoming.model_id.clone();
            out.model_options = incoming.model_options.clone();
        } else if !incoming.model_options.is_empty() && out.model_options.is_empty() {
            out.model_options = incoming.model_options.clone();
        }
        out.engine_seq = incoming.engine_seq.or(out.engine_seq);
    } else {
        if out.provider_instance_id.is_none() {
            out.provider_instance_id = incoming.provider_instance_id.clone();
        }
        if out.model_id.is_none() {
            out.model_id = incoming.model_id.clone();
        }
        if out.model_options.is_empty() && !incoming.model_options.is_empty() {
            out.model_options = incoming.model_options.clone();
        }
    }

    let cur_mode = out.interaction_mode.is_some() || out.runtime_mode.is_some();
    let inc_mode = incoming.interaction_mode.is_some() || incoming.runtime_mode.is_some();
    if should_replace_field(cur_mode, out.mode_seq, inc_mode, incoming.mode_seq) {
        if incoming.interaction_mode.is_some() {
            out.interaction_mode = incoming.interaction_mode.clone();
        }
        if incoming.runtime_mode.is_some() {
            out.runtime_mode = incoming.runtime_mode.clone();
        }
        out.mode_seq = incoming.mode_seq.or(out.mode_seq);
    } else {
        if out.interaction_mode.is_none() {
            out.interaction_mode = incoming.interaction_mode.clone();
        }
        if out.runtime_mode.is_none() {
            out.runtime_mode = incoming.runtime_mode.clone();
        }
    }

    let cur_ws =
        out.workspace_cwd.is_some() || out.workspace_root.is_some() || out.worktree_path.is_some();
    let inc_ws = incoming.workspace_cwd.is_some()
        || incoming.workspace_root.is_some()
        || incoming.worktree_path.is_some();
    if should_replace_field(cur_ws, out.workspace_seq, inc_ws, incoming.workspace_seq) {
        if incoming.workspace_cwd.is_some() {
            out.workspace_cwd = incoming.workspace_cwd.clone();
        }
        if incoming.workspace_root.is_some() {
            out.workspace_root = incoming.workspace_root.clone();
        }
        if incoming.worktree_path.is_some() {
            out.worktree_path = incoming.worktree_path.clone();
        }
        if incoming.branch.is_some() {
            out.branch = incoming.branch.clone();
        }
        out.workspace_seq = incoming.workspace_seq.or(out.workspace_seq);
    } else {
        if out.workspace_cwd.is_none() {
            out.workspace_cwd = incoming.workspace_cwd.clone();
        }
        if out.workspace_root.is_none() {
            out.workspace_root = incoming.workspace_root.clone();
        }
        if out.worktree_path.is_none() {
            out.worktree_path = incoming.worktree_path.clone();
        }
        if out.branch.is_none() {
            out.branch = incoming.branch.clone();
        }
    }

    out.highest_line_seq = match (out.highest_line_seq, incoming.highest_line_seq) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    out.hydrated_from_read_page = out.hydrated_from_read_page || incoming.hydrated_from_read_page;
    out.has_authoritative_card = out.has_authoritative_card || incoming.has_authoritative_card;
    out
}

/// Synthesizes a canonical [`ShellCardRecord`] from a [`HydratedThreadMetadata`] snapshot so a
/// remote subthread missing a cached card can be indexed under `(machine_node_id, raw_thread_id)`.
///
/// Sets `card_seq = 0`, marks `_hydratedFromReadPage: true` (so any real direct or Hub-relayed
/// card always outranks it), records `appliedSeq` from `highest_line_seq`, and omits
/// `machine.name` when `machine_display_name` is unknown so future catalog lookups are never
/// shadowed by a raw node ID.
pub fn synthesize_shell_card_record(
    hydrated: &HydratedThreadMetadata,
    updated_at_ms: i64,
) -> Option<ShellCardRecord> {
    let node_id = clean_host_node_id(hydrated.machine_node_id.as_deref())?;
    if hydrated.raw_thread_id.is_empty() {
        return None;
    }

    let mut payload = Map::new();
    payload.insert("id".into(), Value::String(hydrated.raw_thread_id.clone()));
    payload.insert(SYNTHETIC_HYDRATED_MARKER.into(), Value::Bool(true));
    if let Some(seq) = hydrated.highest_line_seq.filter(|&s| s > 0) {
        payload.insert("appliedSeq".into(), Value::from(seq));
    }
    if let Some(title) = &hydrated.title {
        payload.insert("title".into(), Value::String(title.clone()));
    }
    if let Some(project_id) = &hydrated.project_id {
        payload.insert("projectId".into(), Value::String(project_id.clone()));
    }
    if let Some(parent_id) = &hydrated.parent_thread_id {
        payload.insert("parent".into(), json!({ "threadId": parent_id }));
    }

    let mut machine_obj = Map::new();
    machine_obj.insert("nodeId".into(), Value::String(node_id.clone()));
    if let Some(display_name) = hydrated
        .machine_display_name
        .as_deref()
        .and_then(|n| clean_display_name(Some(n)))
    {
        machine_obj.insert("name".into(), Value::String(display_name));
    }
    payload.insert("machine".into(), Value::Object(machine_obj));

    if let Some(cwd) = &hydrated.workspace_cwd {
        payload.insert("effectiveCwd".into(), Value::String(cwd.clone()));
    }
    if hydrated.workspace_root.is_some()
        || hydrated.worktree_path.is_some()
        || hydrated.branch.is_some()
    {
        let mut ws = Map::new();
        if let Some(root) = &hydrated.workspace_root {
            ws.insert("root".into(), Value::String(root.clone()));
        }
        if let Some(wt) = &hydrated.worktree_path {
            ws.insert("worktreePath".into(), Value::String(wt.clone()));
        }
        if let Some(branch) = &hydrated.branch {
            ws.insert("branch".into(), Value::String(branch.clone()));
        }
        payload.insert("workspace".into(), Value::Object(ws));
    }
    if hydrated.provider_instance_id.is_some()
        || hydrated.model_id.is_some()
        || hydrated.runtime_mode.is_some()
        || hydrated.interaction_mode.is_some()
        || hydrated.workspace_cwd.is_some()
    {
        let mut engine = Map::new();
        if let Some(provider) = &hydrated.provider_instance_id {
            engine.insert("providerInstanceId".into(), Value::String(provider.clone()));
        }
        if let Some(cwd) = &hydrated.workspace_cwd {
            engine.insert("cwd".into(), Value::String(cwd.clone()));
        }
        if let Some(runtime_mode) = &hydrated.runtime_mode {
            engine.insert("runtimeMode".into(), Value::String(runtime_mode.clone()));
        }
        if let Some(interaction_mode) = &hydrated.interaction_mode {
            engine.insert(
                "interactionMode".into(),
                Value::String(interaction_mode.clone()),
            );
            payload.insert(
                "interactionMode".into(),
                Value::String(interaction_mode.clone()),
            );
        }
        if hydrated.model_id.is_some() || !hydrated.model_options.is_empty() {
            let mut sel = Map::new();
            if let Some(provider) = &hydrated.provider_instance_id {
                sel.insert("instanceId".into(), Value::String(provider.clone()));
            }
            if let Some(model) = &hydrated.model_id {
                sel.insert("model".into(), Value::String(model.clone()));
            }
            if !hydrated.model_options.is_empty() {
                let opts: Vec<Value> = hydrated
                    .model_options
                    .iter()
                    .map(|opt| {
                        let val = if opt.is_bool {
                            Value::Bool(opt.value == "true")
                        } else {
                            Value::String(opt.value.clone())
                        };
                        json!({ "id": opt.id, "value": val })
                    })
                    .collect();
                sel.insert("options".into(), Value::Array(opts));
            }
            engine.insert("modelSelection".into(), Value::Object(sel));
        }
        payload.insert("engine".into(), Value::Object(engine));
    }

    let payload_bytes = serde_json::to_vec(&Value::Object(payload)).ok()?;
    Some(ShellCardRecord {
        machine_id: node_id,
        thread_id: hydrated.raw_thread_id.clone(),
        project_id: hydrated.project_id.clone().unwrap_or_default(),
        parent_thread_id: hydrated.parent_thread_id.clone(),
        title: hydrated.title.clone().unwrap_or_default(),
        status: "idle".into(),
        running: false,
        needs_you: false,
        archived: false,
        updated_at_ms,
        card_seq: 0,
        payload: payload_bytes,
        launcher_key: None,
        is_root: hydrated.parent_thread_id.is_none(),
        priority_flags: 0,
    })
}

/// Applies an already-parsed `read_page` hydration into `indexes` atomically:
/// - Re-checks `indexes` under the resolved `(machine_node_id, raw_thread_id)` so an existing
///   authoritative card is NEVER overwritten (even if the caller originally queried with Hub's ID).
/// - Merges with any existing card (authoritative or prior synthetic).
/// - Upserts a synthesized `ShellCardRecord` ONLY when no authoritative card exists for the
///   resolved key.
pub fn reconcile_hydrated_into_index(
    indexes: &mut CardIndexes,
    hydrated: HydratedThreadMetadata,
    transport_environment_id: Option<&str>,
    machine_names: &BTreeMap<String, String>,
    updated_at_ms: i64,
) -> HydratedThreadMetadata {
    let existing = indexes.resolve_card_metadata(
        hydrated.machine_node_id.as_deref(),
        &hydrated.raw_thread_id,
        transport_environment_id,
        machine_names,
    );
    let mut final_meta = match &existing {
        Some(card) => {
            let base = HydratedThreadMetadata::from_resolved_card(card);
            merge_hydrated_thread_metadata(&base, &hydrated)
        }
        None => hydrated,
    };
    resolve_display_name_from_map(&mut final_meta, machine_names);

    let has_authoritative = existing.as_ref().is_some_and(|c| !c.is_synthetic);
    if !has_authoritative
        && final_meta.hydrated_from_read_page
        && let Some(record) = synthesize_shell_card_record(&final_meta, updated_at_ms)
    {
        indexes.upsert_shell_cards(vec![record]);
    }
    final_meta
}

/// Hydrates a `read_page` response and reconciles it into `indexes` without ever clobbering an
/// existing authoritative card.
pub fn hydrate_read_page_into_index(
    indexes: &mut CardIndexes,
    raw_read_page_json: &str,
    requested_node_id: Option<&str>,
    requested_thread_id: &str,
    transport_environment_id: Option<&str>,
    machine_names: &BTreeMap<String, String>,
    updated_at_ms: i64,
) -> Result<HydratedThreadMetadata, ReadPageHydrationError> {
    let hydrated = hydrate_thread_metadata_from_read_page(
        raw_read_page_json,
        requested_node_id,
        requested_thread_id,
        None,
        machine_names,
    )?;
    Ok(reconcile_hydrated_into_index(
        indexes,
        hydrated,
        transport_environment_id,
        machine_names,
        updated_at_ms,
    ))
}

fn unwrap_page_object(root: &Value) -> Option<&Map<String, Value>> {
    let obj = root.as_object()?;
    if obj.contains_key("lines") || obj.contains_key("threadId") || obj.contains_key("card") {
        return Some(obj);
    }
    for key in ["page", "result", "value"] {
        if let Some(nested) = obj.get(key).and_then(Value::as_object) {
            return Some(nested);
        }
    }
    Some(obj)
}

fn resolve_display_name_from_map(
    meta: &mut HydratedThreadMetadata,
    machine_names: &BTreeMap<String, String>,
) {
    if meta.machine_display_name.is_none()
        && let Some(node_id) = meta.machine_node_id.as_deref()
        && let Some(name) = machine_names
            .get(node_id)
            .and_then(|n| clean_display_name(Some(n)))
    {
        meta.machine_display_name = Some(name);
    }
}

fn apply_parsed_card_at_seq(
    out: &mut HydratedThreadMetadata,
    card: &ParsedCardMetadata,
    seq: Option<u64>,
) -> bool {
    let mut touched_any = false;
    let mut touched_provider_model = false;

    if out.machine_node_id.is_none()
        && let Some(node) = clean_host_node_id(card.machine_node_id.as_deref())
    {
        out.machine_node_id = Some(node);
        touched_any = true;
    }
    if out.machine_display_name.is_none() && card.machine_display_name.is_some() {
        out.machine_display_name = card.machine_display_name.clone();
        touched_any = true;
    }
    if let Some(title) = &card.title {
        out.title = Some(title.clone());
        out.title_seq = seq.or(out.title_seq);
        touched_any = true;
    }
    if let Some(project_id) = &card.project_id {
        out.project_id = Some(project_id.clone());
        touched_any = true;
    }
    if let Some(parent) = &card.parent_thread_id {
        out.parent_thread_id = Some(parent.clone());
        touched_any = true;
    }
    if card.workspace_cwd.is_some()
        || card.workspace_root.is_some()
        || card.worktree_path.is_some()
        || card.branch.is_some()
    {
        out.workspace_cwd = card.workspace_cwd.clone();
        out.workspace_root = card.workspace_root.clone();
        out.worktree_path = card.worktree_path.clone();
        out.branch = card.branch.clone();
        out.workspace_seq = seq.or(out.workspace_seq);
        touched_any = true;
    }
    if let Some(provider) = &card.provider_instance_id {
        out.provider_instance_id = Some(provider.clone());
        touched_provider_model = true;
    }
    if let Some(model) = &card.model_id {
        out.model_id = Some(model.clone());
        out.model_options = card.model_options.clone();
        touched_provider_model = true;
    } else if !card.model_options.is_empty() && out.model_options.is_empty() {
        out.model_options = card.model_options.clone();
        touched_any = true;
    }
    if touched_provider_model {
        out.engine_seq = seq.or(out.engine_seq);
        touched_any = true;
    }
    if card.interaction_mode.is_some() || card.runtime_mode.is_some() {
        if let Some(im) = &card.interaction_mode {
            out.interaction_mode = Some(im.clone());
        }
        if let Some(rm) = &card.runtime_mode {
            out.runtime_mode = Some(rm.clone());
        }
        out.mode_seq = seq.or(out.mode_seq);
        touched_any = true;
    }
    if touched_any {
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

fn apply_thread_created(
    out: &mut HydratedThreadMetadata,
    seq: u64,
    line: &Map<String, Value>,
) -> bool {
    let mut touched_any = false;
    let mut touched_provider_model = false;
    let mut touched_mode = false;

    if let Some(title) = clean_text(line.get("title").and_then(Value::as_str)) {
        out.title = Some(title);
        out.title_seq = non_zero(seq);
        touched_any = true;
    }
    if let Some(project_id) = clean_text(line.get("projectId").and_then(Value::as_str)) {
        out.project_id = Some(project_id);
        touched_any = true;
    }
    if let Some(parent_id) = line
        .get("parent")
        .and_then(Value::as_object)
        .and_then(|p| clean_text(p.get("threadId").and_then(Value::as_str)))
    {
        out.parent_thread_id = Some(parent_id);
        touched_any = true;
    }

    let ws_obj = line.get("workspace").and_then(Value::as_object);
    if let Some(workspace) = ws_obj {
        apply_workspace_fields(out, workspace);
        out.workspace_seq = non_zero(seq);
        touched_any = true;
    }

    let mut engine_cwd = None;
    if let Some(engine) = line.get("engine").and_then(Value::as_object) {
        engine_cwd = clean_text(engine.get("cwd").and_then(Value::as_str));
        if let Some(provider) = clean_text(engine.get("providerInstanceId").and_then(Value::as_str))
        {
            out.provider_instance_id = Some(provider);
            touched_provider_model = true;
        }
        if let Some(runtime_mode) = clean_text(engine.get("runtimeMode").and_then(Value::as_str)) {
            out.runtime_mode = Some(runtime_mode);
            touched_mode = true;
        }
        if let Some(interaction_mode) =
            clean_text(engine.get("interactionMode").and_then(Value::as_str))
        {
            out.interaction_mode = Some(interaction_mode);
            touched_mode = true;
        }
        if let Some(selection) = engine.get("modelSelection").and_then(Value::as_object)
            && apply_model_selection(out, selection)
        {
            touched_provider_model = true;
        }
    }

    if ws_obj.is_some() || engine_cwd.is_some() {
        out.workspace_cwd = resolve_effective_cwd(None, ws_obj, engine_cwd);
        out.workspace_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_provider_model {
        out.engine_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_mode {
        out.mode_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_any {
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

fn apply_thread_changed(
    out: &mut HydratedThreadMetadata,
    seq: u64,
    line: &Map<String, Value>,
) -> bool {
    let mut touched_any = false;
    let mut touched_provider_model = false;
    let mut touched_mode = false;

    if let Some(title) = clean_text(line.get("title").and_then(Value::as_str)) {
        out.title = Some(title);
        out.title_seq = non_zero(seq);
        touched_any = true;
    }
    if let Some(provider) = clean_text(line.get("providerInstanceId").and_then(Value::as_str)) {
        out.provider_instance_id = Some(provider);
        touched_provider_model = true;
    }
    if let Some(selection) = line.get("modelSelection").and_then(Value::as_object)
        && apply_model_selection(out, selection)
    {
        touched_provider_model = true;
    }
    if let Some(runtime_mode) = clean_text(line.get("runtimeMode").and_then(Value::as_str)) {
        out.runtime_mode = Some(runtime_mode);
        touched_mode = true;
    }
    if let Some(interaction_mode) = clean_text(line.get("interactionMode").and_then(Value::as_str))
    {
        out.interaction_mode = Some(interaction_mode);
        touched_mode = true;
    }
    if let Some(ws_val) = line.get("workspace") {
        if let Some(ws_obj) = ws_val.as_object() {
            apply_workspace_fields(out, ws_obj);
            out.workspace_cwd = resolve_effective_cwd(None, Some(ws_obj), None);
            out.workspace_seq = non_zero(seq);
            touched_any = true;
        } else if ws_val.is_null() {
            out.workspace_root = None;
            out.worktree_path = None;
            out.branch = None;
            out.workspace_seq = non_zero(seq);
            touched_any = true;
        }
    }
    if touched_provider_model {
        out.engine_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_mode {
        out.mode_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_any {
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

fn apply_provider_switched(
    out: &mut HydratedThreadMetadata,
    seq: u64,
    line: &Map<String, Value>,
) -> bool {
    let mut touched_provider_model = false;
    if let Some(provider) = clean_text(line.get("providerInstanceId").and_then(Value::as_str)) {
        out.provider_instance_id = Some(provider);
        touched_provider_model = true;
    }
    if let Some(selection) = line.get("modelSelection").and_then(Value::as_object)
        && apply_model_selection(out, selection)
    {
        touched_provider_model = true;
    }
    if touched_provider_model {
        out.engine_seq = non_zero(seq);
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

fn apply_fallback_execution(out: &mut HydratedThreadMetadata, seq: u64, exec: FallbackExecution) {
    let mut touched = false;
    if out.provider_instance_id.is_none() && exec.provider_instance_id.is_some() {
        out.provider_instance_id = exec.provider_instance_id;
        touched = true;
    }
    if out.model_id.is_none() && exec.model_id.is_some() {
        out.model_id = exec.model_id;
        touched = true;
    }
    if out.model_options.is_empty() && !exec.model_options.is_empty() {
        out.model_options = exec.model_options;
        touched = true;
    }
    if touched {
        if out.engine_seq.is_none() {
            out.engine_seq = non_zero(seq);
        }
        out.hydrated_from_read_page = true;
    }
}

fn apply_workspace_fields(out: &mut HydratedThreadMetadata, ws: &Map<String, Value>) {
    if let Some(root) = clean_text(ws.get("root").and_then(Value::as_str)) {
        out.workspace_root = Some(root);
    }
    if let Some(wt_val) = ws.get("worktreePath") {
        if wt_val.is_null() {
            out.worktree_path = None;
        } else if let Some(wt) = clean_text(wt_val.as_str()) {
            out.worktree_path = Some(wt);
        }
    }
    if let Some(br_val) = ws.get("branch") {
        if br_val.is_null() {
            out.branch = None;
        } else if let Some(branch) = clean_text(br_val.as_str()) {
            out.branch = Some(branch);
        }
    }
}

fn apply_model_selection(out: &mut HydratedThreadMetadata, selection: &Map<String, Value>) -> bool {
    let mut touched_provider_model = false;
    if let Some(instance) = clean_text(selection.get("instanceId").and_then(Value::as_str)) {
        out.provider_instance_id = Some(instance);
        touched_provider_model = true;
    }
    if let Some(model) = clean_text(selection.get("model").and_then(Value::as_str)) {
        out.model_id = Some(model);
        out.model_options = selection
            .get("options")
            .map(parse_model_options_value)
            .unwrap_or_default();
        touched_provider_model = true;
    } else if let Some(opts) = selection.get("options") {
        out.model_options = parse_model_options_value(opts);
    }
    touched_provider_model
}

fn non_zero(seq: u64) -> Option<u64> {
    (seq > 0).then_some(seq)
}

fn should_replace_field(
    current_present: bool,
    current_seq: Option<u64>,
    incoming_present: bool,
    incoming_seq: Option<u64>,
) -> bool {
    if !incoming_present {
        return false;
    }
    if !current_present {
        return true;
    }
    match (current_seq, incoming_seq) {
        (Some(cur), Some(inc)) => inc >= cur,
        (None, Some(_)) => true,
        _ => false,
    }
}
