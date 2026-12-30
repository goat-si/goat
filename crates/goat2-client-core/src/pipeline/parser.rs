//! Pure JSON host-frame decoder for the `M1-INT` zero-ping-pong pipeline.

use serde_json::{Map, Value};

use super::types::{
    InboxPartInfo, MAX_SHELL_CARD_JSON_BYTES, ParsedPipelineFrame, ParsedShellCard,
    ThreadLifecycleEvent,
};

fn non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn extract_machine_id(obj: &Map<String, Value>) -> Option<String> {
    if let Some(m) = obj.get("machine") {
        if let Some(s) = non_empty_str(Some(m)) {
            return Some(s);
        }
        if let Some(map) = m.as_object()
            && let Some(id) = non_empty_str(map.get("nodeId"))
                .or_else(|| non_empty_str(map.get("id")))
                .or_else(|| non_empty_str(map.get("environmentId")))
        {
            return Some(id);
        }
    }
    None
}

fn extract_card_machine_id(obj: &Map<String, Value>) -> Option<String> {
    extract_machine_id(obj).or_else(|| non_empty_str(obj.get("environmentId")))
}

/// Pure, WASM-safe RFC 3339 timestamp parser returning Unix epoch milliseconds.
fn parse_rfc3339_ms(input: &str) -> Option<i64> {
    let b = input.trim().as_bytes();
    if b.len() < 20 {
        return None;
    }
    let dig = |idx: usize| -> Option<i64> {
        let c = *b.get(idx)?;
        if c.is_ascii_digit() {
            Some(i64::from(c - b'0'))
        } else {
            None
        }
    };
    let num2 = |i: usize| Some(dig(i)? * 10 + dig(i + 1)?);
    let num4 = |i: usize| Some(dig(i)? * 1000 + dig(i + 1)? * 100 + dig(i + 2)? * 10 + dig(i + 3)?);

    if b.get(4) != Some(&b'-')
        || b.get(7) != Some(&b'-')
        || !matches!(b.get(10), Some(b'T' | b't' | b' '))
        || b.get(13) != Some(&b':')
        || b.get(16) != Some(&b':')
    {
        return None;
    }

    let year = num4(0)?;
    let month = num2(5)?;
    let day = num2(8)?;
    let hour = num2(11)?;
    let minute = num2(14)?;
    let second = num2(17)?;

    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    let mut pos = 19usize;
    let mut millis = 0i64;
    if b.get(pos) == Some(&b'.') {
        pos += 1;
        let mut scale = 100i64;
        let mut digits = 0usize;
        while let Some(&c) = b.get(pos) {
            if !c.is_ascii_digit() {
                break;
            }
            if scale > 0 {
                millis += i64::from(c - b'0') * scale;
                scale /= 10;
            }
            digits += 1;
            pos += 1;
        }
        if digits == 0 {
            return None;
        }
    }

    let tz_offset_secs: i64 = match *b.get(pos)? {
        b'Z' | b'z' => {
            pos += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            if b.len() < pos + 6 || b.get(pos + 3) != Some(&b':') {
                return None;
            }
            let tz_h = num2(pos + 1)?;
            let tz_m = num2(pos + 4)?;
            if tz_h > 23 || tz_m > 59 {
                return None;
            }
            pos += 6;
            let total = tz_h * 3600 + tz_m * 60;
            if sign == b'+' { total } else { -total }
        }
        _ => return None,
    };
    if pos != b.len() {
        return None;
    }

    // Howard Hinnant civil-to-days since 1970-01-01.
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second.min(59))?
        .checked_sub(tz_offset_secs)?;
    secs.checked_mul(1_000)?.checked_add(millis)
}

fn bounded_card_json(obj: &Map<String, Value>, fallback: Value) -> String {
    match serde_json::to_string(obj) {
        Ok(s) if s.len() <= MAX_SHELL_CARD_JSON_BYTES => s,
        _ => fallback.to_string(),
    }
}

