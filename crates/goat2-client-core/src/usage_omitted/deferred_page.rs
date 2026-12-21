//! R-20F deferred-work `read_page` range planner, chronological pagination merge, and `TurnDiffStat`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::omitted_parsers::{non_empty_str_any, parse_safe_u64_any, u32_opt_any};
use super::{
    DEFAULT_MERGED_LINES_CAP, DEFERRED_WORK_MAX_PAGES, DEFERRED_WORK_PAGE_LIMIT,
    MAX_SAFE_WIRE_INTEGER, MAX_USAGE_OMITTED_PAYLOAD_BYTES, UsageOmittedError,
};

const MAX_MACHINE_NAME_CHARS: usize = 256;

/// One `foldedTurns[]` range entry from a `read_page` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeferredTurnRange {
    pub run_id: String,
    pub from_seq: u64,
    pub to_seq: u64,
    pub omitted_items: u32,
    pub duration_ms: Option<u64>,
    pub turn_index: Option<u32>,
}

/// Lightweight chronological item anchor used as a fallback when `foldedTurns` is absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSeqAnchor {
    pub run_id: Option<String>,
    pub seq: Option<u64>,
}

/// Input for planning a `deferredWork` folded-turn `read_page` RPC request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredWorkReadPagePlanInput {
    pub thread_id: String,
    pub machine_id: Option<String>,
    pub run_id: String,
    pub from_seq: u64,
    pub to_seq: u64,
    pub transport_environment_id: Option<String>,
    pub remote_machine_node_id: Option<String>,
    pub remote_machine_name: Option<String>,
    pub max_limit: Option<u32>,
}

/// Planned `read_page` RPC parameters (`before = toSeq + 1`, `limit = toSeq - fromSeq + 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeferredWorkReadPagePlan {
    pub method: String,
    pub transport_environment_id: Option<String>,
    pub wire_thread_id: String,
    pub run_id: String,
    pub before: u64,
    pub limit: u32,
    pub from_seq: u64,
    pub to_seq: u64,
    pub remote_machine_node_id: Option<String>,
    pub remote_machine_name: Option<String>,
    pub has_more_pages_possible: bool,
    pub params_json: String,
}

/// Cursor for fetching an additional older page inside one multi-page deferred turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredWorkNextPageCursor {
    pub before: u64,
    pub limit: u32,
    pub next_page_index: u32,
}

/// Result of chronologically merging one or more paginated `read_page` responses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedTurnLinesResult {
    pub merged_lines_json: String,
    pub line_count: u32,
    pub oldest_seq: Option<u64>,
    pub newest_seq: Option<u64>,
    pub has_any_lines: bool,
}

/// Canonical turn diff stat extracted from a `checkpoint` turn item (`± N files +A −D`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnDiffStat {
    pub run_id: Option<String>,
    pub file_count: u32,
    pub additions: u32,
    pub deletions: u32,
    pub turn_count: Option<u32>,
    pub files_label: String,
    pub compact_label: String,
    pub full_label: String,
    pub accessibility_label: String,
}

/// Extracts `foldedTurns` / `folded_turns` ranges from a wire `read_page` JSON payload.
pub fn parse_folded_turn_ranges_json(
    page_json: &str,
) -> Result<Vec<DeferredTurnRange>, UsageOmittedError> {
    UsageOmittedError::check_payload_len(page_json)?;
    if page_json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let root: Value = serde_json::from_str(page_json)
        .map_err(|err| UsageOmittedError::invalid_json(err.to_string()))?;
    let root_obj = root
        .as_object()
        .ok_or_else(|| UsageOmittedError::invalid_json("page payload must be a JSON object"))?;
    let page_obj = root_obj.get("page").and_then(Value::as_object);
    let Some(arr) = root_obj
        .get("foldedTurns")
        .or_else(|| root_obj.get("folded_turns"))
        .or_else(|| page_obj.and_then(|p| p.get("foldedTurns").or_else(|| p.get("folded_turns"))))
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(run_id) = non_empty_str_any(obj, &["runId", "run_id"]) else {
            continue;
        };
        let Some(from_seq) = parse_safe_u64_any(obj, &["fromSeq", "from_seq"]).filter(|&v| v >= 1)
        else {
            continue;
        };
        let Some(to_seq) = parse_safe_u64_any(obj, &["toSeq", "to_seq"]).filter(|&v| v >= from_seq)
        else {
            continue;
        };
        out.push(DeferredTurnRange {
            run_id: run_id.to_owned(),
            from_seq,
            to_seq,
            omitted_items: parse_safe_u64_any(obj, &["omittedItems", "omitted_items"])
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0),
            duration_ms: parse_safe_u64_any(obj, &["durationMs", "duration_ms"]),
            turn_index: parse_safe_u64_any(obj, &["turnIndex", "turn_index"])
                .and_then(|v| u32::try_from(v).ok()),
        });
    }
    Ok(out)
}

