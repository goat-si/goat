//! Single-pass `RawValue` envelope peek and typed frame decoder for the Megazord ingest hot path.
//!
//! Eliminates the redundant double `serde_json::from_str::<Value>` parse (previously once in
//! `HostRpcClientHandle` and again in `parse_pipeline_frame`) AND eliminates `serde_json::to_string`
//! re-serialization of `shell_cards`, multipart `inbox` items, and snapshot payloads by borrowing
//! raw JSON slices directly from the incoming frame via `serde_json::value::RawValue`.

use std::borrow::Cow;

use goat2_client_core::pipeline::types::{
    InboxPartInfo, ParsedPipelineFrame, ThreadLifecycleEvent,
};
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::error::redact_error_message;
use crate::rpc_ffi::FfiRpcErrorPayload;

use super::parser_cards::{
    LogLineFields, decode_log_line_fields, extract_machine_id, format_rfc3339_utc_ms,
    is_json_array, is_json_object, is_non_null, parse_bot_card_raw, parse_log_line_raw,
    parse_open_requests, parse_thread_card_raw, raw_bool, raw_cow_str, raw_non_empty_str, raw_u32,
    raw_u64,
};

/// How Step 3 (`HostRpcClientHandle`) should handle a peeked frame without redundantly
/// DOM-parsing 10 MB snapshot payloads.
pub(crate) enum RpcPeekRoute<'a> {
    /// Frame carries RPC correlation (`reqId` / `id` / `command_result` / `error` /
    /// `git_action_progress`): pass full `raw_json` to `HostRpcClientHandle`.
    FullFrame,
    /// Subscription stream frame with an explicit non-null `cursor`: feed only a tiny
    /// `{type, subId, cursor}` header to `HostRpcClientHandle` so cursor tracking stays exact
    /// without DOM-parsing the payload body.
    CursorOnly {
        type_raw: &'a RawValue,
        sub_id_raw: &'a RawValue,
        cursor_raw: &'a RawValue,
    },
    /// Stream / push frame with no RPC correlation and no stream cursor: only check socket
    /// attachment liveness (zero JSON parse in `HostRpcClientHandle`).
    Skip,
}

/// Top-level single-pass borrowed envelope over one host JSON object frame.
#[derive(Deserialize)]
pub(crate) struct FrameEnvelope<'a> {
    #[serde(rename = "type", borrow, default)]
    pub(crate) frame_type: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) method: Option<&'a RawValue>,
    #[serde(rename = "reqId", borrow, default)]
    pub(crate) req_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) id: Option<&'a RawValue>,
    #[serde(rename = "subId", borrow, default)]
    pub(crate) sub_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) cursor: Option<&'a RawValue>,
    #[serde(rename = "threadId", borrow, default)]
    pub(crate) thread_id: Option<&'a RawValue>,
    #[serde(rename = "itemId", borrow, default)]
    pub(crate) item_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) offset: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) text: Option<&'a RawValue>,
    #[serde(rename = "streamKind", borrow, default)]
    pub(crate) stream_kind: Option<&'a RawValue>,
    #[serde(rename = "isFinal", borrow, default)]
    pub(crate) is_final: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) replace: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) title: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) preview: Option<&'a RawValue>,
    #[serde(rename = "isRunning", borrow, default)]
    pub(crate) is_running: Option<&'a RawValue>,
    #[serde(rename = "needsYou", borrow, default)]
    pub(crate) needs_you: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) machine: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) line: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) lines: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) epoch: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) fold: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) card: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) cards: Option<&'a RawValue>,
    #[serde(rename = "clientRequestId", borrow, default)]
    pub(crate) client_request_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) items: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) part: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) unreadable: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) projects: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) snapshot: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) machines: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) bots: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) entries: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) roster: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) bot: Option<&'a RawValue>,
    #[serde(rename = "botId", borrow, default)]
    pub(crate) bot_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) settings: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) seq: Option<&'a RawValue>,
    #[serde(rename = "runId", borrow, default)]
    pub(crate) run_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) item: Option<&'a RawValue>,
    #[serde(rename = "itemType", borrow, default)]
    pub(crate) item_type: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) outcome: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) status: Option<&'a RawValue>,
    #[serde(rename = "requestId", borrow, default)]
    pub(crate) request_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) kind: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) summary: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) error: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) code: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) message: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub(crate) at: Option<&'a RawValue>,
}

