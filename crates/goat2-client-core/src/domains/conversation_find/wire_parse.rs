//! Response parsers & `isOwnedAgent`/`waiting` filter projection for `find_in_thread`
//! (`HostFrame::ThreadFindMatches`) and `search_threads` (`CommandValue::searchThreads`).

use serde_json::Value;

use super::ConversationFindError;
use super::find_text::find_utf16_highlight_spans;
use super::timestamp::parse_iso8601_timestamp_ms;
use super::wire::{
    HistorySearchHit, HistorySearchHitSource, HistorySearchProjectedResult,
    HistorySearchProjectionFilter, HistorySearchThreadStatus, ThreadFindMatchCoord,
    ThreadFindResult, UnavailableSearchHost, encode_remote_thread_id,
};

/// Parses a `HostFrame::ThreadFindMatches` RPC JSON response (`threadFindMatches` envelope or root).
pub fn parse_find_in_thread_response(
    raw_json: &str,
) -> Result<ThreadFindResult, ConversationFindError> {
    let root: Value =
        serde_json::from_str(raw_json).map_err(|err| ConversationFindError::InvalidJson {
            reason: err.to_string(),
        })?;
    reject_host_error(&root)?;
    let body = root
        .get("threadFindMatches")
        .or_else(|| root.get("value").and_then(|v| v.get("threadFindMatches")))
        .unwrap_or(&root);
    let raw_matches = body
        .get("matches")
        .and_then(Value::as_array)
        .ok_or_else(|| ConversationFindError::MissingResponsePayload {
            reason: "Host did not return in-thread find matches".into(),
        })?;

    let thread_id = non_empty_trimmed(body.get("threadId")).unwrap_or_default();
    let machine_node_id = body
        .get("machine")
        .and_then(|m| non_empty_trimmed(m.get("nodeId")));

    let mut matches = Vec::with_capacity(raw_matches.len());
    for entry in raw_matches {
        let Some(entry_id) = non_empty_trimmed(entry.get("entryId")) else {
            continue;
        };
        let occurrence = json_i32(entry.get("occurrence")).unwrap_or(0).max(0);
        let seq = json_i64(entry.get("seq")).unwrap_or(0).max(0);
        matches.push(ThreadFindMatchCoord {
            entry_id,
            run_id: non_empty_trimmed(entry.get("runId")),
            occurrence,
            seq,
            source_thread_id: non_empty_trimmed(entry.get("sourceThreadId")),
        });
    }

    reject_unreadable_rows(raw_matches.len(), matches.len())?;
    let fallback_total = i32::try_from(matches.len()).unwrap_or(i32::MAX);
    let total = json_i32(body.get("total")).unwrap_or(fallback_total).max(0);
    let scanned_through_seq = json_i64(body.get("scannedThroughSeq")).unwrap_or(0).max(0);

    Ok(ThreadFindResult {
        thread_id,
        matches,
        total,
        truncated: body
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        incomplete: body
            .get("incomplete")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        scanned_through_seq,
        machine_node_id,
    })
}

/// Parses a `search_threads` RPC response, parses fractional ISO-8601 timestamps, maps BS-2
/// `waiting` / `isOwnedAgent` semantics, extracts UTF-16 highlights, and applies local filters.
pub fn parse_history_search_response(
    raw_json: &str,
    filter: &HistorySearchProjectionFilter,
) -> Result<HistorySearchProjectedResult, ConversationFindError> {
    let root: Value =
        serde_json::from_str(raw_json).map_err(|err| ConversationFindError::InvalidJson {
            reason: err.to_string(),
        })?;
    reject_host_error(&root)?;
    let body = root
        .get("searchThreads")
        .or_else(|| root.get("value").and_then(|v| v.get("searchThreads")))
        .unwrap_or(&root);
    let raw_matches = body
        .get("matches")
        .and_then(Value::as_array)
        .ok_or_else(|| ConversationFindError::MissingResponsePayload {
            reason: "Host did not return search results".into(),
        })?;

    let highlight_query = filter
        .highlight_query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty());
    let machine_filter = filter
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let project_filter = filter
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut all_hits = Vec::with_capacity(raw_matches.len());
    for entry in raw_matches {
        let Some(raw_thread_id) = non_empty_trimmed(entry.get("threadId")) else {
            continue;
        };
        let host = non_empty_trimmed(entry.get("host"));
        let thread_id = match &host {
            Some(node_id) => encode_remote_thread_id(node_id, &raw_thread_id),
            None => raw_thread_id.clone(),
        };
        let machine_id = host.or_else(|| filter.default_machine_id.clone());
        let host_name = non_empty_trimmed(entry.get("hostName"));
        let title = entry
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let snippet = entry
            .get("snippet")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let source = parse_hit_source(entry.get("source").and_then(Value::as_str));
        let status = parse_thread_status(entry.get("status").and_then(Value::as_str));
        let kind = non_empty_trimmed(entry.get("kind")).map(|k| k.to_ascii_lowercase());
        // BS-2 parity: human `user` and `bot` threads are owned agents; only `worker` is excluded.
        let is_owned_agent = kind.as_deref() != Some("worker");
        let is_archived = entry
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let project_id = non_empty_trimmed(entry.get("projectId"));
        let message_id = non_empty_trimmed(entry.get("messageId"));
        let run_id = non_empty_trimmed(entry.get("runId"));
        let message_created_at = non_empty_trimmed(entry.get("messageCreatedAt"));
        let message_created_at_ms = message_created_at
            .as_deref()
            .and_then(parse_iso8601_timestamp_ms);
        let updated_at = non_empty_trimmed(entry.get("updatedAt"));
        let updated_at_ms = updated_at.as_deref().and_then(parse_iso8601_timestamp_ms);

        let snippet_highlights = highlight_query
            .map(|q| find_utf16_highlight_spans(&snippet, q))
            .unwrap_or_default();
        let title_highlights = highlight_query
            .map(|q| find_utf16_highlight_spans(&title, q))
            .unwrap_or_default();

        all_hits.push(HistorySearchHit {
            thread_id,
            raw_thread_id,
            title,
            source,
            snippet,
            snippet_highlights,
            title_highlights,
            status,
            is_owned_agent,
            is_archived,
            kind,
            project_id,
            machine_id,
            host_name,
            message_id,
            run_id,
            message_created_at,
            message_created_at_ms,
            updated_at,
            updated_at_ms,
        });
    }

    let before_filter = all_hits.len();
    reject_unreadable_rows(raw_matches.len(), before_filter)?;
    let hits: Vec<HistorySearchHit> = all_hits
        .into_iter()
        .filter(|hit| {
            if filter.owned_agents_only && !hit.is_owned_agent {
                return false;
            }
            if filter.waiting_only && hit.status != HistorySearchThreadStatus::Waiting {
                return false;
            }
            if !filter.include_archived && hit.is_archived {
                return false;
            }
            if let Some(target_machine) = machine_filter
                && hit.machine_id.as_deref() != Some(target_machine)
            {
                return false;
            }
            if let Some(target_project) = project_filter
                && hit.project_id.as_deref() != Some(target_project)
            {
                return false;
            }
            true
        })
        .collect();

    let filtered_locally = hits.len() != before_filter;
    let projected_len = i32::try_from(hits.len()).unwrap_or(i32::MAX);
    let server_total = json_i32(body.get("total")).unwrap_or(projected_len).max(0);
    let total_count = if filtered_locally {
        projected_len
    } else {
        server_total
    };

    Ok(HistorySearchProjectedResult {
        hits,
        total_count,
        has_more: body
            .get("hasMore")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        next_offset: json_i32(body.get("nextOffset")).filter(|&v| v >= 0),
        local_only: body
            .get("localOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        truncated: body
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        index_complete: body
            .get("indexComplete")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        filtered_locally,
        unavailable_hosts: parse_unavailable_hosts(body.get("unavailableHosts")),
    })
}