/// Resolves the sequence range for a `deferredWork` fold, checking `folded_ranges` first (exact
/// `run_id` then `:steer:` base `run_id`) and falling back to chronological `existing_items`.
pub fn resolve_deferred_turn_range(
    folded_ranges: &[DeferredTurnRange],
    existing_items_chronological: &[TurnSeqAnchor],
    run_id: &str,
) -> Option<DeferredTurnRange> {
    let trimmed = run_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let base_id = base_run_id(trimmed);
    if let Some(found) = folded_ranges.iter().find(|r| r.run_id == trimmed) {
        return Some(found.clone());
    }
    if base_id != trimmed
        && let Some(found) = folded_ranges.iter().find(|r| r.run_id == base_id)
    {
        return Some(found.clone());
    }

    let matches_run = |a: &TurnSeqAnchor| {
        a.run_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|r| r == trimmed || r == base_id)
    };
    let run_seqs: Vec<u64> = existing_items_chronological
        .iter()
        .filter(|a| matches_run(a))
        .filter_map(|a| a.seq.filter(|&s| s > 0 && s <= MAX_SAFE_WIRE_INTEGER))
        .collect();
    let prev_seq = existing_items_chronological
        .iter()
        .position(matches_run)
        .and_then(|idx| {
            existing_items_chronological[..idx]
                .iter()
                .rev()
                .find_map(|a| a.seq.filter(|&s| s > 0 && s < MAX_SAFE_WIRE_INTEGER))
        });
    let next_seq = existing_items_chronological
        .iter()
        .rposition(matches_run)
        .and_then(|idx| {
            existing_items_chronological
                .get(idx + 1..)
                .and_then(|slice| {
                    slice
                        .iter()
                        .find_map(|a| a.seq.filter(|&s| s > 1 && s <= MAX_SAFE_WIRE_INTEGER))
                })
        });

    let from_seq = prev_seq
        .map(|s| s.saturating_add(1))
        .or_else(|| run_seqs.iter().copied().min())?;
    let to_seq = if let Some(max_s) = run_seqs.iter().copied().max() {
        max_s.max(from_seq)
    } else if let Some(ns) = next_seq
        && ns > from_seq
    {
        ns - 1
    } else {
        return None;
    };

    Some(DeferredTurnRange {
        run_id: trimmed.to_owned(),
        from_seq,
        to_seq,
        omitted_items: 0,
        duration_ms: None,
        turn_index: None,
    })
}

