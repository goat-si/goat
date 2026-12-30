//! Cold-start bot roster parsing & cache scope helpers (`IMG_3526` invariant support).

use serde_json::{Map, Value};

use crate::domains::bot_session::projections::{normalize_raw_thread_id, parse_rfc3339_utc};
use crate::domains::bot_session::types::{
    BotChatTabRecord, BotFaceSummary, BotModelSelection, BotProfileRecord, CachedHotShellBot,
    ThreadCardSummary,
};
use crate::mobile_ui_contracts::{
    derive_bot_face, is_no_reply_suppressed, validate_bot_avatar_path,
};

/// Canonical all-environments scope key matching RN/iOS `BotRosterDiskCache`.
pub const ALL_ENVIRONMENTS_SCOPE: &str = "__all__";
/// 7-day persisted roster cache TTL in milliseconds.
pub const BOT_ROSTER_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
/// Maximum number of cached scope envelopes retained in memory.
pub const BOT_ROSTER_CACHE_MAX_SCOPES: usize = 64;

/// Normalizes a roster scope key: empty/whitespace maps to `"__all__"`; explicit environment IDs
/// stay strictly isolated.
pub fn normalize_scope_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == ALL_ENVIRONMENTS_SCOPE {
        ALL_ENVIRONMENTS_SCOPE.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn sanitize_image_crop(raw: Option<&str>) -> Option<String> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "circle" => Some("circle".to_owned()),
        "rounded" => Some("rounded".to_owned()),
        "square" => Some("square".to_owned()),
        _ => None,
    }
}

pub(crate) fn normalize_face(bot_id: &str, raw: Option<&Map<String, Value>>) -> BotFaceSummary {
    let derived = derive_bot_face(bot_id);
    let Some(face) = raw else {
        return BotFaceSummary {
            shape: derived.shape.as_str().to_owned(),
            color: Some(derived.accent_hex.to_owned()),
            goat: false,
            image_url: None,
            image_crop: None,
        };
    };
    let goat = face.get("goat").and_then(Value::as_bool).unwrap_or(false);
    let shape = if goat {
        "goat".to_owned()
    } else {
        non_empty_str(face.get("shape")).unwrap_or_else(|| derived.shape.as_str().to_owned())
    };
    let color = non_empty_str(face.get("color")).or_else(|| Some(derived.accent_hex.to_owned()));
    let image_url = non_empty_str(face.get("imageUrl").or_else(|| face.get("image_url")))
        .and_then(|p| validate_bot_avatar_path(&p).ok());
    let image_crop = if image_url.is_some() {
        sanitize_image_crop(
            face.get("imageCrop")
                .or_else(|| face.get("image_crop"))
                .and_then(Value::as_str),
        )
    } else {
        None
    };
    BotFaceSummary {
        shape,
        color,
        goat,
        image_url,
        image_crop,
    }
}

fn parse_model_selection(obj: &Map<String, Value>) -> Option<BotModelSelection> {
    let instance_id = non_empty_str(obj.get("instanceId").or_else(|| obj.get("instance_id")))?;
    let model = non_empty_str(obj.get("model"))?;
    let reasoning_effort = obj
        .get("options")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter().filter_map(Value::as_object).find_map(|entry| {
                let id = entry.get("id").and_then(Value::as_str)?;
                if id == "reasoningEffort" {
                    non_empty_str(entry.get("value"))
                } else {
                    None
                }
            })
        });
    Some(BotModelSelection {
        instance_id,
        model,
        reasoning_effort,
    })
}

