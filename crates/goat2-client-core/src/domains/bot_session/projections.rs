// Parity-Pair: packages/goat2-client/runtime/scheduledTasks/scheduleLabel.ts
// Parity-Pair: packages/goat2-client/src/shared/scheduledTaskRun.ts
//! Projections for GoatBotFull chat tabs and routines.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::domains::bot_session::types::{
    BotChatTabRecord, BotChatTabsProjection, BotProfileRecord, BotRoutineProjection,
    BotSessionDomainError, RoutineRunOrigin, RoutineRunRecord, RoutineRunTone, RoutineScheduleKind,
};

/// Strips host-scoped (`env::thread`) and remote (`remote:<node>:<thread>`) prefixes to return
/// the raw thread identifier.
pub fn normalize_raw_thread_id(raw: &str) -> String {
    let trimmed = raw.trim();
    let unscoped = match trimmed.rsplit_once("::") {
        Some((_, tail)) => tail,
        None => trimmed,
    };
    if let Some(rest) = unscoped.strip_prefix("remote:")
        && let Some((_, tail)) = rest.split_once(':')
        && !tail.is_empty()
    {
        return tail.to_owned();
    }
    unscoped.to_owned()
}

/// Chronological RFC 3339 parser matching `goat2_contracts::bot_chat_tabs::parse_rfc3339_utc`.
pub(crate) fn parse_rfc3339_utc(s: &str) -> Option<(i64, u32)> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    if !matches!(b[10], b'T' | b't') {
        return None;
    }
    let y = s.get(0..4)?.parse::<i64>().ok()?;
    let m = s.get(5..7)?.parse::<i64>().ok()?;
    let d = s.get(8..10)?.parse::<i64>().ok()?;
    let hh = s.get(11..13)?.parse::<i64>().ok()?;
    let mm = s.get(14..16)?.parse::<i64>().ok()?;
    let ss = s.get(17..19)?.parse::<i64>().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let (yr, mp) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = yr.div_euclid(400);
    let yoe = yr.rem_euclid(400);
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut secs = days * 86_400 + hh * 3_600 + mm * 60 + ss;

    let mut idx = 19usize;
    let mut nanos = 0u32;
    if idx < b.len() && b[idx] == b'.' {
        idx += 1;
        let start = idx;
        let mut scale = 100_000_000u32;
        while idx < b.len() && b[idx].is_ascii_digit() {
            if scale > 0 {
                nanos += u32::from(b[idx] - b'0') * scale;
                scale /= 10;
            }
            idx += 1;
        }
        if idx == start {
            return None;
        }
    }
    if idx >= b.len() {
        return None;
    }
    match b[idx] {
        b'Z' | b'z' if idx + 1 == b.len() => Some((secs, nanos)),
        b'+' | b'-' if idx + 6 == b.len() && b[idx + 3] == b':' => {
            let sign = if b[idx] == b'+' { 1 } else { -1 };
            let off_h = s.get(idx + 1..idx + 3)?.parse::<i64>().ok()?;
            let off_m = s.get(idx + 4..idx + 6)?.parse::<i64>().ok()?;
            if off_h > 23 || off_m > 59 {
                return None;
            }
            secs -= sign * (off_h * 3_600 + off_m * 60);
            Some((secs, nanos))
        }
        _ => None,
    }
}

type ClosedAtOrderKey<'a> = (u8, Option<(i64, u32)>, &'a str);

fn closed_at_order_key(at: &str) -> ClosedAtOrderKey<'_> {
    match parse_rfc3339_utc(at) {
        Some(instant) => (1, Some(instant), ""),
        None => (0, None, at),
    }
}