/// Plans the canonical `read_page` request for a `deferredWork` folded turn:
/// `before = min(toSeq + 1, MAX_SAFE_WIRE_INTEGER)`, `limit = clamp(toSeq - fromSeq + 1, 1, cap)`,
/// with remote machine unwrapping (`goat2-remote:<nodeId>:<rawThreadId>` or explicit remote node).
pub fn plan_deferred_work_read_page(
    input: &DeferredWorkReadPagePlanInput,
) -> Result<DeferredWorkReadPagePlan, UsageOmittedError> {
    let raw_thread = input.thread_id.trim();
    if raw_thread.is_empty() {
        return Err(UsageOmittedError::invalid_input(
            "thread_id",
            "must be non-empty",
        ));
    }
    let run_id = input.run_id.trim();
    if run_id.is_empty() {
        return Err(UsageOmittedError::invalid_input(
            "run_id",
            "must be non-empty",
        ));
    }
    if input.from_seq == 0 || input.from_seq > MAX_SAFE_WIRE_INTEGER {
        return Err(UsageOmittedError::invalid_input(
            "from_seq",
            "must be in 1..=MAX_SAFE_WIRE_INTEGER",
        ));
    }
    if input.to_seq < input.from_seq || input.to_seq > MAX_SAFE_WIRE_INTEGER {
        return Err(UsageOmittedError::invalid_input(
            "to_seq",
            "must be >= from_seq and <= MAX_SAFE_WIRE_INTEGER",
        ));
    }

    let (scoped_env, unscoped_thread) = split_host_scoped_thread_id(raw_thread);
    let (wire_thread_id, parsed_remote_node) =
        if let Some((node_id, inner)) = parse_remote_thread_prefix(unscoped_thread) {
            (inner, Some(node_id))
        } else {
            (unscoped_thread.to_owned(), None)
        };
    if wire_thread_id.is_empty() {
        return Err(UsageOmittedError::invalid_input(
            "thread_id",
            "resolved wire thread id is empty",
        ));
    }

    let trim_opt = |opt: &Option<String>| {
        opt.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let remote_machine_node_id =
        parsed_remote_node.or_else(|| trim_opt(&input.remote_machine_node_id));
    let transport_environment_id = trim_opt(&input.transport_environment_id)
        .or_else(|| scoped_env.map(ToOwned::to_owned))
        .or_else(|| trim_opt(&input.machine_id));
    let remote_machine_name = remote_machine_node_id
        .as_deref()
        .map(|node_id| sanitize_machine_name(input.remote_machine_name.as_deref(), node_id));

    let cap = input
        .max_limit
        .unwrap_or(DEFERRED_WORK_PAGE_LIMIT)
        .clamp(1, DEFERRED_WORK_PAGE_LIMIT);
    let span = input
        .to_seq
        .saturating_sub(input.from_seq)
        .saturating_add(1);
    let limit = u32::try_from(span.min(u64::from(cap)))
        .unwrap_or(cap)
        .max(1);
    let before = if input.to_seq < MAX_SAFE_WIRE_INTEGER {
        input.to_seq + 1
    } else {
        MAX_SAFE_WIRE_INTEGER
    };

    let mut params = Map::new();
    params.insert("threadId".to_owned(), Value::String(wire_thread_id.clone()));
    params.insert("before".to_owned(), json!(before));
    params.insert("limit".to_owned(), json!(limit));
    if let (Some(node_id), Some(name)) = (&remote_machine_node_id, &remote_machine_name) {
        params.insert(
            "machine".to_owned(),
            json!({ "nodeId": node_id, "name": name }),
        );
    }

    Ok(DeferredWorkReadPagePlan {
        method: "read_page".to_owned(),
        transport_environment_id,
        wire_thread_id,
        run_id: run_id.to_owned(),
        before,
        limit,
        from_seq: input.from_seq,
        to_seq: input.to_seq,
        remote_machine_node_id,
        remote_machine_name,
        has_more_pages_possible: span > u64::from(cap),
        params_json: Value::Object(params).to_string(),
    })
}

/// Computes the next backward page cursor when a multi-page `deferredWork` fetch still has
/// unread lines inside `[range.from_seq, range.to_seq]`.
pub fn plan_next_deferred_work_page(
    range: &DeferredTurnRange,
    previous_before: u64,
    page_oldest_seq: Option<u64>,
    page_has_more: bool,
    pages_fetched: u32,
    max_pages: Option<u32>,
    max_limit: Option<u32>,
) -> Option<DeferredWorkNextPageCursor> {
    let page_budget = max_pages
        .unwrap_or(DEFERRED_WORK_MAX_PAGES)
        .clamp(1, DEFERRED_WORK_MAX_PAGES);
    if !page_has_more || pages_fetched >= page_budget {
        return None;
    }
    let oldest = page_oldest_seq?;
    if oldest <= range.from_seq || oldest >= previous_before {
        return None;
    }
    let cap = max_limit
        .unwrap_or(DEFERRED_WORK_PAGE_LIMIT)
        .clamp(1, DEFERRED_WORK_PAGE_LIMIT);
    let remaining = oldest.saturating_sub(range.from_seq);
    Some(DeferredWorkNextPageCursor {
        before: oldest,
        limit: u32::try_from(remaining.min(u64::from(cap)))
            .unwrap_or(cap)
            .max(1),
        next_page_index: pages_fetched.saturating_add(1),
    })
}

/// Merges one or more paginated `read_page` payloads (or raw line arrays) chronologically.
pub fn merge_paginated_turn_lines_json(
    pages_json: &[String],
    max_lines: Option<u32>,
    filter_run_id: Option<&str>,
    min_seq: Option<u64>,
    max_seq: Option<u64>,
) -> Result<MergedTurnLinesResult, UsageOmittedError> {
    let mut total_bytes: usize = 0;
    for p in pages_json {
        total_bytes = total_bytes.saturating_add(p.len());
        if total_bytes > MAX_USAGE_OMITTED_PAYLOAD_BYTES {
            return Err(UsageOmittedError::PayloadTooLarge {
                max_bytes: MAX_USAGE_OMITTED_PAYLOAD_BYTES as u64,
            });
        }
    }

    let target_run = filter_run_id.map(str::trim).filter(|s| !s.is_empty());
    let target_base = target_run.map(base_run_id);

    let mut by_seq: BTreeMap<u64, Value> = BTreeMap::new();
    let mut unsequenced: Vec<Value> = Vec::new();
    let mut unseq_idx: BTreeMap<String, usize> = BTreeMap::new();

    for raw in pages_json {
        if raw.trim().is_empty() {
            continue;
        }
        let parsed: Value = serde_json::from_str(raw)
            .map_err(|err| UsageOmittedError::invalid_json(err.to_string()))?;
        let lines: &[Value] = match &parsed {
            Value::Array(arr) => arr.as_slice(),
            Value::Object(obj) => {
                let page = obj.get("page").and_then(Value::as_object).unwrap_or(obj);
                page.get("lines")
                    .or_else(|| page.get("items"))
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
            }
            _ => {
                return Err(UsageOmittedError::invalid_json(
                    "page entry must be a JSON object or array",
                ));
            }
        };

        for line in lines {
            let Some(obj) = line.as_object() else {
                continue;
            };
            let seq = parse_safe_u64_any(obj, &["seq"]);
            if let Some(s) = seq
                && (min_seq.is_some_and(|lo| s < lo) || max_seq.is_some_and(|hi| s > hi))
            {
                continue;
            }

            if let Some(s) = seq {
                by_seq.insert(s, line.clone());
            } else {
                let dedup_id =
                    non_empty_str_any(obj, &["id", "inputId", "input_id"]).or_else(|| {
                        obj.get("item")
                            .and_then(Value::as_object)
                            .and_then(|item| non_empty_str_any(item, &["id"]))
                    });
                if let Some(id) = dedup_id {
                    if let Some(&idx) = unseq_idx.get(id) {
                        if let Some(slot) = unsequenced.get_mut(idx) {
                            *slot = line.clone();
                        }
                    } else {
                        unseq_idx.insert(id.to_owned(), unsequenced.len());
                        unsequenced.push(line.clone());
                    }
                } else {
                    unsequenced.push(line.clone());
                }
            }
        }
    }

    let mut merged: Vec<Value> = by_seq.into_values().collect();
    merged.extend(unsequenced);

    // Filter chronologically while tracking active `run.started` / `run.finished` boundaries so
    // `item.completed` lines that inherit their `runId` from an unrelated run never leak in.
    if let (Some(tr), Some(tbr)) = (target_run, target_base) {
        let mut active_run_id: Option<String> = None;
        let mut filtered = Vec::with_capacity(merged.len());
        for line in merged {
            let Some(obj) = line.as_object() else {
                continue;
            };
            let tag = non_empty_str_any(obj, &["type"])
                .unwrap_or("")
                .to_ascii_lowercase();
            let explicit_run = non_empty_str_any(obj, &["runId", "run_id"]).or_else(|| {
                obj.get("item")
                    .and_then(Value::as_object)
                    .and_then(|item| non_empty_str_any(item, &["runId", "run_id"]))
            });
            if tag == "run.started"
                && let Some(rid) = explicit_run
            {
                active_run_id = Some(rid.to_owned());
            }
            let effective_run = explicit_run.or(active_run_id.as_deref());
            let keep = effective_run.is_none_or(|lr| lr == tr || base_run_id(lr) == tbr);
            if tag == "run.finished" && active_run_id.as_deref() == explicit_run {
                active_run_id = None;
            }
            if keep {
                filtered.push(line);
            }
        }
        merged = filtered;
    }
    let cap = usize::try_from(max_lines.unwrap_or(DEFAULT_MERGED_LINES_CAP).max(1))
        .unwrap_or(DEFAULT_MERGED_LINES_CAP as usize);
    if merged.len() > cap {
        merged.drain(..merged.len() - cap);
    }

    let oldest_seq = merged
        .iter()
        .filter_map(|v| v.as_object().and_then(|o| parse_safe_u64_any(o, &["seq"])))
        .min();
    let newest_seq = merged
        .iter()
        .filter_map(|v| v.as_object().and_then(|o| parse_safe_u64_any(o, &["seq"])))
        .max();
    Ok(MergedTurnLinesResult {
        line_count: u32::try_from(merged.len()).unwrap_or(u32::MAX),
        has_any_lines: !merged.is_empty(),
        oldest_seq,
        newest_seq,
        merged_lines_json: Value::Array(merged).to_string(),
    })
}

/// Parses a `checkpoint` turn item JSON object into a canonical [`TurnDiffStat`].
pub fn parse_turn_diff_stat_json(
    checkpoint_item_json: &str,
    run_id_override: Option<&str>,
) -> Result<Option<TurnDiffStat>, UsageOmittedError> {
    UsageOmittedError::check_payload_len(checkpoint_item_json)?;
    let val: Value = serde_json::from_str(checkpoint_item_json)
        .map_err(|err| UsageOmittedError::invalid_json(err.to_string()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| UsageOmittedError::invalid_json("checkpoint item must be a JSON object"))?;
    let item = obj.get("item").and_then(Value::as_object).unwrap_or(obj);
    let rid = run_id_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| non_empty_str_any(obj, &["runId", "run_id"]))
        .or_else(|| non_empty_str_any(item, &["runId", "run_id"]))
        .map(ToOwned::to_owned);
    Ok(extract_turn_diff_stat_from_obj(item, rid))
}

/// Collects all `checkpoint` [`TurnDiffStat`] entries from a wire `read_page` JSON payload.
pub fn collect_turn_diff_stats_from_page_json(
    page_json: &str,
) -> Result<Vec<TurnDiffStat>, UsageOmittedError> {
    UsageOmittedError::check_payload_len(page_json)?;
    if page_json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let root: Value = serde_json::from_str(page_json)
        .map_err(|err| UsageOmittedError::invalid_json(err.to_string()))?;
    let lines: &[Value] = match &root {
        Value::Array(arr) => arr.as_slice(),
        Value::Object(obj) => {
            let page = obj.get("page").and_then(Value::as_object).unwrap_or(obj);
            page.get("lines")
                .or_else(|| page.get("items"))
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        }
        _ => {
            return Err(UsageOmittedError::invalid_json(
                "page must be a JSON object or array",
            ));
        }
    };

    let (mut active_run_id, mut order, mut by_run): (
        Option<String>,
        Vec<String>,
        BTreeMap<String, TurnDiffStat>,
    ) = (None, Vec::new(), BTreeMap::new());
    for entry in lines {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let tag = non_empty_str_any(obj, &["type"])
            .unwrap_or("")
            .to_ascii_lowercase();
        if tag == "run.started" {
            if let Some(rid) = non_empty_str_any(obj, &["runId", "run_id"]) {
                active_run_id = Some(rid.to_owned());
            }
        } else if tag == "run.finished" {
            if active_run_id.as_deref() == non_empty_str_any(obj, &["runId", "run_id"]) {
                active_run_id = None;
            }
        } else if tag == "item.completed"
            && let Some(item) = obj.get("item").and_then(Value::as_object)
            && non_empty_str_any(item, &["type"])
                .unwrap_or("")
                .eq_ignore_ascii_case("checkpoint")
            && let Some(rid) = non_empty_str_any(obj, &["runId", "run_id"])
                .or_else(|| non_empty_str_any(item, &["runId", "run_id"]))
                .or(active_run_id.as_deref())
            && let Some(stat) = extract_turn_diff_stat_from_obj(item, Some(rid.to_owned()))
        {
            if !by_run.contains_key(rid) {
                order.push(rid.to_owned());
            }
            by_run.insert(rid.to_owned(), stat);
        }
    }
    Ok(order
        .into_iter()
        .filter_map(|rid| by_run.remove(&rid))
        .collect())
}

fn extract_turn_diff_stat_from_obj(
    item: &Map<String, Value>,
    run_id: Option<String>,
) -> Option<TurnDiffStat> {
    let files_arr = item.get("files").and_then(Value::as_array);
    let files_len = files_arr.map_or(0, |a| u32::try_from(a.len()).unwrap_or(u32::MAX));
    let totals = item
        .get("filesTotal")
        .or_else(|| item.get("files_total"))
        .and_then(Value::as_object);

    let (mut file_count, additions, deletions) = if let Some(tot) = totals {
        let c =
            u32_opt_any(tot, &["count", "fileCount", "file_count", "files"]).unwrap_or(files_len);
        (
            c.max(files_len),
            u32_opt_any(tot, &["additions"]).unwrap_or(0),
            u32_opt_any(tot, &["deletions"]).unwrap_or(0),
        )
    } else if let Some(arr) = files_arr {
        let (mut add, mut del) = (0u32, 0u32);
        for f in arr {
            if let Some(fo) = f.as_object() {
                add = add.saturating_add(u32_opt_any(fo, &["additions"]).unwrap_or(0));
                del = del.saturating_add(u32_opt_any(fo, &["deletions"]).unwrap_or(0));
            }
        }
        (files_len, add, del)
    } else {
        (0, 0, 0)
    };

    if file_count == 0 && additions == 0 && deletions == 0 {
        return None;
    }
    if file_count == 0 {
        file_count = 1;
    }
    let turn_count = u32_opt_any(item, &["turn", "turnCount", "turn_count"])
        .or_else(|| totals.and_then(|t| u32_opt_any(t, &["turnCount", "turn_count"])));
    let files_label = if file_count == 1 {
        "1 file".to_owned()
    } else {
        format!("{file_count} files")
    };
    let compact_label = format!("+{additions} \u{2212}{deletions}");
    let full_label = format!("\u{00b1} {files_label} {compact_label}");
    let accessibility_label =
        format!("Review {files_label} changed, {additions} additions, {deletions} deletions");

    Some(TurnDiffStat {
        run_id,
        file_count,
        additions,
        deletions,
        turn_count,
        files_label,
        compact_label,
        full_label,
        accessibility_label,
    })
}

fn base_run_id(run_id: &str) -> &str {
    run_id.split(":steer:").next().unwrap_or(run_id)
}

fn split_host_scoped_thread_id(raw: &str) -> (Option<&str>, &str) {
    if let Some((env, rest)) = raw.split_once("::") {
        let (e, r) = (env.trim(), rest.trim());
        if !e.is_empty() && !r.is_empty() {
            return (Some(e), r);
        }
    }
    (None, raw)
}

fn parse_remote_thread_prefix(value: &str) -> Option<(String, String)> {
    let rest = value.strip_prefix("goat2-remote:")?;
    let (raw_node, inner) = rest.split_once(':')?;
    let decoded = percent_decode_utf8(raw_node);
    let (node_id, thread_id) = (decoded.trim(), inner.trim());
    (!node_id.is_empty() && !thread_id.is_empty())
        .then(|| (node_id.to_owned(), thread_id.to_owned()))
}

fn percent_decode_utf8(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn sanitize_machine_name(candidate: Option<&str>, fallback: &str) -> String {
    let cleaned: String = candidate
        .unwrap_or("")
        .chars()
        .filter(|&c| !c.is_control() && c != '\u{2028}' && c != '\u{2029}')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    }
    .chars()
    .take(MAX_MACHINE_NAME_CHARS)
    .collect()
}
