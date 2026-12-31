//! Pre-pass metadata extraction, line sorting, and pagination summary helpers for
//! `wire_project_thread_page_json` (`R-17C`).

use std::collections::{BTreeMap, HashMap, HashSet};

use goat2_client_core::feed_projection::extract_inherited_input_role;
use goat2_client_core::routing::WireMachineRef;
use goat2_client_wire::time::parse_rfc3339_ms;
use serde_json::{Map, Value};

use super::items::visible_reply_text;
use super::{ProjectedInheritedSummary, ProjectedRunBoundary, ProjectedSlashCommand};

pub(super) struct PrepassState {
    pub(super) inherited_roles: Map<String, Value>,
    pub(super) covered_input_ids: HashSet<String>,
    pub(super) suppressed_input_ids: HashSet<String>,
    pub(super) host_request_id_by_scoped_item: HashMap<(String, String), String>,
    pub(super) host_request_id_by_runless_item: HashMap<String, String>,
    pub(super) finished_run_ids: HashSet<String>,
    pub(super) read_at_ms_by_input_id: HashMap<String, i64>,
    pub(super) input_attachments_by_id: HashMap<String, Vec<Value>>,
    pub(super) context_mentions_by_input_id: HashMap<String, Vec<String>>,
    pub(super) completed_assistant_texts_by_run: HashMap<String, Vec<String>>,
    pub(super) run_boundaries: Vec<ProjectedRunBoundary>,
}

pub(super) fn non_empty_trimmed(val: Option<&str>) -> Option<&str> {
    val.map(str::trim).filter(|s| !s.is_empty())
}

pub(super) fn opt_str(obj: &Map<String, Value>, key: &str) -> Option<String> {
    non_empty_trimmed(obj.get(key).and_then(Value::as_str)).map(str::to_owned)
}

pub(super) fn line_seq(obj: &Map<String, Value>) -> Option<u64> {
    obj.get("seq").and_then(Value::as_u64)
}

pub(super) fn extract_own_lines<'a>(
    page_obj: &'a Map<String, Value>,
    root: &'a Map<String, Value>,
) -> Vec<&'a Map<String, Value>> {
    for src in [page_obj, root] {
        for key in ["lines", "items", "messages"] {
            if let Some(arr) = src.get(key).and_then(Value::as_array) {
                return arr.iter().filter_map(Value::as_object).collect();
            }
        }
    }
    Vec::new()
}