/// Projects open chat tabs, closed-tab reopen metadata, and deterministic active thread resolution
/// mirroring `BotProfile::open_chats()` and `BotProfile::last_closed_chat()`.
pub fn project_bot_chat_tabs(
    profile: &BotProfileRecord,
    requested_active_thread_id: Option<&str>,
) -> BotChatTabsProjection {
    let session_tid = normalize_raw_thread_id(&profile.session_thread_id);
    let mut seen = BTreeSet::new();
    let mut open_tabs = Vec::new();

    if !session_tid.is_empty() && seen.insert(session_tid.clone()) {
        open_tabs.push(BotChatTabRecord {
            tab_id: session_tid.clone(),
            thread_id: session_tid.clone(),
            title: "Chat 1".to_owned(),
            closed_at: None,
            is_session: true,
        });
    }

    let mut closed_candidates: Vec<(ClosedAtOrderKey<'_>, usize, String)> = Vec::new();

    for (idx, tab) in profile.chat_tabs.iter().enumerate() {
        let tid = normalize_raw_thread_id(&tab.thread_id);
        if tid.is_empty() || tid == session_tid {
            continue;
        }
        if let Some(closed_at) = tab
            .closed_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            closed_candidates.push((closed_at_order_key(closed_at), idx, tid));
            continue;
        }
        if seen.insert(tid.clone()) {
            let tab_id = if tab.tab_id.trim().is_empty() {
                tid.clone()
            } else {
                tab.tab_id.trim().to_owned()
            };
            let title = if tab.title.trim().is_empty() {
                format!("Chat {}", idx + 2)
            } else {
                tab.title.trim().to_owned()
            };
            open_tabs.push(BotChatTabRecord {
                tab_id,
                thread_id: tid,
                title,
                closed_at: None,
                is_session: false,
            });
        }
    }

    let closed_tab_count = i32::try_from(closed_candidates.len()).unwrap_or(i32::MAX);
    let most_recent_closed_thread_id = closed_candidates
        .into_iter()
        .max_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, _, tid)| tid);

    let normalized_requested = requested_active_thread_id
        .map(normalize_raw_thread_id)
        .filter(|s| !s.is_empty());

    let active_tab = normalized_requested
        .as_deref()
        .and_then(|req| open_tabs.iter().find(|t| t.thread_id == req))
        .or_else(|| open_tabs.first());

    let (active_thread_id, active_tab_id) = match active_tab {
        Some(tab) => (tab.thread_id.clone(), tab.tab_id.clone()),
        None => (session_tid.clone(), session_tid.clone()),
    };

    BotChatTabsProjection {
        bot_id: profile.bot_id.clone(),
        environment_id: profile.environment_id.clone(),
        session_thread_id: session_tid,
        active_thread_id,
        active_tab_id,
        open_tabs,
        can_reopen_closed: closed_tab_count > 0,
        closed_tab_count,
        most_recent_closed_thread_id,
    }
}

/// Canonical schedule label matching RN `scheduleLabel.ts:7-44` and iOS `GoatBotRoutineSchedule`.
pub fn routine_schedule_label(schedule: &RoutineScheduleKind) -> String {
    match schedule {
        RoutineScheduleKind::Webhook => "On webhook".to_owned(),
        RoutineScheduleKind::Interval { every_ms } => {
            let seconds = (*every_ms).max(0) / 1_000;
            if seconds > 0 && seconds % 60 == 0 {
                format!("Every {} min", seconds / 60)
            } else {
                format!("Every {seconds} sec")
            }
        }
        RoutineScheduleKind::FixedTime {
            time_of_day,
            weekdays,
        } => {
            const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            let mut normalized: Vec<i32> = weekdays
                .iter()
                .copied()
                .filter(|d| (0..=6).contains(d))
                .collect();
            normalized.sort_unstable();
            normalized.dedup();
            let days = if normalized.is_empty() || normalized.len() == 7 {
                "Daily".to_owned()
            } else if normalized == [1, 2, 3, 4, 5] {
                "Weekdays".to_owned()
            } else {
                normalized
                    .iter()
                    .filter_map(|&d| usize::try_from(d).ok().and_then(|i| DAY_NAMES.get(i)))
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!("{days} at {time_of_day}")
        }
        RoutineScheduleKind::AppEvent {
            provider,
            event_type,
            ..
        } => {
            if event_type.is_empty() || event_type == "*" {
                format!("On {provider} event")
            } else {
                format!("On {provider} ({event_type})")
            }
        }
    }
}

/// Normalizes host run status (`"succeeded"` -> `"completed"`) and maps to RN presentation label/tone.
pub fn run_status_presentation(
    raw_status: &str,
    dispatch_failed: bool,
) -> (String, &'static str, RoutineRunTone) {
    let trimmed = raw_status.trim().to_ascii_lowercase();
    let normalized = if trimmed == "succeeded" {
        "completed".to_owned()
    } else {
        trimmed
    };
    let (label, tone) = match normalized.as_str() {
        "dispatching" => ("Dispatching", RoutineRunTone::Info),
        "queued" => ("Queued", RoutineRunTone::Info),
        "running" => ("Running", RoutineRunTone::Info),
        "completed" => ("Completed", RoutineRunTone::Success),
        "failed" => (
            if dispatch_failed {
                "Dispatch failed"
            } else {
                "Failed"
            },
            RoutineRunTone::Error,
        ),
        "interrupted" => ("Interrupted", RoutineRunTone::Warning),
        "cancelled" => ("Cancelled", RoutineRunTone::Outline),
        "rolled_back" => ("Rolled back", RoutineRunTone::Warning),
        _ => ("Outcome unavailable", RoutineRunTone::Outline),
    };
    (normalized, label, tone)
}

fn non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn decode_run_origin(raw: Option<&str>) -> Option<RoutineRunOrigin> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "schedule" | "scheduled" => Some(RoutineRunOrigin::Schedule),
        "manual" | "run_now" => Some(RoutineRunOrigin::Manual),
        "event" | "webhook" => Some(RoutineRunOrigin::Event),
        _ => None,
    }
}