/// Reads `command_result { ok: false, error }`, a host `error` frame or a bare `{ error }` object, so
/// a rejected search never reads as an answer without matches.
fn reject_host_error(root: &Value) -> Result<(), ConversationFindError> {
    let error = match root.get("error").filter(|v| !v.is_null()) {
        Some(nested) => nested,
        None if root.get("type").and_then(Value::as_str) == Some("error")
            || root.get("ok").and_then(Value::as_bool) == Some(false) =>
        {
            root
        }
        None => return Ok(()),
    };
    Err(ConversationFindError::HostRejected {
        code: non_empty_trimmed(error.get("code")).unwrap_or_else(|| "unknown".into()),
        reason: non_empty_trimmed(error.get("message"))
            .or_else(|| non_empty_trimmed(Some(error)))
            .unwrap_or_else(|| "Search failed".into()),
    })
}

/// Rows without any usable id mean a broken answer. Some readable rows still count as an answer.
fn reject_unreadable_rows(received: usize, readable: usize) -> Result<(), ConversationFindError> {
    if received > 0 && readable == 0 {
        return Err(ConversationFindError::MissingResponsePayload {
            reason: "Host returned search matches that could not be read".into(),
        });
    }
    Ok(())
}

fn parse_unavailable_hosts(raw: Option<&Value>) -> Vec<UnavailableSearchHost> {
    let hosts = raw.and_then(Value::as_array).map(Vec::as_slice);
    hosts
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            let host = non_empty_trimmed(entry.get("host"))?;
            Some(UnavailableSearchHost {
                name: non_empty_trimmed(entry.get("name")).unwrap_or_else(|| host.clone()),
                reason: non_empty_trimmed(entry.get("reason")).unwrap_or_else(|| "offline".into()),
                host,
            })
        })
        .collect()
}

fn parse_hit_source(raw: Option<&str>) -> HistorySearchHitSource {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("user") => HistorySearchHitSource::User,
        Some("title") => HistorySearchHitSource::Title,
        _ => HistorySearchHitSource::Assistant,
    }
}

fn parse_thread_status(raw: Option<&str>) -> HistorySearchThreadStatus {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("running" | "working" | "starting") => HistorySearchThreadStatus::Working,
        Some("waiting" | "queued") => HistorySearchThreadStatus::Waiting,
        Some("needs_you" | "approval") => HistorySearchThreadStatus::Approval,
        Some("input") => HistorySearchThreadStatus::Input,
        Some("request") => HistorySearchThreadStatus::Request,
        Some("failed" | "error") => HistorySearchThreadStatus::Failed,
        Some("limited" | "usage_limit") => HistorySearchThreadStatus::Limited,
        _ => HistorySearchThreadStatus::Ready,
    }
}

fn non_empty_trimmed(value: Option<&Value>) -> Option<String> {
    let s = value?.as_str()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}

fn json_i64(value: Option<&Value>) -> Option<i64> {
    let v = value?;
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    if let Some(u) = v.as_u64() {
        return i64::try_from(u).ok();
    }
    v.as_str().and_then(|s| s.trim().parse::<i64>().ok())
}

fn json_i32(value: Option<&Value>) -> Option<i32> {
    json_i64(value).and_then(|v| i32::try_from(v).ok())
}
