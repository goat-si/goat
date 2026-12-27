//! Low-level `RawValue` primitives, RFC 8259 last-key-wins borrowed struct macro, RFC 3339 time
//! helpers, and zero-re-serialization card & log decoders backing [`super::parser`].

use std::borrow::Cow;

use goat2_client_core::pipeline::types::{
    MAX_SHELL_CARD_JSON_BYTES, ParsedShellCard, ThreadLifecycleEvent,
};
use serde_json::value::RawValue;

/// Declare a borrowed single-pass `RawValue` struct whose `Deserialize` implementation uses a
/// lightweight `MapAccess` visitor with RFC 8259 **last-key-wins** semantics (matching
/// `serde_json::Value` and `goat2_client_core::pipeline::parse_pipeline_frame`, never rejecting
/// duplicate keys as `invalid_json`).
macro_rules! raw_last_key_wins_struct {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident<'a> {
            $( $field_vis:vis $field:ident : $json_key:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Default)]
        $vis struct $name<'a> {
            $( $field_vis $field: Option<&'a serde_json::value::RawValue>, )+
        }

        impl<'de: 'a, 'a> serde::Deserialize<'de> for $name<'a> {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                struct MapVisitor<'a>(std::marker::PhantomData<&'a ()>);

                impl<'de: 'a, 'a> serde::de::Visitor<'de> for MapVisitor<'a> {
                    type Value = $name<'a>;

                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("a JSON object")
                    }

                    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
                    where
                        A: serde::de::MapAccess<'de>,
                    {
                        let mut out = $name::default();
                        while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                            let val = map.next_value::<&'de serde_json::value::RawValue>()?;
                            match key.as_ref() {
                                $( $json_key => out.$field = Some(val), )+
                                _ => {}
                            }
                        }
                        Ok(out)
                    }
                }

                deserializer.deserialize_map(MapVisitor(std::marker::PhantomData))
            }
        }
    };
}

pub(super) use raw_last_key_wins_struct;

pub(super) fn is_non_null(raw: Option<&RawValue>) -> bool {
    raw.is_some_and(|r| r.get().trim() != "null")
}

pub(super) fn is_json_object(raw: Option<&RawValue>) -> bool {
    raw.is_some_and(|r| r.get().trim_start().starts_with('{'))
}

pub(super) fn is_json_array(raw: Option<&RawValue>) -> bool {
    raw.is_some_and(|r| r.get().trim_start().starts_with('['))
}

pub(super) fn raw_cow_str<'a>(raw: Option<&'a RawValue>) -> Option<Cow<'a, str>> {
    let r = raw?;
    if !r.get().trim_start().starts_with('"') {
        return None;
    }
    serde_json::from_str::<Cow<'a, str>>(r.get()).ok()
}