/// Result of a single-pass top-level JSON peek (stack-allocated, zero heap indirection).
pub(crate) struct PeekResult<'a> {
    pub(crate) envelope: Option<FrameEnvelope<'a>>,
    pub(crate) fallback_kind: &'static str,
}

/// Peek a raw JSON frame in one zero-DOM pass.
pub(crate) fn peek_frame_envelope(raw_json: &str) -> PeekResult<'_> {
    let trimmed = raw_json.trim_start();
    if trimmed.starts_with('{') {
        match serde_json::from_str::<FrameEnvelope<'_>>(raw_json) {
            Ok(env) => PeekResult {
                envelope: Some(env),
                fallback_kind: "unknown",
            },
            Err(_) => PeekResult {
                envelope: None,
                fallback_kind: "invalid_json",
            },
        }
    } else if serde_json::from_str::<&RawValue>(raw_json).is_ok() {
        PeekResult {
            envelope: None,
            fallback_kind: "non_object",
        }
    } else {
        PeekResult {
            envelope: None,
            fallback_kind: "invalid_json",
        }
    }
}

#[derive(Deserialize)]
struct RawErrorObj<'a> {
    #[serde(borrow, default)]
    code: Option<&'a RawValue>,
    #[serde(rename = "hostCode", borrow, default)]
    host_code: Option<&'a RawValue>,
    #[serde(borrow, default)]
    message: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawFold<'a> {
    #[serde(rename = "activeRunId", borrow, default)]
    active_run_id: Option<&'a RawValue>,
    #[serde(rename = "openRequests", borrow, default)]
    open_requests: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawCardActiveRun<'a> {
    #[serde(rename = "activeRunId", borrow, default)]
    active_run_id: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawInboxPart<'a> {
    #[serde(rename = "snapshotId", borrow, default)]
    snapshot_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    index: Option<&'a RawValue>,
    #[serde(borrow, default)]
    last: Option<&'a RawValue>,
}