fn decode_routine_run(obj: &Map<String, Value>) -> Option<RoutineRunRecord> {
    let firing_id = non_empty_str(obj.get("firingId"))
        .or_else(|| non_empty_str(obj.get("firing_id")))
        .or_else(|| non_empty_str(obj.get("runId")))
        .or_else(|| non_empty_str(obj.get("run_id")))?;
    let raw_status = obj.get("status").and_then(Value::as_str).unwrap_or("");
    let dispatch_failed = obj
        .get("dispatchStatus")
        .or_else(|| obj.get("dispatch_status"))
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("failed"));
    let (status, status_label, tone) = run_status_presentation(raw_status, dispatch_failed);
    let quiet = obj
        .get("notificationSuppressed")
        .or_else(|| obj.get("notification_suppressed"))
        .or_else(|| obj.get("quiet"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let origin = decode_run_origin(obj.get("origin").and_then(Value::as_str));
    let requested_at = non_empty_str(obj.get("requestedAt"))
        .or_else(|| non_empty_str(obj.get("startedAt")))
        .or_else(|| non_empty_str(obj.get("dispatchedAt")));
    let completed_at =
        non_empty_str(obj.get("completedAt")).or_else(|| non_empty_str(obj.get("finishedAt")));
    let error = non_empty_str(obj.get("error"));
    let reply_text = non_empty_str(obj.get("replyText")).or_else(|| error.clone());
    Some(RoutineRunRecord {
        firing_id,
        status,
        status_label: status_label.to_owned(),
        tone,
        quiet,
        dispatch_failed,
        origin,
        requested_at,
        completed_at,
        reply_text,
        error,
    })
}

fn decode_schedule(obj: &Map<String, Value>) -> Option<RoutineScheduleKind> {
    let kind = obj
        .get("type")
        .and_then(Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    match kind.as_str() {
        "interval" => {
            let every_ms = obj
                .get("everyMs")
                .or_else(|| obj.get("every_ms"))
                .and_then(Value::as_i64)
                .filter(|&v| v > 0)?;
            Some(RoutineScheduleKind::Interval { every_ms })
        }
        "fixed_time" | "fixedtime" => {
            let time_of_day = non_empty_str(obj.get("timeOfDay"))
                .or_else(|| non_empty_str(obj.get("time_of_day")))?;
            let mut weekdays: Vec<i32> = obj
                .get("weekdays")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_i64)
                        .filter_map(|v| i32::try_from(v).ok())
                        .filter(|d| (0..=6).contains(d))
                        .collect()
                })
                .unwrap_or_default();
            weekdays.sort_unstable();
            weekdays.dedup();
            Some(RoutineScheduleKind::FixedTime {
                time_of_day,
                weekdays,
            })
        }
        "webhook" => Some(RoutineScheduleKind::Webhook),
        "app_event" | "appevent" => {
            let provider = non_empty_str(obj.get("provider"))?;
            let connection_id = non_empty_str(obj.get("connectionId"))
                .or_else(|| non_empty_str(obj.get("connection_id")))
                .unwrap_or_default();
            let event_type = non_empty_str(obj.get("eventType"))
                .or_else(|| non_empty_str(obj.get("event_type")))
                .unwrap_or_else(|| "*".to_owned());
            Some(RoutineScheduleKind::AppEvent {
                provider,
                connection_id,
                event_type,
            })
        }
        _ => None,
    }
}