pub(super) fn raw_non_empty_str(raw: Option<&RawValue>) -> Option<String> {
    let s = raw_cow_str(raw)?;
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn raw_bool(raw: Option<&RawValue>) -> Option<bool> {
    let s = raw?.get().trim();
    match s {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub(super) fn raw_u64(raw: Option<&RawValue>) -> Option<u64> {
    serde_json::from_str::<u64>(raw?.get()).ok()
}

pub(super) fn raw_i64(raw: Option<&RawValue>) -> Option<i64> {
    serde_json::from_str::<i64>(raw?.get()).ok()
}

pub(super) fn raw_u32(raw: Option<&RawValue>) -> Option<u32> {
    raw_u64(raw).and_then(|v| u32::try_from(v).ok())
}

raw_last_key_wins_struct! {
    struct RawMachineObj<'a> {
        node_id: "nodeId",
        id: "id",
        environment_id: "environmentId",
    }
}

pub(super) fn extract_machine_id(raw: Option<&RawValue>) -> Option<String> {
    let r = raw?;
    let trimmed = r.get().trim_start();
    if trimmed.starts_with('"') {
        return raw_non_empty_str(Some(r));
    }
    if trimmed.starts_with('{')
        && let Ok(obj) = serde_json::from_str::<RawMachineObj<'_>>(r.get())
    {
        return raw_non_empty_str(obj.node_id)
            .or_else(|| raw_non_empty_str(obj.id))
            .or_else(|| raw_non_empty_str(obj.environment_id));
    }
    None
}

/// Pure UTC RFC 3339 millisecond timestamp formatter (Howard Hinnant civil-from-days), used as
/// fallback when a host `ping` frame omits `at`.
pub(super) fn format_rfc3339_utc_ms(now_ms: u64) -> String {
    let total_secs = (now_ms / 1_000) as i64;
    let millis = now_ms % 1_000;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Pure RFC 3339 timestamp parser returning Unix epoch milliseconds (mirrors client-core).
fn parse_rfc3339_ms(input: &str) -> Option<i64> {
    let b = input.trim().as_bytes();
    if b.len() < 20 {
        return None;
    }
    let dig = |idx: usize| -> Option<i64> {
        let c = *b.get(idx)?;
        c.is_ascii_digit().then(|| i64::from(c - b'0'))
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

raw_last_key_wins_struct! {
    struct RawThreadCard<'a> {
        id: "id",
        thread_id: "threadId",
        machine: "machine",
        environment_id: "environmentId",
        title: "title",
        kind: "kind",
        latest_answer_excerpt: "latestAnswerExcerpt",
        preview: "preview",
        subtitle: "subtitle",
        project_id: "projectId",
        archived_at: "archivedAt",
        archived: "archived",
        pinned: "pinned",
        pinned_at: "pinnedAt",
        parent_thread_id: "parentThreadId",
        parent: "parent",
        launched_by: "launchedBy",
        forked_from: "forkedFrom",
        needs_you: "needsYou",
        open_asks: "openAsks",
        open_resends: "openResends",
        unread: "unread",
        unread_count: "unreadCount",
        status: "status",
        active_run_id: "activeRunId",
        is_running: "isRunning",
        owned: "owned",
        updated_at_ms: "updatedAtMs",
        sort_ts_ms: "sortTsMs",
        last_activity_at_ms: "lastActivityAtMs",
        last_activity_at: "lastActivityAt",
        updated_at: "updatedAt",
    }
}

fn extract_lineage_fields(
    parent_thread_id_raw: Option<&RawValue>,
    parent_raw: Option<&RawValue>,
    launched_by_raw: Option<&RawValue>,
    forked_from_raw: Option<&RawValue>,
) -> (Option<String>, Option<String>) {
    let extract_ref_thread = |raw: Option<&RawValue>| -> Option<(String, Option<String>)> {
        let r = raw?;
        let s = r.get().trim_start();
        if s.starts_with('"') {
            return raw_non_empty_str(Some(r)).map(|id| (id, None));
        }
        if s.starts_with('{')
            && let Ok(obj) = serde_json::from_str::<RawThreadRef<'_>>(r.get())
        {
            return raw_non_empty_str(obj.thread_id)
                .map(|id| (id, raw_non_empty_str(obj.environment_id)));
        }
        None
    };

    let launched = extract_ref_thread(launched_by_raw);
    let parent_ref = extract_ref_thread(parent_raw);
    let forked_ref = extract_ref_thread(forked_from_raw);

    let parent_thread_id = raw_non_empty_str(parent_thread_id_raw)
        .or_else(|| parent_ref.as_ref().map(|(id, _)| id.clone()))
        .or_else(|| launched.as_ref().map(|(id, _)| id.clone()))
        .or_else(|| forked_ref.as_ref().map(|(id, _)| id.clone()));

    let launcher_key = launched
        .map(|(tid, env)| {
            if let Some(env_id) = env {
                format!("{env_id}:{tid}")
            } else {
                goat2_client_core::indexes::child_list_key(&tid)
            }
        })
        .or_else(|| parent_thread_id.clone());

    (parent_thread_id, launcher_key)
}

pub(super) fn parse_thread_card_raw(raw: &RawValue) -> Option<ParsedShellCard> {
    let raw_slice = raw.get();
    if !raw_slice.trim_start().starts_with('{') {
        return None;
    }
    let obj = serde_json::from_str::<RawThreadCard<'_>>(raw_slice).ok()?;
    let thread_id = raw_non_empty_str(obj.id).or_else(|| raw_non_empty_str(obj.thread_id))?;
    let environment_id =
        extract_machine_id(obj.machine).or_else(|| raw_non_empty_str(obj.environment_id));
    let title = raw_non_empty_str(obj.title).unwrap_or_else(|| thread_id.clone());
    let subtitle = obj
        .latest_answer_excerpt
        .or(obj.preview)
        .or(obj.subtitle)
        .and_then(|v| raw_cow_str(Some(v)))
        .map(Cow::into_owned)
        .unwrap_or_default();
    let silent = raw_cow_str(obj.kind).as_deref() == Some("bot")
        && goat2_client_core::mobile_ui_contracts::is_no_reply_suppressed(&subtitle);
    let subtitle = if silent { String::new() } else { subtitle };
    let project_id = raw_non_empty_str(obj.project_id).unwrap_or_default();
    let is_archived =
        raw_non_empty_str(obj.archived_at).is_some() || raw_bool(obj.archived).unwrap_or(false);
    let is_pinned = raw_bool(obj.pinned).unwrap_or(false)
        || raw_non_empty_str(obj.pinned_at).is_some()
        || raw_i64(obj.pinned_at).is_some_and(|v| v > 0);
    let (parent_thread_id, launcher_key) = extract_lineage_fields(
        obj.parent_thread_id,
        obj.parent,
        obj.launched_by,
        obj.forked_from,
    );
    let has_needs_you_field =
        is_json_object(obj.needs_you) || raw_bool(obj.needs_you).unwrap_or(false);
    let open_asks = raw_u32(obj.open_asks).unwrap_or(0);
    let open_resends = raw_u32(obj.open_resends).unwrap_or(0);
    let unread_flag = raw_bool(obj.unread).unwrap_or(false);
    let unread_count = raw_u32(obj.unread_count).unwrap_or_else(|| {
        open_asks
            .saturating_add(open_resends)
            .max(u32::from(unread_flag))
    });

    let unread_count = if silent {
        open_asks.saturating_add(open_resends)
    } else {
        unread_count
    };
    let raw_status = raw_non_empty_str(obj.status);
    let has_active_run = raw_non_empty_str(obj.active_run_id).is_some();
    let needs_you = !is_archived
        && (has_needs_you_field
            || matches!(raw_status.as_deref(), Some("needs_you" | "waiting"))
            || open_asks > 0
            || open_resends > 0);
    let is_running = !is_archived
        && (raw_status.as_deref() == Some("running")
            || has_active_run
            || raw_bool(obj.is_running).unwrap_or(false));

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

    let owned = raw_bool(obj.owned).unwrap_or(true);
    let sort_ts_ms = raw_i64(obj.updated_at_ms)
        .or_else(|| raw_i64(obj.sort_ts_ms))
        .or_else(|| raw_i64(obj.last_activity_at_ms))
        .or_else(|| raw_non_empty_str(obj.last_activity_at).and_then(|s| parse_rfc3339_ms(&s)))
        .or_else(|| raw_non_empty_str(obj.updated_at).and_then(|s| parse_rfc3339_ms(&s)));

    // Single-pass zero-re-serialization: reuse the exact wire JSON slice when within cap!
    let json_blob = if raw_slice.len() <= MAX_SHELL_CARD_JSON_BYTES {
        raw_slice.to_owned()
    } else {
        serde_json::json!({
            "id": thread_id,
            "title": title,
            "status": status,
            "needsYou": needs_you,
            "isRunning": is_running,
            "archived": is_archived,
        })
        .to_string()
    };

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

raw_last_key_wins_struct! {
    struct RawBotCard<'a> {
        bot_id: "botId",
        id: "id",
        machine: "machine",
        environment_id: "environmentId",
        name: "name",
        title: "title",
        purpose: "purpose",
        role_summary: "roleSummary",
        subtitle: "subtitle",
        archived_at: "archivedAt",
        archived: "archived",
        pinned: "pinned",
        status: "status",
        unread_count: "unreadCount",
        updated_at_ms: "updatedAtMs",
        updated_at: "updatedAt",
    }
}

pub(super) fn parse_bot_card_raw(raw: &RawValue) -> Option<ParsedShellCard> {
    let raw_slice = raw.get();
    if !raw_slice.trim_start().starts_with('{') {
        return None;
    }
    let obj = serde_json::from_str::<RawBotCard<'_>>(raw_slice).ok()?;
    let bot_id = raw_non_empty_str(obj.bot_id).or_else(|| raw_non_empty_str(obj.id))?;
    let thread_id = if bot_id.starts_with("bot:") {
        bot_id.clone()
    } else {
        format!("bot:{bot_id}")
    };
    let environment_id =
        extract_machine_id(obj.machine).or_else(|| raw_non_empty_str(obj.environment_id));
    let title = raw_non_empty_str(obj.name)
        .or_else(|| raw_non_empty_str(obj.title))
        .unwrap_or_else(|| bot_id.clone());
    let subtitle = raw_non_empty_str(obj.purpose)
        .or_else(|| raw_non_empty_str(obj.role_summary))
        .or_else(|| raw_non_empty_str(obj.subtitle))
        .unwrap_or_default();
    let is_archived =
        raw_non_empty_str(obj.archived_at).is_some() || raw_bool(obj.archived).unwrap_or(false);
    let pinned = raw_bool(obj.pinned).unwrap_or(false);
    let status = if is_archived {
        "archived".to_owned()
    } else {
        raw_non_empty_str(obj.status).unwrap_or_else(|| {
            if pinned {
                "pinned".to_owned()
            } else {
                "idle".to_owned()
            }
        })
    };
    let unread_count = raw_u32(obj.unread_count).unwrap_or(0);
    let sort_ts_ms = raw_i64(obj.updated_at_ms)
        .or_else(|| raw_non_empty_str(obj.updated_at).and_then(|s| parse_rfc3339_ms(&s)));
    let json_blob = if raw_slice.len() <= MAX_SHELL_CARD_JSON_BYTES {
        raw_slice.to_owned()
    } else {
        serde_json::json!({
            "botId": bot_id,
            "name": title,
            "status": status,
            "pinned": pinned,
        })
        .to_string()
    };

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

raw_last_key_wins_struct! {
    struct RawItemRef<'a> {
        id: "id",
        item_type: "type",
    }
}

raw_last_key_wins_struct! {
    struct RawLogLine<'a> {
        line_type: "type",
        seq: "seq",
        run_id: "runId",
        item: "item",
        item_id: "itemId",
        item_type: "itemType",
        id: "id",
        outcome: "outcome",
        status: "status",
        request_id: "requestId",
        kind: "kind",
        summary: "summary",
    }
}

pub(super) struct LogLineFields<'a> {
    pub(super) seq: Option<&'a RawValue>,
    pub(super) run_id: Option<&'a RawValue>,
    pub(super) item: Option<&'a RawValue>,
    pub(super) item_id: Option<&'a RawValue>,
    pub(super) item_type: Option<&'a RawValue>,
    pub(super) id: Option<&'a RawValue>,
    pub(super) outcome: Option<&'a RawValue>,
    pub(super) status: Option<&'a RawValue>,
    pub(super) request_id: Option<&'a RawValue>,
    pub(super) kind: Option<&'a RawValue>,
    pub(super) summary: Option<&'a RawValue>,
}

pub(super) fn decode_log_line_fields(
    line_type: &str,
    f: &LogLineFields<'_>,
) -> Option<ThreadLifecycleEvent> {
    let seq = raw_u64(f.seq);
    let run_id = raw_non_empty_str(f.run_id);
    let parsed_item = f
        .item
        .filter(|r| r.get().trim_start().starts_with('{'))
        .and_then(|r| serde_json::from_str::<RawItemRef<'_>>(r.get()).ok());

    match line_type {
        "run.started" => Some(ThreadLifecycleEvent::RunStarted { run_id, seq }),
        "item.completed" => {
            let resolved_id = parsed_item
                .as_ref()
                .and_then(|it| raw_non_empty_str(it.id))
                .or_else(|| raw_non_empty_str(f.item_id))?;
            let resolved_type = parsed_item
                .as_ref()
                .and_then(|it| raw_non_empty_str(it.item_type))
                .or_else(|| raw_non_empty_str(f.item_type));
            Some(ThreadLifecycleEvent::ItemCompleted {
                run_id,
                item_id: resolved_id,
                item_type: resolved_type,
                seq,
            })
        }
        "run.finished" => {
            let resolved_outcome =
                raw_non_empty_str(f.outcome).or_else(|| raw_non_empty_str(f.status));
            Some(ThreadLifecycleEvent::RunFinished {
                run_id,
                outcome: resolved_outcome,
                seq,
            })
        }
        "request.opened" => {
            let req_id = raw_non_empty_str(f.request_id)?;
            Some(ThreadLifecycleEvent::RequestOpened {
                request_id: req_id,
                run_id,
                kind: raw_non_empty_str(f.kind),
                summary: raw_non_empty_str(f.summary),
                seq,
            })
        }
        "request.resolved" => {
            let req_id = raw_non_empty_str(f.request_id)?;
            Some(ThreadLifecycleEvent::RequestResolved {
                request_id: req_id,
                outcome: raw_non_empty_str(f.outcome),
                seq,
            })
        }
        "proposed_plan" => {
            let resolved_id = raw_non_empty_str(f.item_id)
                .or_else(|| raw_non_empty_str(f.id))
                .or_else(|| parsed_item.as_ref().and_then(|it| raw_non_empty_str(it.id)));
            Some(ThreadLifecycleEvent::ProposedPlan {
                item_id: resolved_id,
                run_id,
                seq,
            })
        }
        _ => None,
    }
}

pub(super) fn parse_log_line_raw(raw: &RawValue) -> Option<ThreadLifecycleEvent> {
    if !raw.get().trim_start().starts_with('{') {
        return None;
    }
    let obj = serde_json::from_str::<RawLogLine<'_>>(raw.get()).ok()?;
    let line_type = raw_cow_str(obj.line_type)?;
    decode_log_line_fields(
        line_type.as_ref(),
        &LogLineFields {
            seq: obj.seq,
            run_id: obj.run_id,
            item: obj.item,
            item_id: obj.item_id,
            item_type: obj.item_type,
            id: obj.id,
            outcome: obj.outcome,
            status: obj.status,
            request_id: obj.request_id,
            kind: obj.kind,
            summary: obj.summary,
        },
    )
}

raw_last_key_wins_struct! {
    struct RawOpenReqObj<'a> {
        request_id: "requestId",
        id: "id",
    }
}

pub(super) fn parse_open_requests(raw: Option<&RawValue>) -> (Option<bool>, Vec<String>) {
    let Some(r) = raw else {
        return (None, Vec::new());
    };
    let trimmed = r.get().trim_start();
    if trimmed.starts_with('[')
        && let Ok(arr) = serde_json::from_str::<Vec<&RawValue>>(r.get())
    {
        let ids: Vec<String> = arr
            .iter()
            .filter_map(|elem| {
                let s = elem.get().trim_start();
                if s.starts_with('{') {
                    serde_json::from_str::<RawOpenReqObj<'_>>(elem.get())
                        .ok()
                        .and_then(|o| {
                            raw_non_empty_str(o.request_id).or_else(|| raw_non_empty_str(o.id))
                        })
                } else {
                    raw_non_empty_str(Some(*elem))
                }
            })
            .collect();
        return (Some(!arr.is_empty()), ids);
    }
    if trimmed.starts_with('{')
        && let Ok(map) =
            serde_json::from_str::<std::collections::BTreeMap<String, &RawValue>>(r.get())
    {
        let ids: Vec<String> = map
            .keys()
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .collect();
        return (Some(!map.is_empty()), ids);
    }
    (None, Vec::new())
}

raw_last_key_wins_struct! {
    struct RawThreadRef<'a> {
        thread_id: "threadId",
        environment_id: "environmentId",
    }
}

raw_last_key_wins_struct! {
    struct RawCardV3Combined<'a> {
        pinned: "pinned",
        pinned_at: "pinnedAt",
        needs_you: "needsYou",
        open_asks: "openAsks",
        open_resends: "openResends",
        is_running: "isRunning",
        active_run_id: "activeRunId",
        archived: "archived",
        archived_at: "archivedAt",
        status: "status",
        unread: "unread",
        unread_count: "unreadCount",
        parent_thread_id: "parentThreadId",
        parent: "parent",
        launched_by: "launchedBy",
        forked_from: "forkedFrom",
    }
}

