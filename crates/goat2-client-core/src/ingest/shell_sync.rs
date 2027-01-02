//! `read_page` log-line metadata hydration and shell card synchronization (`Wave 19-R / R-19B`).
//!
//! When a remote subthread is opened without a cached `ThreadCard` in `CardIndexes`, scanning
//! `thread.created`, `thread.changed`, `provider.switched`, `checkpoint`, and fallback
//! `run.accepted` (`actualExecution`) lines in `read_page` recovers the real title, owning
//! `machine_node_id`, `provider_instance_id`, `model_id`, `model_options`, and workspace paths —
//! structurally preventing `"Thread"` + Hub-name + `"Pi default"` fallback drift.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::indexes::{CardIndexes, ResolvedCardMetadata, ShellCardRecord};
use crate::ingest::parser_cards::{
    CardModelOption, FallbackExecution, clean_display_name, clean_host_node_id,
    extract_actual_execution, normalize_thread_lookup_key, parse_card_metadata_value,
};
use crate::ingest::shell_sync_lines::{
    apply_fallback_execution, apply_parsed_card_at_seq, apply_provider_switched,
    apply_thread_changed, apply_thread_created, non_zero, unwrap_page_object,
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
    /// Seeds a [`HydratedThreadMetadata`] baseline from an owned [`ResolvedCardMetadata`] without
    /// cloning fields, using `card.applied_seq` (per-thread log seq — NEVER global `card_seq`).
    pub fn from_resolved_card_owned(card: ResolvedCardMetadata) -> Self {
        let log_seq = card.applied_seq.filter(|&s| s > 0);
        let has_engine = card.model_id.is_some() || card.provider_instance_id.is_some();
        let has_mode = card.interaction_mode.is_some() || card.runtime_mode.is_some();
        let has_ws = card.workspace_cwd.is_some()
            || card.workspace_root.is_some()
            || card.worktree_path.is_some();
        let title_seq = card.title.as_ref().and(log_seq);
        Self {
            machine_node_id: Some(card.node_id),
            machine_display_name: card.machine_display_name,
            raw_thread_id: card.raw_thread_id,
            title: card.title,
            project_id: card.project_id,
            parent_thread_id: card.parent_thread_id,
            workspace_cwd: card.workspace_cwd,
            workspace_root: card.workspace_root,
            worktree_path: card.worktree_path,
            branch: card.branch,
            provider_instance_id: card.provider_instance_id,
            model_id: card.model_id,
            model_options: card.model_options,
            interaction_mode: card.interaction_mode,
            runtime_mode: card.runtime_mode,
            title_seq,
            engine_seq: has_engine.then_some(log_seq).flatten(),
            mode_seq: has_mode.then_some(log_seq).flatten(),
            workspace_seq: has_ws.then_some(log_seq).flatten(),
            highest_line_seq: log_seq,
            hydrated_from_read_page: card.is_synthetic,
            has_authoritative_card: !card.is_synthetic,
        }
    }

    /// Seeds a [`HydratedThreadMetadata`] baseline from a [`ResolvedCardMetadata`], using
    /// `card.applied_seq` (per-thread log seq — NEVER global `card_seq`) for seq-monotonic merges.
    pub fn from_resolved_card(card: &ResolvedCardMetadata) -> Self {
        Self::from_resolved_card_owned(card.clone())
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
    let mut normalized_req = normalize_thread_lookup_key(requested_node_id, requested_thread_id);
    let mut normalized_page =
        page_tid_raw.and_then(|tid| normalize_thread_lookup_key(page_machine_node.as_deref(), tid));

    let raw_thread_id = normalized_page
        .as_mut()
        .map(|k| std::mem::take(&mut k.raw_thread_id))
        .or_else(|| {
            normalized_req
                .as_mut()
                .map(|k| std::mem::take(&mut k.raw_thread_id))
        })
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
        .as_mut()
        .filter(|k| k.decoded_remote)
        .and_then(|k| k.node_id.take())
        .or_else(|| {
            normalized_req
                .as_mut()
                .filter(|k| k.decoded_remote)
                .and_then(|k| k.node_id.take())
        });
    let explicit_req_node = normalized_req
        .as_ref()
        .and_then(|k| k.node_id.as_deref())
        .and_then(|id| clean_host_node_id(Some(id)));
    let existing_node = existing_card.and_then(|c| clean_host_node_id(Some(&c.node_id)));

    page_hydration.machine_node_id = page_machine_node.or(decoded_remote_node);
    page_hydration.machine_display_name = page_machine_name;

    if let Some(inline_card) = page_obj.get("card").and_then(parse_card_metadata_value) {
        let seq = inline_card.applied_seq;
        apply_parsed_card_at_seq(&mut page_hydration, inline_card, seq);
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
                            apply_parsed_card_at_seq(&mut page_hydration, card, non_zero(seq));
                    }
                }
                "run.accepted" => {
                    if let Some(mut exec) = extract_actual_execution(line) {
                        if page_hydration.machine_node_id.is_none()
                            && let Some(machine) = exec.machine_node_id.take()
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
            let mut merged = merge_hydrated_thread_metadata_owned(base, page_hydration);
            resolve_display_name_from_map(&mut merged, machine_names);
            Ok(merged)
        }
        None => Ok(page_hydration),
    }
}

