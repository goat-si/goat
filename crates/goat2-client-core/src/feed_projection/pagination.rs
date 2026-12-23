// Parity-Pair: packages/goat2-client/src/threadSync.ts
//! Stateless `ThreadCaughtUp` & pre-fork `InheritedHistory` pagination projector (`P0-10`, `P0-11`).

use super::FeedProjectionError;
use super::board::parse_machine_ref;
use crate::indexes::js_trim;
use crate::routing::WireMachineRef;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Decoded `EngineDriver` handling both plain string (`"codex"`) AND tagged object
/// (`{"acpRegistry": {"agentId": "..."}}`, fixing `P0-11` / `P1-13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedEngineDriver {
    pub driver_kind: String,
    pub acp_agent_id: Option<String>,
    /// Normalized display identifier (`"codex"` or `"acpRegistry:<agentId>"`).
    pub display_id: String,
}

pub(crate) fn parse_engine_driver(val: Option<&Value>) -> Option<ProjectedEngineDriver> {
    let v = val?;
    if let Some(s) = v.as_str() {
        return Some(ProjectedEngineDriver {
            driver_kind: s.to_owned(),
            acp_agent_id: None,
            display_id: s.to_owned(),
        });
    }
    let obj = v.as_object()?;
    if let Some(acp) = obj.get("acpRegistry").and_then(Value::as_object) {
        let agent_id = acp
            .get("agentId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let display_id = match &agent_id {
            Some(id) => format!("acpRegistry:{id}"),
            None => "acpRegistry".into(),
        };
        return Some(ProjectedEngineDriver {
            driver_kind: "acpRegistry".into(),
            acp_agent_id: agent_id,
            display_id,
        });
    }
    let first_key = obj.keys().next()?.clone();
    Some(ProjectedEngineDriver {
        driver_kind: first_key.clone(),
        acp_agent_id: None,
        display_id: first_key,
    })
}

/// Decoded `FoldedTurnDigest` from `HostFrame::ThreadCaughtUp` (`P0-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedFoldedTurn {
    pub turn_index: u32,
    pub run_id: String,
    pub from_seq: u64,
    pub to_seq: u64,
    pub omitted_items: u32,
    pub omitted_bytes: u64,
    pub duration_ms: Option<u64>,
}

/// Decoded `NativeAgentSummary` from `HostFrame::ThreadCaughtUp` (`P0-11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedNativeAgentSummary {
    pub driver: ProjectedEngineDriver,
    pub subagent_id: String,
    pub item_id: Option<String>,
    pub first_item_id: Option<String>,
    pub item_ordinal: Option<u32>,
    pub run_id: String,
    pub status: String,
    pub title: Option<String>,
    pub task: Option<String>,
    pub model: Option<String>,
}

/// Decoded `InheritedHistory` summary (`P0-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedInheritedHistory {
    pub status: String,
    pub detail: Option<String>,
    pub segment_count: u32,
    pub total_lines: u32,
    pub next_cursor_json: Option<String>,
}

/// Maximum lines requested in a single `ClientFrame::HistoryBackfill` slice (mirrors
/// `goat2-host-ws` `BACKFILL_MAX_LIMIT`).
pub const HISTORY_BACKFILL_MAX_LIMIT: u32 = 500;

/// Safe integer ceiling matching JS `Number.MAX_SAFE_INTEGER` and `goat2_contracts::safe_u64`.
const MAX_SAFE_U64: u64 = (1u64 << 53) - 1;

/// Decoded `ReplayGap` from `HostFrame::ThreadCaughtUp` (`#6886`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedReplayGap {
    pub from_seq: u64,
    pub to_seq: u64,
    pub omitted_count: u64,
    pub cursor_epoch: String,
    pub cursor_seq: u64,
}

impl ProjectedReplayGap {
    /// Returns `true` iff this gap satisfies the `goat2_contracts::ReplayGap` wire invariants.
    pub fn is_valid(&self) -> bool {
        let Some(span) = self
            .to_seq
            .checked_sub(self.from_seq)
            .and_then(|d| d.checked_add(1))
        else {
            return false;
        };
        self.from_seq >= 1
            && self.to_seq <= MAX_SAFE_U64
            && self.omitted_count >= 1
            && self.omitted_count <= span
            && self.cursor_seq == self.to_seq
            && !self.cursor_epoch.trim().is_empty()
    }
}