impl<'a> FrameEnvelope<'a> {
    pub(crate) fn kind_str(&self) -> Cow<'a, str> {
        raw_cow_str(self.frame_type)
            .or_else(|| raw_cow_str(self.method))
            .unwrap_or(Cow::Borrowed("unknown"))
    }

    pub(crate) fn rpc_route(&self) -> RpcPeekRoute<'a> {
        let kind = raw_cow_str(self.frame_type);
        let is_rpc_type = matches!(
            kind.as_deref(),
            Some("command_result" | "error" | "git_action_progress")
        );
        if is_rpc_type || is_non_null(self.req_id) || is_non_null(self.id) {
            return RpcPeekRoute::FullFrame;
        }
        if let (Some(type_raw), Some(sub_id_raw), Some(cursor_raw)) =
            (self.frame_type, self.sub_id, self.cursor)
            && is_non_null(Some(sub_id_raw))
            && is_non_null(Some(cursor_raw))
        {
            return RpcPeekRoute::CursorOnly {
                type_raw,
                sub_id_raw,
                cursor_raw,
            };
        }
        RpcPeekRoute::Skip
    }

    /// Build an inline `{"type":"pong","at":"..."}` reply when this frame is a top-level host
    /// `ping`, returning `None` for every other frame type.
    pub(crate) fn build_pong_reply(&self, now_ms: u64) -> Option<String> {
        if raw_cow_str(self.frame_type).as_deref() != Some("ping") {
            return None;
        }
        let at = raw_non_empty_str(self.at).unwrap_or_else(|| format_rfc3339_utc_ms(now_ms));
        serde_json::to_string(&serde_json::json!({ "type": "pong", "at": at })).ok()
    }

    /// Extract structured host `CommandError` `(code, message)` directly from the already-peeked
    /// envelope without re-parsing `raw_json` into `serde_json::Value`.
    pub(crate) fn extract_rpc_error_details(
        &self,
        err: Option<&FfiRpcErrorPayload>,
    ) -> (Option<String>, Option<String>) {
        let Some(err) = err else {
            return (None, None);
        };
        let is_error_frame = raw_cow_str(self.frame_type).as_deref() == Some("error");
        let err_obj = self
            .error
            .filter(|r| r.get().trim_start().starts_with('{'))
            .and_then(|r| serde_json::from_str::<RawErrorObj<'_>>(r.get()).ok());

        let data_code = err
            .data_json
            .as_deref()
            .filter(|s| s.trim_start().starts_with('{'))
            .and_then(|s| serde_json::from_str::<RawErrorObj<'_>>(s).ok())
            .and_then(|o| raw_non_empty_str(o.code).or_else(|| raw_non_empty_str(o.host_code)));

        let error_code = err_obj
            .as_ref()
            .and_then(|o| raw_non_empty_str(o.code))
            .or_else(|| {
                if is_error_frame {
                    raw_non_empty_str(self.code)
                } else {
                    None
                }
            })
            .or(data_code)
            .or_else(|| Some(err.code.to_string()));

        let raw_message = err_obj
            .as_ref()
            .and_then(|o| raw_non_empty_str(o.message))
            .or_else(|| {
                if is_error_frame {
                    raw_non_empty_str(self.message)
                } else {
                    None
                }
            })
            .or_else(|| {
                let trimmed = err.detail_message.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            });

        let error_message = raw_message.map(|msg| redact_error_message(&msg));
        (error_code, error_message)
    }

    /// Decode this peeked envelope into a typed [`ParsedPipelineFrame`] with zero full-frame
    /// `serde_json::Value` DOM allocation.
    pub(crate) fn decode_pipeline_frame(&self, raw_json: &str) -> ParsedPipelineFrame {
        let kind = self.kind_str();
        match kind.as_ref() {
            "text_append" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Some(item_id) = raw_non_empty_str(self.item_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Some(text) = raw_cow_str(self.text) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                ParsedPipelineFrame::TextAppend {
                    thread_id,
                    item_id,
                    offset: raw_u64(self.offset).unwrap_or(0),
                    text: text.into_owned(),
                    stream_kind: raw_non_empty_str(self.stream_kind),
                    is_final: raw_bool(self.is_final).unwrap_or(false),
                    replace: raw_bool(self.replace).unwrap_or(false),
                    title: raw_cow_str(self.title).map(Cow::into_owned),
                    needs_you: raw_bool(self.needs_you),
                    machine_node_id: extract_machine_id(self.machine),
                }
            }
            "thread_event" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Some(line_raw) = self.line else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let machine_node_id = extract_machine_id(self.machine);
                if let Some(ev) = parse_log_line_raw(line_raw) {
                    return ParsedPipelineFrame::ThreadLifecycle {
                        thread_id,
                        machine_node_id,
                        events: vec![ev],
                    };
                }
                ParsedPipelineFrame::Other {
                    frame_type: kind.into_owned(),
                }
            }
            "thread_event_batch" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Some(lines_raw) = self.lines.filter(|r| r.get().trim_start().starts_with('['))
                else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Ok(arr) = serde_json::from_str::<Vec<&RawValue>>(lines_raw.get()) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let machine_node_id = extract_machine_id(self.machine);
                let events: Vec<ThreadLifecycleEvent> =
                    arr.into_iter().filter_map(parse_log_line_raw).collect();
                if !events.is_empty() {
                    return ParsedPipelineFrame::ThreadLifecycle {
                        thread_id,
                        machine_node_id,
                        events,
                    };
                }
                ParsedPipelineFrame::Other {
                    frame_type: kind.into_owned(),
                }
            }
            "run.started" | "item.completed" | "run.finished" | "request.opened"
            | "request.resolved" | "proposed_plan" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let machine_node_id = extract_machine_id(self.machine);
                if let Some(ev) = decode_log_line_fields(
                    kind.as_ref(),
                    &LogLineFields {
                        seq: self.seq,
                        run_id: self.run_id,
                        item: self.item,
                        item_id: self.item_id,
                        item_type: self.item_type,
                        id: self.id,
                        outcome: self.outcome,
                        status: self.status,
                        request_id: self.request_id,
                        kind: self.kind,
                        summary: self.summary,
                    },
                ) {
                    return ParsedPipelineFrame::ThreadLifecycle {
                        thread_id,
                        machine_node_id,
                        events: vec![ev],
                    };
                }
                ParsedPipelineFrame::Other {
                    frame_type: kind.into_owned(),
                }
            }
            "thread_reset" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                ParsedPipelineFrame::ThreadReset {
                    thread_id,
                    machine_node_id: extract_machine_id(self.machine),
                    epoch: raw_non_empty_str(self.epoch),
                }
            }
            "thread_caught_up" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let machine_id = extract_machine_id(self.machine);
                let fold = self
                    .fold
                    .filter(|r| r.get().trim_start().starts_with('{'))
                    .and_then(|r| serde_json::from_str::<RawFold<'_>>(r.get()).ok());
                let has_fold = fold.is_some();
                let card = self.card.and_then(parse_thread_card_raw);
                let active_run_id = fold
                    .as_ref()
                    .and_then(|f| raw_non_empty_str(f.active_run_id))
                    .or_else(|| {
                        if !has_fold {
                            self.card
                                .filter(|r| r.get().trim_start().starts_with('{'))
                                .and_then(|r| {
                                    serde_json::from_str::<RawCardActiveRun<'_>>(r.get()).ok()
                                })
                                .and_then(|c| raw_non_empty_str(c.active_run_id))
                        } else {
                            None
                        }
                    });
                let (has_open_requests, open_request_ids) =
                    parse_open_requests(fold.as_ref().and_then(|f| f.open_requests));
                ParsedPipelineFrame::ThreadCaughtUp {
                    thread_id,
                    machine_id,
                    active_run_id,
                    has_open_requests,
                    open_request_ids,
                    has_fold,
                    card,
                }
            }
            "thread_status" | "activity_upsert" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                ParsedPipelineFrame::ThreadStatus {
                    thread_id,
                    title: raw_cow_str(self.title).map(Cow::into_owned),
                    preview: raw_cow_str(self.preview).map(Cow::into_owned),
                    is_running: raw_bool(self.is_running),
                    needs_you: raw_bool(self.needs_you),
                }
            }
            "outbox_ack" => {
                if let Some(id) = raw_non_empty_str(self.client_request_id) {
                    return ParsedPipelineFrame::OutboxAck {
                        client_request_id: id,
                    };
                }
                ParsedPipelineFrame::Other {
                    frame_type: kind.into_owned(),
                }
            }
            "cards" => {
                let Some(cards_raw) = self.cards.filter(|r| r.get().trim_start().starts_with('['))
                else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Ok(arr) = serde_json::from_str::<Vec<&RawValue>>(cards_raw.get()) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let machine_id = extract_machine_id(self.machine);
                let cards = arr.into_iter().filter_map(parse_thread_card_raw).collect();
                ParsedPipelineFrame::CardsSnapshot { machine_id, cards }
            }
            "card_changed" => {
                let Some(card) = self.card.and_then(parse_thread_card_raw) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                ParsedPipelineFrame::CardsChanged { cards: vec![card] }
            }
            "cards_changed" => {
                let Some(cards_raw) = self.cards.filter(|r| r.get().trim_start().starts_with('['))
                else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Ok(arr) = serde_json::from_str::<Vec<&RawValue>>(cards_raw.get()) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let cards = arr.into_iter().filter_map(parse_thread_card_raw).collect();
                ParsedPipelineFrame::CardsChanged { cards }
            }
            "card_removed" => {
                let Some(thread_id) = raw_non_empty_str(self.thread_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                ParsedPipelineFrame::CardRemoved {
                    machine_id: extract_machine_id(self.machine),
                    thread_id,
                }
            }
            "cards_reset" => {
                let machine_id = extract_machine_id(self.machine);
                let epoch = raw_non_empty_str(self.epoch);
                let cards = self
                    .cards
                    .filter(|r| r.get().trim_start().starts_with('['))
                    .and_then(|r| serde_json::from_str::<Vec<&RawValue>>(r.get()).ok())
                    .map(|arr| arr.into_iter().filter_map(parse_thread_card_raw).collect())
                    .unwrap_or_default();
                ParsedPipelineFrame::CardsReset {
                    machine_id,
                    epoch,
                    cards,
                }
            }
            "inbox" => {
                let Some(items_raw) = self.items.filter(|r| r.get().trim_start().starts_with('['))
                else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let sub_id = raw_non_empty_str(self.sub_id);
                let part = self
                    .part
                    .filter(|r| r.get().trim_start().starts_with('{'))
                    .and_then(|r| serde_json::from_str::<RawInboxPart<'_>>(r.get()).ok())
                    .and_then(|p| {
                        let snapshot_id = raw_non_empty_str(p.snapshot_id)?;
                        let index = raw_u32(p.index)?;
                        let last = raw_bool(p.last).unwrap_or(false);
                        Some(InboxPartInfo {
                            snapshot_id,
                            index,
                            last,
                        })
                    });
                let items_json = if part.is_some() {
                    serde_json::from_str::<Vec<&RawValue>>(items_raw.get())
                        .map(|arr| arr.into_iter().map(|v| v.get().to_owned()).collect())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let unreadable_json = self
                    .unreadable
                    .filter(|r| is_non_null(Some(*r)))
                    .map(|r| r.get().to_owned());
                ParsedPipelineFrame::InboxSnapshot {
                    sub_id,
                    part,
                    items_json,
                    unreadable_json,
                    raw_json: raw_json.to_owned(),
                }
            }
            "projects" => {
                if !is_json_array(self.projects) {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                }
                ParsedPipelineFrame::ProjectsSnapshot {
                    raw_json: raw_json.to_owned(),
                }
            }
            "fleet" => {
                if !is_json_object(self.snapshot) && !is_json_array(self.machines) {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                }
                ParsedPipelineFrame::FleetSnapshot {
                    is_summary: false,
                    raw_json: raw_json.to_owned(),
                }
            }
            "fleet_summary" => {
                if !is_json_array(self.machines) && !is_json_object(self.snapshot) {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                }
                ParsedPipelineFrame::FleetSnapshot {
                    is_summary: true,
                    raw_json: raw_json.to_owned(),
                }
            }
            "host_status" => ParsedPipelineFrame::HostStatusSnapshot {
                raw_json: raw_json.to_owned(),
            },
            "bot_roster" => {
                let arr_raw = self
                    .bots
                    .or(self.entries)
                    .or(self.roster)
                    .filter(|r| r.get().trim_start().starts_with('['));
                let Some(arr_raw) = arr_raw else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let Ok(arr) = serde_json::from_str::<Vec<&RawValue>>(arr_raw.get()) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let machine_id = extract_machine_id(self.machine);
                let bots = arr.into_iter().filter_map(parse_bot_card_raw).collect();
                ParsedPipelineFrame::BotRosterSnapshot {
                    machine_id,
                    bots,
                    raw_json: raw_json.to_owned(),
                }
            }
            "bot_changed" => {
                let Some(bot) = self.bot.and_then(parse_bot_card_raw) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                let archived = bot.is_archived;
                ParsedPipelineFrame::BotChanged {
                    machine_id: extract_machine_id(self.machine),
                    bot,
                    archived,
                }
            }
            "bot_removed" => {
                let Some(bot_id) = raw_non_empty_str(self.bot_id) else {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                };
                ParsedPipelineFrame::BotRemoved {
                    machine_id: extract_machine_id(self.machine),
                    bot_id,
                }
            }
            "usage" => ParsedPipelineFrame::UsageSnapshot {
                raw_json: raw_json.to_owned(),
            },
            "settings" => {
                if !is_json_object(self.settings) {
                    return ParsedPipelineFrame::Other {
                        frame_type: kind.into_owned(),
                    };
                }
                ParsedPipelineFrame::SettingsSnapshot {
                    machine_id: extract_machine_id(self.machine),
                    raw_json: raw_json.to_owned(),
                }
            }
            other => ParsedPipelineFrame::Other {
                frame_type: other.to_owned(),
            },
        }
    }
}

/// Convenience entry point for single-pass decoding (also used by parity tests).
#[cfg(test)]
pub(crate) fn parse_pipeline_frame_single_pass(raw_json: &str) -> ParsedPipelineFrame {
    let peek = peek_frame_envelope(raw_json);
    match peek.envelope {
        Some(env) => env.decode_pipeline_frame(raw_json),
        None => ParsedPipelineFrame::Other {
            frame_type: peek.fallback_kind.to_owned(),
        },
    }
}