fn decode_routine_row(
    environment_id: &str,
    row: &Map<String, Value>,
    can_operate: bool,
    can_manage_trigger: bool,
) -> Option<BotRoutineProjection> {
    let scheduled_task_id = non_empty_str(row.get("scheduledTaskId"))
        .or_else(|| non_empty_str(row.get("scheduled_task_id")))
        .or_else(|| non_empty_str(row.get("id")))?;
    let schedule_obj = row.get("schedule").and_then(Value::as_object)?;
    let schedule = decode_schedule(schedule_obj)?;
    let schedule_label = routine_schedule_label(&schedule);
    let title = non_empty_str(row.get("title")).unwrap_or_else(|| "Routine".to_owned());
    let prompt = row
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let enabled = row.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let project_id = non_empty_str(row.get("projectId"))
        .or_else(|| non_empty_str(row.get("project_id")))
        .unwrap_or_else(|| "goat2-folder:/".to_owned());
    let bound_thread_id = non_empty_str(row.get("boundThreadId"))
        .or_else(|| non_empty_str(row.get("bound_thread_id")))
        .map(|tid| normalize_raw_thread_id(&tid))
        .filter(|tid| !tid.is_empty());
    let fresh_session = row
        .get("freshSession")
        .or_else(|| row.get("fresh_session"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let routine_mode =
        non_empty_str(row.get("routineMode")).or_else(|| non_empty_str(row.get("routine_mode")));
    let is_work_trigger = routine_mode
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("work"));
    let notification_policy = non_empty_str(row.get("notificationPolicy"))
        .or_else(|| non_empty_str(row.get("notification_policy")))
        .unwrap_or_else(|| "important_updates".to_owned());
    let next_run_at =
        non_empty_str(row.get("nextRunAt")).or_else(|| non_empty_str(row.get("next_run_at")));
    let last_run_at =
        non_empty_str(row.get("lastRunAt")).or_else(|| non_empty_str(row.get("last_run_at")));
    let last_run_status = non_empty_str(row.get("lastRunStatus"))
        .or_else(|| non_empty_str(row.get("last_run_status")))
        .map(|s| {
            let lower = s.to_ascii_lowercase();
            if lower == "succeeded" {
                "completed".to_owned()
            } else {
                lower
            }
        })
        .unwrap_or_else(|| "never".to_owned());
    let last_run = row
        .get("lastRun")
        .or_else(|| row.get("last_run"))
        .and_then(Value::as_object)
        .and_then(decode_routine_run);
    let last_error = ["lastRunError", "last_run_error"]
        .iter()
        .find_map(|key| non_empty_str(row.get(*key)))
        .or_else(|| last_run.as_ref().and_then(|run| run.error.clone()))
        .or_else(|| non_empty_str(row.get("lastError")));
    let recent_runs: Vec<RoutineRunRecord> = row
        .get("recentRuns")
        .or_else(|| row.get("recent_runs"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_object)
                .filter_map(decode_routine_run)
                .collect()
        })
        .unwrap_or_default();
    let recent_runs_incomplete = row
        .get("recentRunsIncomplete")
        .or_else(|| row.get("recent_runs_incomplete"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let run_count = row
        .get("runCount")
        .or_else(|| row.get("run_count"))
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);

    Some(BotRoutineProjection {
        scheduled_task_id,
        environment_id: environment_id.to_owned(),
        project_id,
        bound_thread_id,
        title,
        prompt,
        enabled,
        fresh_session,
        routine_mode,
        is_work_trigger,
        schedule,
        schedule_label,
        notification_policy,
        next_run_at,
        last_run_at,
        last_run_status,
        last_error,
        last_run,
        recent_runs,
        recent_runs_incomplete,
        run_count,
        can_operate,
        can_run_now: can_operate,
        can_manage_trigger,
    })
}

/// Parses `list_scheduled_tasks` or single-task JSON payloads into normalized routine projections.
pub fn parse_routines_from_json(
    environment_id: &str,
    raw_json: &str,
    can_operate: bool,
    can_manage_trigger: bool,
) -> Result<Vec<BotRoutineProjection>, BotSessionDomainError> {
    let root: Value =
        serde_json::from_str(raw_json).map_err(|e| BotSessionDomainError::InvalidJson {
            reason: e.to_string(),
        })?;
    let rows_slice: Vec<&Map<String, Value>> = if let Some(arr) = root.as_array() {
        arr.iter().filter_map(Value::as_object).collect()
    } else if let Some(obj) = root.as_object() {
        let nested_value = obj.get("value").and_then(Value::as_object);
        let arr_opt = obj
            .get("tasks")
            .or_else(|| obj.get("scheduledTasks"))
            .or_else(|| obj.get("routines"))
            .or_else(|| obj.get("items"))
            .or_else(|| {
                nested_value.and_then(|v| {
                    v.get("tasks")
                        .or_else(|| v.get("scheduledTasks"))
                        .or_else(|| v.get("routines"))
                        .or_else(|| v.get("items"))
                })
            })
            .and_then(Value::as_array);
        if let Some(arr) = arr_opt {
            arr.iter().filter_map(Value::as_object).collect()
        } else if let Some(single) = obj
            .get("task")
            .or_else(|| obj.get("scheduledTask"))
            .or_else(|| nested_value.and_then(|v| v.get("task").or_else(|| v.get("scheduledTask"))))
            .and_then(Value::as_object)
        {
            vec![single]
        } else if obj.contains_key("scheduledTaskId") || obj.contains_key("scheduled_task_id") {
            vec![obj]
        } else {
            Vec::new()
        }
    } else {
        return Err(BotSessionDomainError::InvalidJson {
            reason: "expected JSON object or array for routines".to_owned(),
        });
    };

    Ok(rows_slice
        .into_iter()
        .filter_map(|row| decode_routine_row(environment_id, row, can_operate, can_manage_trigger))
        .collect())
}