/// Decoded `HostFrame::HistoryBackfill` response (`#6886`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedHistoryBackfill {
    pub machine: Option<WireMachineRef>,
    pub req_id: String,
    pub thread_id: String,
    pub line_seqs: Vec<u64>,
    pub line_count: u32,
    pub has_more: bool,
    pub next_before_seq: Option<u64>,
}

/// Projected `HostFrame::ThreadCaughtUp` preserving `folded_turns`, `native_agents`,
/// `inherited_history`, `replay_gap`, `card`, and `fold` (`P0-10`, `P0-11`, `#6886`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedThreadCaughtUp {
    pub machine: Option<WireMachineRef>,
    pub sub_id: String,
    pub thread_id: String,
    pub cursor_epoch: String,
    pub cursor_seq: u64,
    pub replay_rule: u32,
    pub has_card: bool,
    pub has_fold: bool,
    pub card_thread_kind: Option<String>,
    pub card_bot_id: Option<String>,
    pub folded_turns: Vec<ProjectedFoldedTurn>,
    pub native_agents: Vec<ProjectedNativeAgentSummary>,
    pub native_agents_truncated: u32,
    pub native_agents_from: Option<u64>,
    pub inherited_history: Option<ProjectedInheritedHistory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_gap: Option<ProjectedReplayGap>,
}

fn parse_replay_gap(val: &Value) -> Option<ProjectedReplayGap> {
    let obj = val.as_object()?;
    let from_seq = obj.get("fromSeq")?.as_u64()?;
    let to_seq = obj.get("toSeq")?.as_u64()?;
    let omitted_count = obj.get("omittedCount")?.as_u64()?;
    let cursor = obj.get("cursor")?.as_object()?;
    let cursor_epoch = cursor.get("epoch")?.as_str()?.to_owned();
    let cursor_seq = cursor.get("seq")?.as_u64()?;
    let gap = ProjectedReplayGap {
        from_seq,
        to_seq,
        omitted_count,
        cursor_epoch,
        cursor_seq,
    };
    gap.is_valid().then_some(gap)
}

fn parse_inherited_history(val: &Value) -> Option<ProjectedInheritedHistory> {
    let obj = val.as_object()?;
    let status = obj.get("status")?.as_str()?.to_owned();
    let detail = obj.get("detail").and_then(Value::as_str).map(str::to_owned);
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
                .sum()
        })
        .unwrap_or(0);
    let next_cursor_json = obj
        .get("nextCursor")
        .filter(|v| v.is_object())
        .and_then(|v| serde_json::to_string(v).ok());
    Some(ProjectedInheritedHistory {
        status,
        detail,
        segment_count,
        total_lines,
        next_cursor_json,
    })
}