pub(super) fn extract_inherited_lines(inherited_val: Option<&Value>) -> Vec<&Map<String, Value>> {
    let Some(segments) = inherited_val
        .and_then(Value::as_object)
        .and_then(|o| o.get("segments"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for seg in segments.iter().filter_map(Value::as_object) {
        if let Some(ctx) = seg.get("contextLines").and_then(Value::as_array) {
            let ctx_objs: Vec<_> = ctx.iter().filter_map(Value::as_object).collect();
            out.extend(sort_lines_by_seq_asc(ctx_objs));
        }
        if let Some(lines) = seg.get("lines").and_then(Value::as_array) {
            let line_objs: Vec<_> = lines.iter().filter_map(Value::as_object).collect();
            out.extend(sort_lines_by_seq_asc(line_objs));
        }
    }
    out
}

pub(super) fn sort_lines_by_seq_asc(lines: Vec<&Map<String, Value>>) -> Vec<&Map<String, Value>> {
    if lines.len() <= 1 {
        return lines;
    }
    let mut indexed: Vec<(usize, Option<u64>, &Map<String, Value>)> = lines
        .into_iter()
        .enumerate()
        .map(|(idx, obj)| (idx, line_seq(obj), obj))
        .collect();
    indexed.sort_by(|a, b| match (a.1, b.1) {
        (Some(l), Some(r)) => l.cmp(&r).then_with(|| a.0.cmp(&b.0)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.0.cmp(&b.0),
    });
    indexed.into_iter().map(|(_, _, obj)| obj).collect()
}

pub(super) fn run_prepass(
    lines: &[(&Map<String, Value>, bool)],
    seed_roles: Option<Map<String, Value>>,
    suppress_placeholders: bool,
) -> PrepassState {
    let mut inherited_roles = seed_roles.unwrap_or_default();
    let mut covered_input_ids = HashSet::new();
    let mut suppressed_input_ids = HashSet::new();
    let mut host_request_id_by_scoped_item = HashMap::new();
    let mut host_request_id_by_runless_item = HashMap::new();
    let mut finished_run_ids = HashSet::new();
    let mut read_at_ms_by_input_id: HashMap<String, i64> = HashMap::new();
    let mut input_attachments_by_id: HashMap<String, Vec<Value>> = HashMap::new();
    let mut context_mentions_by_input_id: HashMap<String, Vec<String>> = HashMap::new();
    let mut completed_assistant_texts_by_run: HashMap<String, Vec<String>> = HashMap::new();
    let mut run_order: Vec<String> = Vec::new();
    let mut run_map: BTreeMap<String, ProjectedRunBoundary> = BTreeMap::new();
    let mut active_run: Option<String> = None;
    let mut prev_from_inherited = false;
    let mut record_request = |request: &Map<String, Value>| {
        if let (Some(req_id), Some(item_id)) =
            (opt_str(request, "requestId"), opt_str(request, "itemId"))
        {
            let rid = opt_str(request, "runId").unwrap_or_default();
            if rid.is_empty() {
                host_request_id_by_runless_item.insert(item_id.clone(), req_id.clone());
            }
            host_request_id_by_scoped_item.insert((rid, item_id), req_id);
        }
    };

    for &(entry, from_inherited) in lines {
        if prev_from_inherited && !from_inherited {
            active_run = None;
        }
        prev_from_inherited = from_inherited;
        let tag = entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let ts_ms = extract_timestamp_ms(entry);

        match tag.as_str() {
            "input.accepted" => {
                if let Ok(raw) = serde_json::to_string(entry)
                    && let Some((id, role)) = extract_inherited_input_role(&raw)
                    && let Ok(val) = serde_json::to_value(role)
                {
                    inherited_roles.insert(id, val);
                }
                let input_id = opt_str(entry, "inputId").or_else(|| opt_str(entry, "id"));
                if let Some(ref iid) = input_id {
                    let atts = extract_attachments(entry.get("attachments"));
                    if !atts.is_empty() {
                        input_attachments_by_id.insert(iid.clone(), atts);
                    }
                    let mentions = extract_context_mentions(entry.get("contextRecords"));
                    if !mentions.is_empty() {
                        context_mentions_by_input_id.insert(iid.clone(), mentions);
                    }
                }
            }
            "input.cancelled" | "input.dropped" => {
                if let Some(iid) = opt_str(entry, "inputId").or_else(|| opt_str(entry, "id")) {
                    suppressed_input_ids.insert(iid);
                }
            }
            "input.changed" => {
                if entry.get("cancelled").and_then(Value::as_bool) == Some(true)
                    && let Some(iid) = opt_str(entry, "inputId").or_else(|| opt_str(entry, "id"))
                {
                    suppressed_input_ids.insert(iid);
                }
            }
            "input.delivered" => {
                if let Some(iid) = opt_str(entry, "inputId").or_else(|| opt_str(entry, "id")) {
                    let outcome = entry
                        .get("outcome")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if outcome.eq_ignore_ascii_case("refused") {
                        suppressed_input_ids.insert(iid);
                    } else if outcome.eq_ignore_ascii_case("accepted")
                        && let Some(ms) = ts_ms
                    {
                        read_at_ms_by_input_id.entry(iid).or_insert(ms);
                    }
                }
            }
            "input.steer_read" => {
                if let Some(iid) = opt_str(entry, "inputId").or_else(|| opt_str(entry, "id"))
                    && let Some(ms) = ts_ms
                {
                    read_at_ms_by_input_id.entry(iid).or_insert(ms);
                }
            }
            "run.started" => {
                if let Some(rid) = opt_str(entry, "runId") {
                    active_run = Some(rid.clone());
                    if !run_map.contains_key(&rid) {
                        run_order.push(rid.clone());
                    }
                    let b = run_map
                        .entry(rid.clone())
                        .or_insert_with(|| ProjectedRunBoundary {
                            run_id: rid,
                            started_at_ms: None,
                            finished_at_ms: None,
                            outcome: None,
                            stopped_by: None,
                            reason: None,
                        });
                    if b.started_at_ms.is_none() {
                        b.started_at_ms = ts_ms;
                    }
                }
                if let Some(ms) = ts_ms
                    && let Some(arr) = entry.get("inputIds").and_then(Value::as_array)
                {
                    for id_val in arr {
                        if let Some(iid) = non_empty_trimmed(id_val.as_str()) {
                            read_at_ms_by_input_id.entry(iid.to_owned()).or_insert(ms);
                        }
                    }
                }
            }
            "run.finished" => {
                if let Some(rid) = opt_str(entry, "runId") {
                    finished_run_ids.insert(rid.clone());
                    if active_run.as_deref() == Some(rid.as_str()) {
                        active_run = None;
                    }
                    if !run_map.contains_key(&rid) {
                        run_order.push(rid.clone());
                    }
                    let b = run_map
                        .entry(rid.clone())
                        .or_insert_with(|| ProjectedRunBoundary {
                            run_id: rid,
                            started_at_ms: None,
                            finished_at_ms: None,
                            outcome: None,
                            stopped_by: None,
                            reason: None,
                        });
                    b.finished_at_ms = ts_ms;
                    b.outcome = opt_str(entry, "outcome");
                    b.stopped_by = opt_str(entry, "stoppedBy");
                    b.reason = opt_str(entry, "reason");
                } else {
                    active_run = None;
                }
            }
            "request.opened" | "request_opened" => record_request(entry),
            // It keeps the requests that opened before this page.
            "checkpoint" if !from_inherited => entry
                .get("fold")
                .and_then(|fold| fold.get("openRequests"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_object)
                .for_each(&mut record_request),
            "item.completed" => {
                if let Some(nested) = entry.get("item").and_then(Value::as_object) {
                    let body_type = nested
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if body_type == "user_message" {
                        if let Some(mid) = opt_str(nested, "messageId") {
                            covered_input_ids.insert(mid);
                        }
                        if let Some(id) = opt_str(nested, "id") {
                            covered_input_ids.insert(id);
                        }
                    } else if body_type == "assistant_message"
                        && let Some(text) = opt_str(nested, "text")
                        && let Some(rid) = opt_str(entry, "runId")
                            .or_else(|| opt_str(nested, "runId"))
                            .or_else(|| active_run.clone())
                        // An empty text would match every notification of the run.
                        && let Some(text) = visible_reply_text(&text, false, suppress_placeholders)
                    {
                        completed_assistant_texts_by_run
                            .entry(rid)
                            .or_default()
                            .push(text.trim().to_owned());
                    }
                }
            }
            "user_message" => {
                if let Some(mid) = opt_str(entry, "messageId") {
                    covered_input_ids.insert(mid);
                }
                if let Some(id) = opt_str(entry, "id") {
                    covered_input_ids.insert(id);
                }
            }
            _ => {}
        }
    }

    let run_boundaries = run_order
        .into_iter()
        .filter_map(|rid| run_map.remove(&rid))
        .collect();

    PrepassState {
        inherited_roles,
        covered_input_ids,
        suppressed_input_ids,
        host_request_id_by_scoped_item,
        host_request_id_by_runless_item,
        finished_run_ids,
        read_at_ms_by_input_id,
        input_attachments_by_id,
        context_mentions_by_input_id,
        completed_assistant_texts_by_run,
        run_boundaries,
    }
}

pub(super) fn extract_timestamp_ms(obj: &Map<String, Value>) -> Option<i64> {
    for key in [
        "createdAtMs",
        "created_at_ms",
        "updatedAtMs",
        "updated_at_ms",
    ] {
        if let Some(ms) = obj.get(key).and_then(Value::as_i64)
            && ms > 0
        {
            return Some(ms);
        }
    }
    for key in [
        "at",
        "createdAt",
        "startedAt",
        "timestamp",
        "updatedAt",
        "completedAt",
    ] {
        if let Some(s) = obj.get(key).and_then(Value::as_str)
            && let Some(ms) = parse_rfc3339_ms(s)
        {
            return Some(ms);
        }
    }
    None
}

pub(super) fn extract_attachments(val: Option<&Value>) -> Vec<Value> {
    val.and_then(Value::as_array).cloned().unwrap_or_default()
}

pub(super) fn extract_context_mentions(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|rec| rec.get("mentionId").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn extract_slash_commands(
    page_obj: &Map<String, Value>,
    root: &Map<String, Value>,
    own_lines: &[&Map<String, Value>],
) -> Vec<ProjectedSlashCommand> {
    let raw_list = page_obj
        .get("slashCommands")
        .and_then(Value::as_array)
        .or_else(|| root.get("slashCommands").and_then(Value::as_array))
        .or_else(|| {
            own_lines.iter().rev().find_map(|entry| {
                entry
                    .get("slashCommands")
                    .and_then(Value::as_array)
                    .or_else(|| {
                        entry
                            .get("provider")
                            .and_then(Value::as_object)
                            .and_then(|p| p.get("slashCommands"))
                            .and_then(Value::as_array)
                    })
            })
        });
    let Some(arr) = raw_list else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for item in arr.iter().filter_map(Value::as_object) {
        let raw_name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let name = raw_name.strip_prefix('/').unwrap_or(raw_name).trim();
        if name.is_empty() || !seen.insert(name.to_owned()) {
            continue;
        }
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("input")
                    .and_then(Value::as_object)
                    .and_then(|i| i.get("hint"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .trim()
            .to_owned();
        out.push(ProjectedSlashCommand {
            name: name.to_owned(),
            description,
        });
    }
    out
}

pub(super) fn parse_machine(val: Option<&Value>) -> Option<WireMachineRef> {
    let obj = val?.as_object()?;
    let node_id = opt_str(obj, "nodeId")?;
    let name = opt_str(obj, "name").unwrap_or_else(|| node_id.clone());
    Some(WireMachineRef { node_id, name })
}

pub(super) fn parse_inherited_summary(val: Option<&Value>) -> Option<ProjectedInheritedSummary> {
    let obj = val?.as_object()?;
    let status = opt_str(obj, "status")?;
    let detail = opt_str(obj, "detail");
    let segments = obj.get("segments").and_then(Value::as_array);
    let segment_count = segments.map(|s| s.len() as u32).unwrap_or(0);
    let total_lines = segments
        .map(|s| {
            s.iter()
                .map(|seg| {
                    seg.get("lines")
                        .and_then(Value::as_array)
                        .map(|l| l.len() as u32)
                        .unwrap_or(0)
                })
                .fold(0u32, u32::saturating_add)
        })
        .unwrap_or(0);
    let next_cursor_json = obj
        .get("nextCursor")
        .filter(|v| v.is_object())
        .and_then(|v| serde_json::to_string(v).ok());
    Some(ProjectedInheritedSummary {
        status,
        detail,
        segment_count,
        total_lines,
        next_cursor_json,
    })
}