/// Owned, zero-clone variant of [`merge_hydrated_thread_metadata`].
pub fn merge_hydrated_thread_metadata_owned(
    mut out: HydratedThreadMetadata,
    incoming: HydratedThreadMetadata,
) -> HydratedThreadMetadata {
    if out.raw_thread_id.is_empty() && !incoming.raw_thread_id.is_empty() {
        out.raw_thread_id = incoming.raw_thread_id;
    }
    if out.machine_node_id.is_none() {
        out.machine_node_id = incoming.machine_node_id;
    }
    if out.machine_display_name.is_none() {
        out.machine_display_name = incoming.machine_display_name;
    }
    if out.project_id.is_none() {
        out.project_id = incoming.project_id;
    }
    if out.parent_thread_id.is_none() {
        out.parent_thread_id = incoming.parent_thread_id;
    }

    if should_replace_field(
        out.title.is_some(),
        out.title_seq,
        incoming.title.is_some(),
        incoming.title_seq,
    ) {
        out.title = incoming.title;
        out.title_seq = incoming.title_seq.or(out.title_seq);
    }

    let cur_engine = out.provider_instance_id.is_some() || out.model_id.is_some();
    let inc_engine = incoming.provider_instance_id.is_some() || incoming.model_id.is_some();
    if should_replace_field(cur_engine, out.engine_seq, inc_engine, incoming.engine_seq) {
        if incoming.provider_instance_id.is_some() {
            out.provider_instance_id = incoming.provider_instance_id;
        }
        if incoming.model_id.is_some() {
            out.model_id = incoming.model_id;
            out.model_options = incoming.model_options;
        } else if !incoming.model_options.is_empty() && out.model_options.is_empty() {
            out.model_options = incoming.model_options;
        }
        out.engine_seq = incoming.engine_seq.or(out.engine_seq);
    } else {
        if out.provider_instance_id.is_none() {
            out.provider_instance_id = incoming.provider_instance_id;
        }
        if out.model_id.is_none() {
            out.model_id = incoming.model_id;
        }
        if out.model_options.is_empty() && !incoming.model_options.is_empty() {
            out.model_options = incoming.model_options;
        }
    }

    let cur_mode = out.interaction_mode.is_some() || out.runtime_mode.is_some();
    let inc_mode = incoming.interaction_mode.is_some() || incoming.runtime_mode.is_some();
    if should_replace_field(cur_mode, out.mode_seq, inc_mode, incoming.mode_seq) {
        if incoming.interaction_mode.is_some() {
            out.interaction_mode = incoming.interaction_mode;
        }
        if incoming.runtime_mode.is_some() {
            out.runtime_mode = incoming.runtime_mode;
        }
        out.mode_seq = incoming.mode_seq.or(out.mode_seq);
    } else {
        if out.interaction_mode.is_none() {
            out.interaction_mode = incoming.interaction_mode;
        }
        if out.runtime_mode.is_none() {
            out.runtime_mode = incoming.runtime_mode;
        }
    }

    let cur_ws =
        out.workspace_cwd.is_some() || out.workspace_root.is_some() || out.worktree_path.is_some();
    let inc_ws = incoming.workspace_cwd.is_some()
        || incoming.workspace_root.is_some()
        || incoming.worktree_path.is_some();
    if should_replace_field(cur_ws, out.workspace_seq, inc_ws, incoming.workspace_seq) {
        if incoming.workspace_cwd.is_some() {
            out.workspace_cwd = incoming.workspace_cwd;
        }
        if incoming.workspace_root.is_some() {
            out.workspace_root = incoming.workspace_root;
        }
        if incoming.worktree_path.is_some() {
            out.worktree_path = incoming.worktree_path;
        }
        if incoming.branch.is_some() {
            out.branch = incoming.branch;
        }
        out.workspace_seq = incoming.workspace_seq.or(out.workspace_seq);
    } else {
        if out.workspace_cwd.is_none() {
            out.workspace_cwd = incoming.workspace_cwd;
        }
        if out.workspace_root.is_none() {
            out.workspace_root = incoming.workspace_root;
        }
        if out.worktree_path.is_none() {
            out.worktree_path = incoming.worktree_path;
        }
        if out.branch.is_none() {
            out.branch = incoming.branch;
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

/// Merges `incoming` hydration metadata into `current` using per-field seq monotonicity:
/// - Missing fields in `current` are ALWAYS backfilled by `incoming`.
/// - Present fields in `current` are overwritten ONLY when `incoming` carries a newer-or-equal
///   per-field seq (`title_seq`, `engine_seq`, `mode_seq`, `workspace_seq`), so older scroll-back
///   pages never clobber a newer rename, model switch, or mode toggle.
pub fn merge_hydrated_thread_metadata(
    current: &HydratedThreadMetadata,
    incoming: &HydratedThreadMetadata,
) -> HydratedThreadMetadata {
    merge_hydrated_thread_metadata_owned(current.clone(), incoming.clone())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizedParent<'a> {
    thread_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizedMachine<'a> {
    node_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizedWorkspace<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree_path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum SynthesizedOptionValue<'a> {
    Bool(bool),
    Str(&'a str),
}

#[derive(Serialize)]
struct SynthesizedModelOption<'a> {
    id: &'a str,
    value: SynthesizedOptionValue<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizedModelSelection<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    instance_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    options: Vec<SynthesizedModelOption<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizedEngine<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_instance_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_mode: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    interaction_mode: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_selection: Option<SynthesizedModelSelection<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizedCardPayload<'a> {
    id: &'a str,
    #[serde(rename = "_hydratedFromReadPage")]
    hydrated_from_read_page: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    applied_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<SynthesizedParent<'a>>,
    machine: SynthesizedMachine<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_cwd: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<SynthesizedWorkspace<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    interaction_mode: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<SynthesizedEngine<'a>>,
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

    let display_name = hydrated
        .machine_display_name
        .as_deref()
        .and_then(|n| clean_display_name(Some(n)));

    let workspace = (hydrated.workspace_root.is_some()
        || hydrated.worktree_path.is_some()
        || hydrated.branch.is_some())
    .then_some(SynthesizedWorkspace {
        root: hydrated.workspace_root.as_deref(),
        worktree_path: hydrated.worktree_path.as_deref(),
        branch: hydrated.branch.as_deref(),
    });

    let engine = (hydrated.provider_instance_id.is_some()
        || hydrated.model_id.is_some()
        || hydrated.runtime_mode.is_some()
        || hydrated.interaction_mode.is_some()
        || hydrated.workspace_cwd.is_some())
    .then(|| {
        let model_selection = (hydrated.model_id.is_some() || !hydrated.model_options.is_empty())
            .then(|| {
                let options = hydrated
                    .model_options
                    .iter()
                    .map(|opt| SynthesizedModelOption {
                        id: opt.id.as_str(),
                        value: if opt.is_bool {
                            SynthesizedOptionValue::Bool(opt.value == "true")
                        } else {
                            SynthesizedOptionValue::Str(opt.value.as_str())
                        },
                    })
                    .collect();
                SynthesizedModelSelection {
                    instance_id: hydrated.provider_instance_id.as_deref(),
                    model: hydrated.model_id.as_deref(),
                    options,
                }
            });
        SynthesizedEngine {
            provider_instance_id: hydrated.provider_instance_id.as_deref(),
            cwd: hydrated.workspace_cwd.as_deref(),
            runtime_mode: hydrated.runtime_mode.as_deref(),
            interaction_mode: hydrated.interaction_mode.as_deref(),
            model_selection,
        }
    });

    let payload = SynthesizedCardPayload {
        id: hydrated.raw_thread_id.as_str(),
        hydrated_from_read_page: true,
        applied_seq: hydrated.highest_line_seq.filter(|&s| s > 0),
        title: hydrated.title.as_deref(),
        project_id: hydrated.project_id.as_deref(),
        parent: hydrated
            .parent_thread_id
            .as_deref()
            .map(|thread_id| SynthesizedParent { thread_id }),
        machine: SynthesizedMachine {
            node_id: node_id.as_str(),
            name: display_name.as_deref(),
        },
        effective_cwd: hydrated.workspace_cwd.as_deref(),
        workspace,
        interaction_mode: hydrated.interaction_mode.as_deref(),
        engine,
    };

    let payload_bytes = serde_json::to_vec(&payload).ok()?;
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
    let has_authoritative = existing.as_ref().is_some_and(|c| !c.is_synthetic);
    let mut final_meta = match existing {
        Some(card) => {
            let base = HydratedThreadMetadata::from_resolved_card_owned(card);
            merge_hydrated_thread_metadata_owned(base, hydrated)
        }
        None => hydrated,
    };
    resolve_display_name_from_map(&mut final_meta, machine_names);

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