/// Parses a `BotProfile` JSON object from `bot_changed`, `bot_roster`, or `list_bots`.
///
/// Supports `botId` with automatic fallback to `id` so incremental frames from both GOAT 2 hosts
/// and cached hot-shell snapshots reconcile identically.
pub fn parse_bot_profile_value(
    environment_id: &str,
    row: &Value,
    is_remote_hub: bool,
    transport_environment_id: Option<&str>,
) -> Option<BotProfileRecord> {
    let obj = row.as_object()?;
    let bot_id = non_empty_str(obj.get("botId"))
        .or_else(|| non_empty_str(obj.get("bot_id")))
        .or_else(|| non_empty_str(obj.get("id")))?;
    let archived_at =
        non_empty_str(obj.get("archivedAt")).or_else(|| non_empty_str(obj.get("archived_at")));
    let is_archived = archived_at.is_some()
        || obj
            .get("isArchived")
            .and_then(Value::as_bool)
            .unwrap_or(false);

    let role = obj
        .get("role")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase);
    let is_main = match role.as_deref() {
        Some("main") => true,
        Some("member") => false,
        Some(_) => return None,
        None => obj.get("isMain").and_then(Value::as_bool).unwrap_or(false),
    };

    let name = non_empty_str(obj.get("name"))?;
    let purpose = non_empty_str(obj.get("purpose")).unwrap_or_default();
    let session_thread_id = non_empty_str(
        obj.get("sessionThreadId")
            .or_else(|| obj.get("session_thread_id")),
    )
    .map(|tid| normalize_raw_thread_id(&tid))
    .unwrap_or_default();

    let face = normalize_face(&bot_id, obj.get("face").and_then(Value::as_object));
    let default_model = obj
        .get("defaultModelSelection")
        .or_else(|| obj.get("default_model_selection"))
        .and_then(Value::as_object)
        .and_then(parse_model_selection);

    let chat_tabs: Vec<BotChatTabRecord> = obj
        .get("chatTabs")
        .or_else(|| obj.get("chat_tabs"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(idx, item)| {
                    let tab = item.as_object()?;
                    let tid = non_empty_str(tab.get("threadId").or_else(|| tab.get("thread_id")))
                        .map(|raw| normalize_raw_thread_id(&raw))?;
                    if tid.is_empty() {
                        return None;
                    }
                    let tab_id = non_empty_str(tab.get("tabId"))
                        .or_else(|| non_empty_str(tab.get("id")))
                        .unwrap_or_else(|| tid.clone());
                    let title = non_empty_str(tab.get("title"))
                        .unwrap_or_else(|| format!("Chat {}", idx + 2));
                    let closed_at =
                        non_empty_str(tab.get("closedAt").or_else(|| tab.get("closed_at")));
                    Some(BotChatTabRecord {
                        tab_id,
                        thread_id: tid,
                        title,
                        closed_at,
                        is_session: false,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(BotProfileRecord {
        bot_id,
        environment_id: environment_id.to_owned(),
        name,
        purpose,
        is_main,
        is_archived,
        session_thread_id,
        face,
        default_model,
        chat_tabs,
        is_remote_hub,
        transport_environment_id: transport_environment_id.map(str::to_owned),
    })
}

/// Converts a live `BotProfileRecord` into a compact `CachedHotShellBot` for persistence.
pub(crate) fn profile_to_cached(
    profile: &BotProfileRecord,
    last_activity_at_ms: Option<i64>,
) -> CachedHotShellBot {
    CachedHotShellBot {
        bot_id: profile.bot_id.clone(),
        environment_id: profile.environment_id.clone(),
        name: profile.name.clone(),
        purpose: profile.purpose.clone(),
        is_main: profile.is_main,
        session_thread_id: profile.session_thread_id.clone(),
        face: profile.face.clone(),
        last_activity_at_ms,
    }
}

/// Extracts a lightweight `ThreadCardSummary` from a canonical `goat2_contracts::ThreadCard`
/// (`card_changed` / `cards_changed`) or legacy mobile card object.
pub(crate) fn parse_thread_card_summary(
    obj: &Map<String, Value>,
    held: &std::collections::BTreeMap<String, ThreadCardSummary>,
) -> Option<ThreadCardSummary> {
    let raw_id = non_empty_str(obj.get("threadId")).or_else(|| non_empty_str(obj.get("id")))?;
    let thread_id = normalize_raw_thread_id(&raw_id);
    if thread_id.is_empty() {
        return None;
    }
    let bot_id = non_empty_str(obj.get("botId")).or_else(|| non_empty_str(obj.get("bot_id")));
    let is_archived = non_empty_str(obj.get("archivedAt")).is_some()
        || non_empty_str(obj.get("deletedAt")).is_some()
        || obj
            .get("isArchived")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || obj
            .get("isDeleted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    // A queued chat is about to work, unless its workspace could not be made (botStateOf in the web client).
    let preparation_failed = obj
        .get("workspace")
        .and_then(|workspace| workspace.get("preparation"))
        .and_then(Value::as_str)
        == Some("failed");
    let has_active_run =
        non_empty_str(obj.get("activeRunId").or_else(|| obj.get("active_run_id"))).is_some();
    let is_running = has_active_run
        || obj
            .get("isRunning")
            .or_else(|| obj.get("running"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || status == "running"
        || status == "working"
        || (status == "queued" && !preparation_failed);

    let needs_you_obj = obj
        .get("needsYou")
        .or_else(|| obj.get("needs_you"))
        .and_then(Value::as_object);
    let needs_you_kind = needs_you_obj
        .and_then(|ny| ny.get("kind"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    let is_usage_limit = needs_you_kind.as_deref() == Some("usage_limit");
    let needs_attention = status == "needs_you"
        || status == "waiting"
        || needs_you_obj.is_some()
        || obj
            .get("needsAttention")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || obj
            .get("hasPendingApprovals")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || obj
            .get("hasPendingUserInput")
            .and_then(Value::as_bool)
            .unwrap_or(false);

    let open_asks = obj.get("openAsks").and_then(Value::as_i64).unwrap_or(0);
    let unread = obj.get("unread").and_then(Value::as_bool).unwrap_or(false);
    let active_run_started_at_ms = parse_started_at_ms(obj);
    let latest_answer = non_empty_str(
        obj.get("latestAnswerExcerpt")
            .or_else(|| obj.get("lastMessagePreview")),
    )
    .map(|s| crate::internal_delivery::strip_citation_tags(&s).into_owned())
    .filter(|s| !s.trim().is_empty());
    let silent = latest_answer.as_deref().is_some_and(is_no_reply_suppressed);
    let time = |millis: &str, text: &str| {
        obj.get(millis)
            .and_then(Value::as_i64)
            .or_else(|| parse_time_ms(obj.get(text)))
    };
    let created_at_ms = time("createdAtMs", "createdAt");
    let mut last_activity_at_ms = time("lastActivityAtMs", "lastActivityAt")
        .or_else(|| parse_time_ms(obj.get("updatedAt")).filter(|_| created_at_ms.is_none()));
    // A legacy host can still advertise a control as its newest reply. A reused id must
    // never inherit words from another conversation.
    let (latest_answer, unread) = if silent {
        let prior = held.get(&thread_id).filter(|c| {
            created_at_ms.is_some() && c.created_at_ms == created_at_ms && c.bot_id == bot_id
        });
        last_activity_at_ms = prior.and_then(|c| c.last_activity_at_ms);
        (
            prior.and_then(|c| c.latest_answer.clone()),
            unread && (needs_attention || prior.is_some_and(|c| c.unread_count > 0)),
        )
    } else {
        (latest_answer, unread)
    };
    let unread_count = i32::try_from(open_asks.max(i64::from(unread))).unwrap_or(i32::MAX);

    Some(ThreadCardSummary {
        thread_id,
        bot_id,
        is_archived,
        is_running,
        needs_attention,
        is_usage_limit,
        unread_count,
        active_run_started_at_ms,
        latest_answer,
        // updatedAt also moves with a rename or a new model. It only stands in on cards from before both other times:
        // a card with a creation time and no activity was never used.
        last_activity_at_ms,
        created_at_ms,
    })
}

fn parse_time_ms(value: Option<&Value>) -> Option<i64> {
    let (secs, nanos) = parse_rfc3339_utc(value?.as_str()?.trim())?;
    Some(
        secs.saturating_mul(1_000)
            .saturating_add(i64::from(nanos / 1_000_000)),
    )
}

fn parse_started_at_ms(obj: &Map<String, Value>) -> Option<i64> {
    if let Some(val) = obj
        .get("activeRunStartedAt")
        .or_else(|| obj.get("active_run_started_at"))
    {
        if let Some(ms) = parse_time_ms(Some(val)) {
            return Some(ms);
        }
        if let Some(ms) = val.get("epochMillis").and_then(Value::as_i64) {
            return Some(ms);
        }
        if let Some(ms) = val.as_i64() {
            return Some(ms);
        }
    }
    obj.get("activeRunStartedAtMs")
        .or_else(|| obj.get("active_run_started_at_ms"))
        .and_then(Value::as_i64)
}