fn parse_thread_card_obj(obj: &Map<String, Value>) -> Option<ParsedShellCard> {
    let thread_id = non_empty_str(obj.get("id")).or_else(|| non_empty_str(obj.get("threadId")))?;
    let environment_id = extract_card_machine_id(obj);
    let title = non_empty_str(obj.get("title")).unwrap_or_else(|| thread_id.clone());
    let subtitle = obj
        .get("latestAnswerExcerpt")
        .or_else(|| obj.get("preview"))
        .or_else(|| obj.get("subtitle"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let silent = obj.get("kind").and_then(Value::as_str) == Some("bot")
        && crate::mobile_ui_contracts::is_no_reply_suppressed(subtitle);
    let subtitle = if silent {
        String::new()
    } else {
        crate::internal_delivery::strip_citation_tags(subtitle).into_owned()
    };
    let project_id = non_empty_str(obj.get("projectId")).unwrap_or_default();
    let is_archived = non_empty_str(obj.get("archivedAt")).is_some()
        || obj
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let has_needs_you_field = matches!(
        obj.get("needsYou"),
        Some(Value::Object(_)) | Some(Value::Bool(true))
    );
    let open_asks = obj
        .get("openAsks")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let open_resends = obj
        .get("openResends")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let unread_flag = obj.get("unread").and_then(Value::as_bool).unwrap_or(false);
    let unread_count = obj
        .get("unreadCount")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or_else(|| {
            open_asks
                .saturating_add(open_resends)
                .max(u32::from(unread_flag))
        });

    let unread_count = if silent {
        open_asks.saturating_add(open_resends)
    } else {
        unread_count
    };
    let raw_status = non_empty_str(obj.get("status"));
    let has_active_run = non_empty_str(obj.get("activeRunId")).is_some();
    let needs_you = !is_archived
        && (has_needs_you_field
            || matches!(raw_status.as_deref(), Some("needs_you" | "waiting"))
            || open_asks > 0
            || open_resends > 0);
    let is_running = !is_archived
        && (raw_status.as_deref() == Some("running")
            || has_active_run
            || obj
                .get("isRunning")
                .and_then(Value::as_bool)
                .unwrap_or(false));

    let status = if is_archived {
        "archived".to_owned()
    } else if let Some(s) = raw_status {
        s
    } else if needs_you {
        "needs_you".to_owned()
    } else if is_running {
        "running".to_owned()
    } else {
        "idle".to_owned()
    };

    let owned = obj.get("owned").and_then(Value::as_bool).unwrap_or(true);
    let sort_ts_ms = obj
        .get("updatedAtMs")
        .and_then(Value::as_i64)
        .or_else(|| obj.get("sortTsMs").and_then(Value::as_i64))
        .or_else(|| obj.get("lastActivityAtMs").and_then(Value::as_i64))
        .or_else(|| non_empty_str(obj.get("lastActivityAt")).and_then(|s| parse_rfc3339_ms(&s)))
        .or_else(|| non_empty_str(obj.get("updatedAt")).and_then(|s| parse_rfc3339_ms(&s)));

    let is_pinned = obj.get("pinned").and_then(Value::as_bool).unwrap_or(false)
        || non_empty_str(obj.get("pinnedAt")).is_some()
        || obj
            .get("pinnedAt")
            .and_then(Value::as_i64)
            .is_some_and(|v| v > 0);
    let extract_ref_thread = |val: Option<&Value>| -> Option<(String, Option<String>)> {
        let v = val?;
        if let Some(s) = non_empty_str(Some(v)) {
            return Some((s, None));
        }
        let o = v.as_object()?;
        let tid = non_empty_str(o.get("threadId"))?;
        let env = non_empty_str(o.get("environmentId"));
        Some((tid, env))
    };
    let launched = extract_ref_thread(obj.get("launchedBy"));
    let parent_ref = extract_ref_thread(obj.get("parent"));
    let forked_ref = extract_ref_thread(obj.get("forkedFrom"));
    let parent_thread_id = non_empty_str(obj.get("parentThreadId"))
        .or_else(|| parent_ref.as_ref().map(|(id, _)| id.clone()))
        .or_else(|| launched.as_ref().map(|(id, _)| id.clone()))
        .or_else(|| forked_ref.as_ref().map(|(id, _)| id.clone()));
    let launcher_key = launched
        .map(|(tid, env)| {
            if let Some(env_id) = env {
                format!("{env_id}:{tid}")
            } else {
                crate::indexes::child_list_key(&tid)
            }
        })
        .or_else(|| parent_thread_id.clone());

    let json_blob = bounded_card_json(
        obj,
        serde_json::json!({
            "id": thread_id,
            "title": title,
            "status": status,
            "needsYou": needs_you,
            "isRunning": is_running,
            "archived": is_archived,
        }),
    );

    Some(ParsedShellCard {
        environment_id,
        thread_id,
        kind: "thread".to_owned(),
        title,
        subtitle,
        project_id,
        status,
        owned,
        unread_count,
        sort_ts_ms,
        json_blob,
        is_running,
        needs_you,
        is_archived,
        is_pinned,
        parent_thread_id,
        launcher_key,
    })
}

fn parse_bot_card_obj(obj: &Map<String, Value>) -> Option<ParsedShellCard> {
    let bot_id = non_empty_str(obj.get("botId")).or_else(|| non_empty_str(obj.get("id")))?;
    let thread_id = if bot_id.starts_with("bot:") {
        bot_id.clone()
    } else {
        format!("bot:{bot_id}")
    };
    let environment_id = extract_card_machine_id(obj);
    let title = non_empty_str(obj.get("name"))
        .or_else(|| non_empty_str(obj.get("title")))
        .unwrap_or_else(|| bot_id.clone());
    let subtitle = non_empty_str(obj.get("purpose"))
        .or_else(|| non_empty_str(obj.get("roleSummary")))
        .or_else(|| non_empty_str(obj.get("subtitle")))
        .unwrap_or_default();
    let is_archived = non_empty_str(obj.get("archivedAt")).is_some()
        || obj
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let pinned = obj.get("pinned").and_then(Value::as_bool).unwrap_or(false);
    let status = if is_archived {
        "archived".to_owned()
    } else {
        non_empty_str(obj.get("status")).unwrap_or_else(|| {
            if pinned {
                "pinned".to_owned()
            } else {
                "idle".to_owned()
            }
        })
    };
    let unread_count = obj
        .get("unreadCount")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let sort_ts_ms = obj
        .get("updatedAtMs")
        .and_then(Value::as_i64)
        .or_else(|| non_empty_str(obj.get("updatedAt")).and_then(|s| parse_rfc3339_ms(&s)));
    let json_blob = bounded_card_json(
        obj,
        serde_json::json!({
            "botId": bot_id,
            "name": title,
            "status": status,
            "pinned": pinned,
        }),
    );

    Some(ParsedShellCard {
        environment_id,
        thread_id,
        kind: "bot".to_owned(),
        title,
        subtitle,
        project_id: String::new(),
        status,
        owned: true,
        unread_count,
        sort_ts_ms,
        json_blob,
        is_running: false,
        needs_you: false,
        is_archived,
        is_pinned: pinned,
        parent_thread_id: None,
        launcher_key: None,
    })
}

fn parse_log_line(obj: &Map<String, Value>) -> Option<ThreadLifecycleEvent> {
    let line_type = obj.get("type").and_then(Value::as_str)?;
    let seq = obj.get("seq").and_then(Value::as_u64);
    let run_id = non_empty_str(obj.get("runId"));

    match line_type {
        "run.started" => Some(ThreadLifecycleEvent::RunStarted { run_id, seq }),
        "item.completed" => {
            let item_obj = obj.get("item").and_then(Value::as_object);
            let item_id = item_obj
                .and_then(|item| non_empty_str(item.get("id")))
                .or_else(|| non_empty_str(obj.get("itemId")))?;
            let item_type = item_obj
                .and_then(|item| non_empty_str(item.get("type")))
                .or_else(|| non_empty_str(obj.get("itemType")));
            Some(ThreadLifecycleEvent::ItemCompleted {
                run_id,
                item_id,
                item_type,
                seq,
            })
        }
        "run.finished" => {
            let outcome =
                non_empty_str(obj.get("outcome")).or_else(|| non_empty_str(obj.get("status")));
            Some(ThreadLifecycleEvent::RunFinished {
                run_id,
                outcome,
                seq,
            })
        }
        "request.opened" => {
            let request_id = non_empty_str(obj.get("requestId"))?;
            let kind = non_empty_str(obj.get("kind"));
            let summary = non_empty_str(obj.get("summary"));
            Some(ThreadLifecycleEvent::RequestOpened {
                request_id,
                run_id,
                kind,
                summary,
                seq,
            })
        }
        "request.resolved" => {
            let request_id = non_empty_str(obj.get("requestId"))?;
            let outcome = non_empty_str(obj.get("outcome"));
            Some(ThreadLifecycleEvent::RequestResolved {
                request_id,
                outcome,
                seq,
            })
        }
        "proposed_plan" => {
            let item_id = non_empty_str(obj.get("itemId"))
                .or_else(|| non_empty_str(obj.get("id")))
                .or_else(|| {
                    obj.get("item")
                        .and_then(Value::as_object)
                        .and_then(|item| non_empty_str(item.get("id")))
                });
            Some(ThreadLifecycleEvent::ProposedPlan {
                item_id,
                run_id,
                seq,
            })
        }
        _ => None,
    }
}

/// Parse one raw UTF-8 JSON host frame into a typed [`ParsedPipelineFrame`] without panicking.
pub fn parse_pipeline_frame(raw_json: &str) -> ParsedPipelineFrame {
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return ParsedPipelineFrame::Other {
            frame_type: "invalid_json".into(),
        };
    };
    let Some(obj) = val.as_object() else {
        return ParsedPipelineFrame::Other {
            frame_type: "non_object".into(),
        };
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| obj.get("method").and_then(Value::as_str))
        .unwrap_or("unknown");

    match kind {
        "text_append" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(item_id) = non_empty_str(obj.get("itemId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(text) = obj.get("text").and_then(Value::as_str) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let offset = obj.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let stream_kind = non_empty_str(obj.get("streamKind"));
            // Real GOAT 2 `HostFrame::TextAppend` has no `isFinal` wire field; completion arrives
            // on `thread_event` / `thread_event_batch` (`item.completed` / `run.finished`). Keep
            // parsing optional `isFinal` for backward compatibility with synthetic frames.
            let is_final = obj.get("isFinal").and_then(Value::as_bool).unwrap_or(false);
            let replace = obj.get("replace").and_then(Value::as_bool).unwrap_or(false);
            let title = obj.get("title").and_then(Value::as_str).map(str::to_owned);
            let needs_you = obj.get("needsYou").and_then(Value::as_bool);
            let machine_node_id = extract_machine_id(obj);
            ParsedPipelineFrame::TextAppend {
                thread_id,
                item_id,
                offset,
                text: text.to_owned(),
                stream_kind,
                is_final,
                replace,
                title,
                needs_you,
                machine_node_id,
            }
        }
        "thread_event" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(line_obj) = obj.get("line").and_then(Value::as_object) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_node_id = extract_machine_id(obj);
            if let Some(ev) = parse_log_line(line_obj) {
                return ParsedPipelineFrame::ThreadLifecycle {
                    thread_id,
                    machine_node_id,
                    events: vec![ev],
                };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        "thread_event_batch" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(lines) = obj.get("lines").and_then(Value::as_array) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_node_id = extract_machine_id(obj);
            let events: Vec<ThreadLifecycleEvent> = lines
                .iter()
                .filter_map(Value::as_object)
                .filter_map(parse_log_line)
                .collect();
            if !events.is_empty() {
                return ParsedPipelineFrame::ThreadLifecycle {
                    thread_id,
                    machine_node_id,
                    events,
                };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        "run.started" | "item.completed" | "run.finished" | "request.opened"
        | "request.resolved" | "proposed_plan" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_node_id = extract_machine_id(obj);
            if let Some(ev) = parse_log_line(obj) {
                return ParsedPipelineFrame::ThreadLifecycle {
                    thread_id,
                    machine_node_id,
                    events: vec![ev],
                };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        "thread_reset" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_node_id = extract_machine_id(obj);
            let epoch = non_empty_str(obj.get("epoch"));
            ParsedPipelineFrame::ThreadReset {
                thread_id,
                machine_node_id,
                epoch,
            }
        }
        "thread_caught_up" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_id = extract_machine_id(obj);
            let fold = obj.get("fold").and_then(Value::as_object);
            let has_fold = fold.is_some();
            let card = obj
                .get("card")
                .and_then(Value::as_object)
                .and_then(parse_thread_card_obj);
            let active_run_id = fold
                .and_then(|f| non_empty_str(f.get("activeRunId")))
                .or_else(|| {
                    if !has_fold {
                        obj.get("card")
                            .and_then(Value::as_object)
                            .and_then(|c| non_empty_str(c.get("activeRunId")))
                    } else {
                        None
                    }
                });
            let (has_open_requests, open_request_ids) =
                match fold.and_then(|f| f.get("openRequests")) {
                    Some(Value::Array(arr)) => {
                        let ids: Vec<String> = arr
                            .iter()
                            .filter_map(|v| {
                                v.as_object()
                                    .and_then(|o| {
                                        non_empty_str(o.get("requestId"))
                                            .or_else(|| non_empty_str(o.get("id")))
                                    })
                                    .or_else(|| non_empty_str(Some(v)))
                            })
                            .collect();
                        (Some(!arr.is_empty()), ids)
                    }
                    Some(Value::Object(map)) => {
                        let ids: Vec<String> = map
                            .keys()
                            .map(|k| k.trim().to_owned())
                            .filter(|k| !k.is_empty())
                            .collect();
                        (Some(!map.is_empty()), ids)
                    }
                    _ => (None, Vec::new()),
                };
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
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            ParsedPipelineFrame::ThreadStatus {
                thread_id,
                title: obj.get("title").and_then(Value::as_str).map(str::to_owned),
                preview: obj
                    .get("preview")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                is_running: obj.get("isRunning").and_then(Value::as_bool),
                needs_you: obj.get("needsYou").and_then(Value::as_bool),
            }
        }
        "outbox_ack" => {
            if let Some(id) = non_empty_str(obj.get("clientRequestId")) {
                return ParsedPipelineFrame::OutboxAck {
                    client_request_id: id,
                };
            }
            ParsedPipelineFrame::Other {
                frame_type: kind.to_owned(),
            }
        }
        "cards" => {
            let Some(arr) = obj.get("cards").and_then(Value::as_array) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_id = extract_machine_id(obj);
            let cards = arr
                .iter()
                .filter_map(Value::as_object)
                .filter_map(parse_thread_card_obj)
                .collect();
            ParsedPipelineFrame::CardsSnapshot { machine_id, cards }
        }
        "card_changed" => {
            let Some(card_obj) = obj.get("card").and_then(Value::as_object) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(card) = parse_thread_card_obj(card_obj) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            ParsedPipelineFrame::CardsChanged { cards: vec![card] }
        }
        "cards_changed" => {
            let Some(arr) = obj.get("cards").and_then(Value::as_array) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let cards = arr
                .iter()
                .filter_map(Value::as_object)
                .filter_map(parse_thread_card_obj)
                .collect();
            ParsedPipelineFrame::CardsChanged { cards }
        }
        "card_removed" => {
            let Some(thread_id) = non_empty_str(obj.get("threadId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_id = extract_machine_id(obj);
            ParsedPipelineFrame::CardRemoved {
                machine_id,
                thread_id,
            }
        }
        "cards_reset" => {
            let machine_id = extract_machine_id(obj);
            let epoch = non_empty_str(obj.get("epoch"));
            let cards = obj
                .get("cards")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_object)
                        .filter_map(parse_thread_card_obj)
                        .collect()
                })
                .unwrap_or_default();
            let has_left = obj.get("reason").and_then(Value::as_str) == Some("thread_missing");
            ParsedPipelineFrame::CardsReset {
                machine_id,
                epoch,
                has_left,
                cards,
            }
        }
        "inbox" => {
            let Some(items) = obj.get("items").and_then(Value::as_array) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let sub_id = non_empty_str(obj.get("subId"));
            let part = obj.get("part").and_then(Value::as_object).and_then(|p| {
                let snapshot_id = non_empty_str(p.get("snapshotId"))?;
                let index = u32::try_from(p.get("index").and_then(Value::as_u64)?).ok()?;
                let last = p.get("last").and_then(Value::as_bool).unwrap_or(false);
                Some(InboxPartInfo {
                    snapshot_id,
                    index,
                    last,
                })
            });
            let items_json = if part.is_some() {
                items
                    .iter()
                    .filter_map(|item| serde_json::to_string(item).ok())
                    .collect()
            } else {
                Vec::new()
            };
            let unreadable_json = obj
                .get("unreadable")
                .filter(|v| !v.is_null())
                .and_then(|v| serde_json::to_string(v).ok());
            ParsedPipelineFrame::InboxSnapshot {
                sub_id,
                part,
                items_json,
                unreadable_json,
                raw_json: raw_json.to_owned(),
            }
        }
        "projects" => {
            if !obj.get("projects").is_some_and(Value::is_array) {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            }
            ParsedPipelineFrame::ProjectsSnapshot {
                raw_json: raw_json.to_owned(),
            }
        }
        "fleet" => {
            if !obj.get("snapshot").is_some_and(Value::is_object)
                && !obj.get("machines").is_some_and(Value::is_array)
            {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            }
            ParsedPipelineFrame::FleetSnapshot {
                is_summary: false,
                raw_json: raw_json.to_owned(),
            }
        }
        "fleet_summary" => {
            if !obj.get("machines").is_some_and(Value::is_array)
                && !obj.get("snapshot").is_some_and(Value::is_object)
            {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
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
            let Some(arr) = obj
                .get("bots")
                .or_else(|| obj.get("entries"))
                .or_else(|| obj.get("roster"))
                .and_then(Value::as_array)
            else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_id = extract_machine_id(obj);
            let bots = arr
                .iter()
                .filter_map(Value::as_object)
                .filter_map(parse_bot_card_obj)
                .collect();
            ParsedPipelineFrame::BotRosterSnapshot {
                machine_id,
                bots,
                raw_json: raw_json.to_owned(),
            }
        }
        "bot_changed" => {
            let Some(bot_obj) = obj.get("bot").and_then(Value::as_object) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let Some(bot) = parse_bot_card_obj(bot_obj) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_id = extract_machine_id(obj);
            let archived = bot.is_archived;
            ParsedPipelineFrame::BotChanged {
                machine_id,
                bot,
                archived,
            }
        }
        "bot_removed" => {
            let Some(bot_id) = non_empty_str(obj.get("botId")) else {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            };
            let machine_id = extract_machine_id(obj);
            ParsedPipelineFrame::BotRemoved { machine_id, bot_id }
        }
        "usage" => ParsedPipelineFrame::UsageSnapshot {
            raw_json: raw_json.to_owned(),
        },
        "settings" => {
            if !obj.get("settings").is_some_and(Value::is_object) {
                return ParsedPipelineFrame::Other {
                    frame_type: kind.to_owned(),
                };
            }
            let machine_id = extract_machine_id(obj);
            ParsedPipelineFrame::SettingsSnapshot {
                machine_id,
                raw_json: raw_json.to_owned(),
            }
        }
        other => ParsedPipelineFrame::Other {
            frame_type: other.to_owned(),
        },
    }
}

#[cfg(test)]
mod shell_frame_parser_tests {
    use super::{parse_pipeline_frame, parse_rfc3339_ms};
    use crate::pipeline::types::ParsedPipelineFrame;

    #[test]
    fn silent_bot_subtitle_does_not_mask_a_request_or_filter_user_text() {
        let frame = parse_pipeline_frame(
            r#"{"type":"cards_changed","cards":[
            {"id":"b","kind":"bot","openAsks":1,"latestAnswerExcerpt":"HEARTBEAT_OK"},
            {"id":"u","kind":"user","latestAnswerExcerpt":"NO_REPLY"}]}"#,
        );
        let ParsedPipelineFrame::CardsChanged { cards } = frame else {
            panic!("missing cards")
        };
        assert_eq!(cards[0].subtitle, "");
        assert_eq!(cards[0].unread_count, 1);
        assert_eq!(cards[1].subtitle, "NO_REPLY");
    }

    #[test]
    fn real_host_shell_and_lifecycle_frames_never_drop_to_other() {
        let frames = [
            r#"{"type":"cards","subId":"s1","cards":[{"id":"t1","title":"One","status":"idle","updatedAt":"2026-12-20T00:00:00Z"}]}"#,
            r#"{"type":"card_changed","subId":"s1","card":{"id":"t2","title":"Two","status":"running","updatedAt":"2026-12-20T00:00:01Z"}}"#,
            r#"{"type":"cards_changed","subId":"s1","cards":[{"id":"t3","title":"Three","status":"needs_you","openAsks":1,"updatedAt":"2026-12-20T00:00:02Z"}]}"#,
            r#"{"type":"cards_reset","subId":"s1","reason":"epoch_changed","epoch":"ep-2"}"#,
            r#"{"type":"inbox","subId":"s2","items":[{"id":"dec-1","threadId":"t1","title":"Approve"}]}"#,
            r#"{"type":"projects","subId":"s3","projects":[{"id":"p1","title":"Main"}]}"#,
            r#"{"type":"fleet","subId":"s4","snapshot":{"machines":[]}}"#,
            r#"{"type":"fleet_summary","subId":"s5","seq":1,"machines":[],"alertCount":0}"#,
            r#"{"type":"host_status","subId":"s6","pressure":{"level":"normal"},"disk":{"level":"ok"},"admission":{"paused":false}}"#,
            r#"{"type":"bot_roster","subId":"s7","bots":[{"botId":"main","name":"GOAT","pinned":true}]}"#,
            r#"{"type":"usage","subId":"s8","snapshot":{"windows":[]}}"#,
            r#"{"type":"settings","subId":"s9","settings":{"keepAwakeWhileAgentsWork":true}}"#,
            r#"{"type":"thread_caught_up","subId":"s10","threadId":"t1","cursor":{"epoch":"e1","seq":5},"fold":{"activeRunId":null,"openRequests":[]}}"#,
            r#"{"type":"thread_event","subId":"s10","threadId":"t1","line":{"seq":6,"type":"request.opened","requestId":"req-1","kind":"approval","summary":"Run cmd"}}"#,
            r#"{"type":"thread_event","subId":"s10","threadId":"t1","line":{"seq":7,"type":"request.resolved","requestId":"req-1","outcome":"approved"}}"#,
            r#"{"type":"thread_event","subId":"s10","threadId":"t1","line":{"seq":8,"type":"proposed_plan","itemId":"plan-1"}}"#,
        ];

        for raw in frames {
            let parsed = parse_pipeline_frame(raw);
            assert!(
                !matches!(parsed, ParsedPipelineFrame::Other { .. }),
                "frame must be decoded, not dropped to Other: {raw} -> {parsed:?}"
            );
        }
    }

    #[test]
    fn rfc3339_parser_handles_utc_fractional_and_offsets() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:01.250Z"), Some(1_250));
        assert_eq!(parse_rfc3339_ms("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(
            parse_rfc3339_ms("2026-12-20T00:00:00Z"),
            Some(1_797_724_800_000)
        );
        assert_eq!(parse_rfc3339_ms("not-a-timestamp"), None);
    }
}