/// Top-level priority/lifecycle flags decoded from a card's raw JSON blob via single-pass
/// `RawValue` (RFC 8259 last-key-wins, zero nested false positives).
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct CardV3Meta {
    pub(super) pinned: bool,
    pub(super) archived: bool,
    pub(super) needs_you: bool,
    pub(super) running: bool,
    pub(super) unread: bool,
}

/// Extracts both [`CardV3Meta`] and `(parent_thread_id, launcher_key)` in a single `RawValue` pass.
pub(super) fn extract_card_v3_meta_and_lineage(
    json_blob: &str,
) -> (CardV3Meta, Option<String>, Option<String>) {
    if !json_blob.trim_start().starts_with('{') {
        return (CardV3Meta::default(), None, None);
    }
    let Ok(obj) = serde_json::from_str::<RawCardV3Combined<'_>>(json_blob) else {
        return (CardV3Meta::default(), None, None);
    };
    let pinned = raw_bool(obj.pinned).unwrap_or(false)
        || raw_non_empty_str(obj.pinned_at).is_some()
        || raw_i64(obj.pinned_at).is_some_and(|v| v > 0);
    let archived = raw_bool(obj.archived).unwrap_or(false)
        || raw_non_empty_str(obj.archived_at).is_some()
        || raw_i64(obj.archived_at).is_some_and(|v| v > 0);
    let raw_status = raw_non_empty_str(obj.status);
    let has_needs_you_field =
        is_json_object(obj.needs_you) || raw_bool(obj.needs_you).unwrap_or(false);
    let open_asks = raw_u32(obj.open_asks).unwrap_or(0);
    let open_resends = raw_u32(obj.open_resends).unwrap_or(0);
    let needs_you = !archived
        && (has_needs_you_field
            || matches!(raw_status.as_deref(), Some("needs_you" | "waiting"))
            || open_asks > 0
            || open_resends > 0);
    let running = !archived
        && (raw_status.as_deref() == Some("running")
            || raw_non_empty_str(obj.active_run_id).is_some()
            || raw_bool(obj.is_running).unwrap_or(false));
    let unread = raw_bool(obj.unread).unwrap_or(false)
        || raw_u32(obj.unread_count).unwrap_or(0) > 0
        || open_asks > 0
        || open_resends > 0;
    let (parent_thread_id, launcher_key) = extract_lineage_fields(
        obj.parent_thread_id,
        obj.parent,
        obj.launched_by,
        obj.forked_from,
    );
    (
        CardV3Meta {
            pinned,
            archived,
            needs_you,
            running,
            unread,
        },
        parent_thread_id,
        launcher_key,
    )
}