/// Project a `HostFrame::ThreadCaughtUp` JSON frame (`P0-10`, `P0-11`).
pub fn project_thread_caught_up(
    json: &str,
) -> Result<ProjectedThreadCaughtUp, FeedProjectionError> {
    let val: Value =
        serde_json::from_str(json).map_err(|e| FeedProjectionError::InvalidJson(e.to_string()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| FeedProjectionError::InvalidJson("expected JSON object".into()))?;

    let thread_id = obj
        .get("threadId")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("threadId"))?
        .to_owned();
    let cursor = obj
        .get("cursor")
        .and_then(Value::as_object)
        .ok_or(FeedProjectionError::MissingField("cursor"))?;

    let card = obj.get("card").and_then(Value::as_object);
    let folded_turns = obj
        .get("foldedTurns")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|ft| {
                    let f = ft.as_object()?;
                    Some(ProjectedFoldedTurn {
                        turn_index: f
                            .get("turnIndex")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .unwrap_or(0),
                        run_id: f.get("runId")?.as_str()?.to_owned(),
                        from_seq: f.get("fromSeq")?.as_u64()?,
                        to_seq: f.get("toSeq")?.as_u64()?,
                        omitted_items: f
                            .get("omittedItems")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .unwrap_or(0),
                        omitted_bytes: f.get("omittedBytes").and_then(Value::as_u64).unwrap_or(0),
                        duration_ms: f.get("durationMs").and_then(Value::as_u64),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let native_agents = obj
        .get("nativeAgents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|na| {
                    let n = na.as_object()?;
                    Some(ProjectedNativeAgentSummary {
                        driver: parse_engine_driver(n.get("driver"))?,
                        subagent_id: n.get("subagentId")?.as_str()?.to_owned(),
                        item_id: n.get("itemId").and_then(Value::as_str).map(str::to_owned),
                        first_item_id: n
                            .get("firstItemId")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        item_ordinal: n
                            .get("itemOrdinal")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok()),
                        run_id: n
                            .get("runId")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        status: n
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        title: n.get("title").and_then(Value::as_str).map(str::to_owned),
                        task: n.get("task").and_then(Value::as_str).map(str::to_owned),
                        model: n.get("model").and_then(Value::as_str).map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(ProjectedThreadCaughtUp {
        machine: parse_machine_ref(obj.get("machine")),
        sub_id: obj
            .get("subId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        thread_id,
        cursor_epoch: cursor
            .get("epoch")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        cursor_seq: cursor.get("seq").and_then(Value::as_u64).unwrap_or(0),
        replay_rule: obj
            .get("replayRule")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0),
        has_card: card.is_some(),
        has_fold: obj.get("fold").is_some_and(Value::is_object),
        card_thread_kind: card
            .and_then(|c| c.get("kind"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        card_bot_id: card
            .and_then(|c| c.get("botId"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        folded_turns,
        native_agents,
        native_agents_truncated: obj
            .get("nativeAgentsTruncated")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0),
        native_agents_from: obj.get("nativeAgentsFrom").and_then(Value::as_u64),
        inherited_history: obj
            .get("inheritedHistory")
            .and_then(parse_inherited_history),
        replay_gap: obj.get("replayGap").and_then(parse_replay_gap),
    })
}

/// Project a `HostFrame::HistoryBackfill` JSON frame (`#6886`).
pub fn project_history_backfill(
    json: &str,
) -> Result<ProjectedHistoryBackfill, FeedProjectionError> {
    let val: Value =
        serde_json::from_str(json).map_err(|e| FeedProjectionError::InvalidJson(e.to_string()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| FeedProjectionError::InvalidJson("expected JSON object".into()))?;
    match obj.get("type").and_then(Value::as_str) {
        Some("history_backfill") => {}
        Some(other) => {
            return Err(FeedProjectionError::InvalidJson(format!(
                "expected history_backfill frame, got `{other}`"
            )));
        }
        None => {
            return Err(FeedProjectionError::MissingField("type"));
        }
    }
    let req_id = obj
        .get("reqId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(FeedProjectionError::MissingField("reqId"))?
        .to_owned();
    let thread_id = obj
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(FeedProjectionError::MissingField("threadId"))?
        .to_owned();
    let lines = obj
        .get("lines")
        .and_then(Value::as_array)
        .ok_or(FeedProjectionError::MissingField("lines"))?;
    let has_more = obj
        .get("hasMore")
        .and_then(Value::as_bool)
        .ok_or(FeedProjectionError::MissingField("hasMore"))?;
    let mut line_seqs = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(seq) = line.get("seq").and_then(Value::as_u64) {
            line_seqs.push(seq);
        }
    }
    let line_count = u32::try_from(lines.len()).unwrap_or(u32::MAX);
    let next_before_seq = obj.get("nextBeforeSeq").and_then(Value::as_u64);

    Ok(ProjectedHistoryBackfill {
        machine: parse_machine_ref(obj.get("machine")),
        req_id,
        thread_id,
        line_seqs,
        line_count,
        has_more,
        next_before_seq,
    })
}

/// Merges a newly received same-epoch `ReplayGap` with an existing unbackfilled `ReplayGap` so
/// consecutive over-budget reconnects never orphan an earlier internal gap on linear threads.
/// Mirrors `packages/goat2-client/src/threadSync.ts:mergeReplayGap`.
pub fn merge_replay_gap(
    prev: Option<&ProjectedReplayGap>,
    next: Option<&ProjectedReplayGap>,
) -> Option<ProjectedReplayGap> {
    let valid_prev = prev.filter(|g| g.is_valid());
    let valid_next = next.filter(|g| g.is_valid());
    let Some(next) = valid_next else {
        return valid_prev.cloned();
    };
    let Some(prev) = valid_prev else {
        return Some(next.clone());
    };
    if prev.cursor_epoch != next.cursor_epoch {
        return Some(next.clone());
    }
    let from_seq = prev.from_seq.min(next.from_seq);
    let to_seq = prev.to_seq.max(next.to_seq);
    let omitted_count = to_seq.saturating_sub(from_seq).saturating_add(1);
    Some(ProjectedReplayGap {
        from_seq,
        to_seq,
        omitted_count,
        cursor_epoch: next.cursor_epoch.clone(),
        cursor_seq: to_seq,
    })
}

/// Advances a `ReplayGap` descriptor after applying a bounded `history_backfill` slice.
/// Returns `None` once the gap is completely filled (`!has_more`, empty slice without
/// `next_before_seq`, cursor reached `from_seq`, or a non-advancing response).
/// Mirrors `packages/goat2-client/src/threadSync.ts:advanceReplayGap`.
pub fn advance_replay_gap(
    gap: Option<&ProjectedReplayGap>,
    line_seqs: &[u64],
    has_more: bool,
    next_before_seq: Option<u64>,
) -> Option<ProjectedReplayGap> {
    let gap = gap.filter(|g| g.is_valid())?;
    if !has_more {
        return None;
    }
    let upper_exclusive = match next_before_seq {
        Some(v) => v,
        None => line_seqs.iter().copied().min()?,
    };
    let next_to = upper_exclusive.checked_sub(1)?;
    if next_to < gap.from_seq || next_to >= gap.to_seq {
        return None;
    }
    let omitted_count = next_to.saturating_sub(gap.from_seq).saturating_add(1);
    Some(ProjectedReplayGap {
        from_seq: gap.from_seq,
        to_seq: next_to,
        omitted_count,
        cursor_epoch: gap.cursor_epoch.clone(),
        cursor_seq: next_to,
    })
}

/// Next history pagination action (`P0-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PaginationNextAction {
    ReadLocalBefore { before_seq: u64 },
    ReadInheritedCursor { cursor_json: String },
    ReadInheritedPending,
    Exhausted,
}

/// Complete stateless history pagination state covering both local seqs AND pre-fork ancestor
/// `inheritedHistory` cursors (`P0-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPaginationState {
    pub has_more: bool,
    pub has_more_local: bool,
    pub has_more_inherited: bool,
    pub next_local_before_seq: Option<u64>,
    pub next_inherited_cursor_json: Option<String>,
    pub inherited_status: Option<String>,
    pub next_action: PaginationNextAction,
}

/// Compute pagination state from the oldest loaded local `seq` and optional `inheritedHistory`
/// JSON (from `ThreadCaughtUp` or `Page`).
///
/// Fixes `P0-10`: NEVER hard-stops at `oldest_seq <= 1` when `inheritedHistory` has a
/// `nextCursor` or `status == "pending"`, allowing full pre-fork ancestor history traversal!
pub fn compute_history_pagination_state(
    oldest_seq: Option<u64>,
    inherited_history_json: Option<&str>,
) -> Result<HistoryPaginationState, FeedProjectionError> {
    let has_more_local = oldest_seq.is_some_and(|s| s > 1);
    let next_local_before_seq = if has_more_local { oldest_seq } else { None };

    let inherited = match inherited_history_json
        .map(js_trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(raw) => {
            let val: Value = serde_json::from_str(raw)
                .map_err(|e| FeedProjectionError::InvalidJson(e.to_string()))?;
            parse_inherited_history(&val)
        }
    };

    let inherited_status = inherited.as_ref().map(|h| h.status.clone());
    let next_inherited_cursor_json = inherited.as_ref().and_then(|h| h.next_cursor_json.clone());
    let is_inherited_pending = inherited_status.as_deref() == Some("pending");
    let has_more_inherited = next_inherited_cursor_json.is_some() || is_inherited_pending;

    let next_action = if let Some(before_seq) = next_local_before_seq {
        PaginationNextAction::ReadLocalBefore { before_seq }
    } else if let Some(ref cursor_json) = next_inherited_cursor_json {
        PaginationNextAction::ReadInheritedCursor {
            cursor_json: cursor_json.clone(),
        }
    } else if is_inherited_pending {
        PaginationNextAction::ReadInheritedPending
    } else {
        PaginationNextAction::Exhausted
    };

    Ok(HistoryPaginationState {
        has_more: has_more_local || has_more_inherited,
        has_more_local,
        has_more_inherited,
        next_local_before_seq,
        next_inherited_cursor_json,
        inherited_status,
        next_action,
    })
}
