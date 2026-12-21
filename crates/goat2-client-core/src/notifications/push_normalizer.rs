//! Canonical APNs + FCM push notification & deep-link normalizer (`Wave 19-R R-19D`).
//!
//! Normalizes raw APNs (`userInfo` JSON) and FCM (`RemoteMessage.data` JSON or string map)
//! payloads into one deterministic [`CanonicalPushRoute`] enum, including threadId-less
//! `bot_reply` / `needs_you`, `decision`, `handoff`, `pr`, `artifact`, `machineId`/`nodeId`,
//! and `url`/`deepLink` with fail-closed security validation.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::push_url::{build_canonical_path, parse_push_url_route, validate_repo_slug};
use super::router::canonicalize_id;
use super::{NotificationError, PushPlatform};

/// Hard byte ceiling on raw APNs/FCM push JSON payloads parsed by the normalizer.
pub const MAX_PUSH_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_PUSH_BADGE_COUNT: u64 = 1_000_000;

/// One canonical navigation route normalized from APNs or FCM push notification payloads.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CanonicalPushRoute {
    Thread {
        environment_id: Option<String>,
        machine_id: Option<String>,
        thread_id: String,
        message_id: Option<String>,
    },
    Bot {
        environment_id: Option<String>,
        machine_id: Option<String>,
        bot_id: Option<String>,
        thread_id: Option<String>,
    },
    Decision {
        environment_id: Option<String>,
        machine_id: Option<String>,
        decision_id: Option<String>,
        request_id: Option<String>,
        thread_id: Option<String>,
    },
    Handoff {
        environment_id: Option<String>,
        machine_id: Option<String>,
        handoff_id: Option<String>,
        thread_id: Option<String>,
    },
    PullRequest {
        environment_id: Option<String>,
        machine_id: Option<String>,
        repository: Option<String>,
        number: Option<u64>,
        host: Option<String>,
        thread_id: Option<String>,
    },
    Artifact {
        environment_id: Option<String>,
        machine_id: Option<String>,
        artifact_id: String,
        thread_id: Option<String>,
    },
    Inbox {
        environment_id: Option<String>,
        machine_id: Option<String>,
        filter: Option<String>,
    },
    Pairing {
        invite_code: Option<String>,
        relay_hint: Option<String>,
    },
    Settings {
        section: Option<String>,
    },
    SilentDismiss {
        environment_id: Option<String>,
        machine_id: Option<String>,
        thread_id: Option<String>,
        request_id: Option<String>,
        badge_count: Option<u32>,
    },
    Ignore {
        reason: String,
    },
}

/// Complete normalized metadata and canonical route extracted from a raw APNs or FCM push payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedPushNotification {
    pub platform: Option<PushPlatform>,
    pub event_id: Option<String>,
    pub kind: Option<String>,
    pub environment_id: Option<String>,
    pub machine_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    pub badge_count: Option<u32>,
    pub route: CanonicalPushRoute,
    pub canonical_path: Option<String>,
}

/// Normalizes a raw APNs or FCM JSON object payload into one [`NormalizedPushNotification`].
pub fn normalize_push_payload_json(
    platform: Option<PushPlatform>,
    payload_json: &str,
) -> Result<NormalizedPushNotification, NotificationError> {
    if payload_json.is_empty() || payload_json.len() > MAX_PUSH_PAYLOAD_BYTES {
        return Err(NotificationError::InvalidPayload {
            reason: format!("push payload must be 1..={MAX_PUSH_PAYLOAD_BYTES} bytes"),
        });
    }
    let root: Value =
        serde_json::from_str(payload_json).map_err(|_| NotificationError::InvalidPayload {
            reason: "push payload is not valid JSON".into(),
        })?;
    let Some(obj) = root.as_object() else {
        return Err(NotificationError::InvalidPayload {
            reason: "push payload root must be a JSON object".into(),
        });
    };
    normalize_push_object(platform, obj)
}

/// Normalizes a flat string key-value push payload (e.g. Android FCM `RemoteMessage.data` or
/// flattened APNs `userInfo`) into one [`NormalizedPushNotification`].
pub fn normalize_push_payload_map<'a, I>(
    platform: Option<PushPlatform>,
    entries: I,
) -> Result<NormalizedPushNotification, NotificationError>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut obj = Map::new();
    let mut approx_bytes = 0usize;
    for (k, v) in entries {
        approx_bytes = approx_bytes.saturating_add(k.len().saturating_add(v.len()));
        if approx_bytes > MAX_PUSH_PAYLOAD_BYTES {
            return Err(NotificationError::InvalidPayload {
                reason: format!("push payload exceeds {MAX_PUSH_PAYLOAD_BYTES} bytes"),
            });
        }
        obj.insert(k.to_owned(), Value::String(v.to_owned()));
    }
    normalize_push_object(platform, &obj)
}

fn normalize_push_object(
    platform: Option<PushPlatform>,
    root: &Map<String, Value>,
) -> Result<NormalizedPushNotification, NotificationError> {
    let mut flat = Map::new();
    for container in ["data", "goat"] {
        match root.get(container) {
            Some(Value::Object(nested)) => {
                for (k, v) in nested {
                    flat.insert(k.clone(), v.clone());
                }
            }
            Some(Value::String(raw_nested)) if raw_nested.trim_start().starts_with('{') => {
                if let Ok(Value::Object(nested)) = serde_json::from_str::<Value>(raw_nested) {
                    for (k, v) in nested {
                        flat.insert(k, v);
                    }
                }
            }
            _ => {}
        }
    }
    for (k, v) in root {
        if k != "aps" && k != "data" && k != "goat" {
            flat.insert(k.clone(), v.clone());
        }
    }

    let aps = root.get("aps").and_then(Value::as_object);
    let aps_thread_raw = aps
        .and_then(|a| a.get("thread-id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (aps_env, aps_thread) = match aps_thread_raw {
        Some(raw) => match raw.split_once(':') {
            Some((e, t)) if !e.is_empty() && !t.is_empty() => (Some(e), Some(t)),
            _ => (None, Some(raw)),
        },
        None => (None, None),
    };

    let kind = first_str(
        &flat,
        &["kind", "type", "eventKind", "event_kind", "category"],
    )
    .map(|s| s.to_ascii_lowercase());
    let reason = first_str(&flat, &["reason"]).map(|s| s.to_ascii_lowercase());
    let event_id = opt_id(
        "event_id",
        first_str(
            &flat,
            &[
                "eventId",
                "event_id",
                "notificationId",
                "notification_id",
                "google.message_id",
            ],
        ),
    )?;
    let machine_id = opt_id(
        "machine_id",
        first_str(&flat, &["machineId", "machine_id", "nodeId", "node_id"]),
    )?;
    let explicit_env = opt_id(
        "environment_id",
        first_str(
            &flat,
            &[
                "environmentId",
                "environment_id",
                "rosterEnvironmentId",
                "roster_environment_id",
                "hostId",
                "host_id",
            ],
        ),
    )?;
    let environment_id = explicit_env
        .or_else(|| machine_id.clone())
        .or_else(|| aps_env.and_then(|v| canonicalize_id("environment_id", v).ok()));
    let thread_id = match first_str(&flat, &["threadId", "thread_id"]) {
        Some(raw) => Some(canonicalize_id("thread_id", raw)?),
        None => aps_thread.and_then(|v| canonicalize_id("thread_id", v).ok()),
    };
    let bot_id = opt_id("bot_id", first_str(&flat, &["botId", "bot_id"]))?;
    let request_id = opt_id("request_id", first_str(&flat, &["requestId", "request_id"]))?;
    let decision_id = opt_id(
        "decision_id",
        first_str(
            &flat,
            &["decisionId", "decision_id", "approvalId", "approval_id"],
        ),
    )?;
    let handoff_id = opt_id("handoff_id", first_str(&flat, &["handoffId", "handoff_id"]))?;
    let artifact_id = opt_id(
        "artifact_id",
        first_str(&flat, &["artifactId", "artifact_id"]),
    )?;
    let message_id = opt_id("message_id", first_str(&flat, &["messageId", "message_id"]))?;
    let pr_repo = first_str(&flat, &["repository", "repo", "prRepo", "pr_repo"])
        .map(validate_repo_slug)
        .transpose()?;
    let pr_number = first_u64(
        &flat,
        &[
            "prNumber",
            "pr_number",
            "pullRequestNumber",
            "pull_request_number",
            "number",
        ],
    )?;
    if pr_number == Some(0) {
        return Err(NotificationError::InvalidPayload {
            reason: "pull request number must be >= 1".into(),
        });
    }
    let pr_host = opt_id(
        "pr_host",
        first_str(&flat, &["prHost", "pr_host", "forgeHost", "forge_host"]),
    )?;
    let badge_count = extract_badge(&flat, aps);
    let raw_url = first_str(&flat, &["url", "deepLink", "deep_link", "link"]);

    let has_aps_silent_dismiss = aps.is_some_and(|a| {
        a.get("alert").is_none()
            && (badge_count.is_some()
                || a.get("content-available").and_then(Value::as_u64) == Some(1))
    }) && kind.is_none()
        && raw_url.is_none()
        && bot_id.is_none()
        && decision_id.is_none()
        && handoff_id.is_none()
        && artifact_id.is_none()
        && pr_repo.is_none()
        && pr_number.is_none();

    let is_dismiss = matches!(
        kind.as_deref(),
        Some("dismiss" | "notification_dismissed" | "silent_dismiss")
    ) || matches!(reason.as_deref(), Some("request_resolved" | "thread_read"))
        || has_aps_silent_dismiss;
    if is_dismiss {
        return Ok(NormalizedPushNotification {
            platform,
            event_id,
            kind,
            environment_id: environment_id.clone(),
            machine_id: machine_id.clone(),
            thread_id: thread_id.clone(),
            bot_id,
            request_id: request_id.clone(),
            badge_count,
            route: CanonicalPushRoute::SilentDismiss {
                environment_id,
                machine_id,
                thread_id,
                request_id,
                badge_count,
            },
            canonical_path: None,
        });
    }

    if matches!(kind.as_deref(), Some("settings_test" | "test_notification")) {
        return Ok(NormalizedPushNotification {
            platform,
            event_id,
            kind,
            environment_id,
            machine_id,
            thread_id,
            bot_id,
            request_id,
            badge_count,
            route: CanonicalPushRoute::Ignore {
                reason: "test_notification".into(),
            },
            canonical_path: None,
        });
    }

    let route = if let Some(raw_url) = raw_url {
        parse_push_url_route(raw_url, environment_id.as_deref(), machine_id.as_deref())?
    } else {
        resolve_structured_route(
            kind.as_deref(),
            environment_id.clone(),
            machine_id.clone(),
            thread_id.clone(),
            bot_id.clone(),
            decision_id,
            request_id.clone(),
            handoff_id,
            artifact_id,
            pr_repo,
            pr_number,
            pr_host,
            message_id,
        )
    };
    let canonical_path = build_canonical_path(&route);
    Ok(NormalizedPushNotification {
        platform,
        event_id,
        kind,
        environment_id,
        machine_id,
        thread_id,
        bot_id,
        request_id,
        badge_count,
        route,
        canonical_path,
    })
}

// discipline-allow: suppression-reason structured route resolution takes normalized optional push fields
#[allow(clippy::too_many_arguments)]
fn resolve_structured_route(
    kind: Option<&str>,
    environment_id: Option<String>,
    machine_id: Option<String>,
    thread_id: Option<String>,
    bot_id: Option<String>,
    decision_id: Option<String>,
    request_id: Option<String>,
    handoff_id: Option<String>,
    artifact_id: Option<String>,
    pr_repo: Option<String>,
    pr_number: Option<u64>,
    pr_host: Option<String>,
    message_id: Option<String>,
) -> CanonicalPushRoute {
    if matches!(kind, Some("handoff" | "secret_handoff")) || handoff_id.is_some() {
        return CanonicalPushRoute::Handoff {
            environment_id,
            machine_id,
            handoff_id,
            thread_id,
        };
    }
    if let Some(art_id) = artifact_id {
        return CanonicalPushRoute::Artifact {
            environment_id,
            machine_id,
            artifact_id: art_id,
            thread_id,
        };
    }
    if kind == Some("artifact") {
        return match thread_id {
            Some(tid) => CanonicalPushRoute::Thread {
                environment_id,
                machine_id,
                thread_id: tid,
                message_id,
            },
            None => CanonicalPushRoute::Inbox {
                environment_id,
                machine_id,
                filter: Some("artifacts".into()),
            },
        };
    }
    if matches!(kind, Some("pr" | "pull_request" | "pull-request"))
        || (pr_repo.is_some() && pr_number.is_some())
    {
        return CanonicalPushRoute::PullRequest {
            environment_id,
            machine_id,
            repository: pr_repo,
            number: pr_number,
            host: pr_host,
            thread_id,
        };
    }
    if matches!(
        kind,
        Some("decision" | "approval" | "needs_you" | "needs_approval")
    ) || decision_id.is_some()
        || request_id.is_some()
    {
        return CanonicalPushRoute::Decision {
            environment_id,
            machine_id,
            decision_id,
            request_id,
            thread_id,
        };
    }
    if matches!(kind, Some("bot_reply" | "goat-bot-attention" | "bot"))
        || (bot_id.is_some() && thread_id.is_none())
    {
        return CanonicalPushRoute::Bot {
            environment_id,
            machine_id,
            bot_id,
            thread_id,
        };
    }
    if let Some(tid) = thread_id {
        return CanonicalPushRoute::Thread {
            environment_id,
            machine_id,
            thread_id: tid,
            message_id,
        };
    }
    if matches!(
        kind,
        Some("turn_completed" | "turn_failed" | "system_alert" | "inbox")
    ) {
        return CanonicalPushRoute::Inbox {
            environment_id,
            machine_id,
            filter: None,
        };
    }
    CanonicalPushRoute::Ignore {
        reason: "no_routable_target".into(),
    }
}

fn first_str<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(raw) = map.get(*key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn opt_id(field: &str, raw: Option<&str>) -> Result<Option<String>, NotificationError> {
    raw.map(|v| canonicalize_id(field, v)).transpose()
}

fn first_u64(map: &Map<String, Value>, keys: &[&str]) -> Result<Option<u64>, NotificationError> {
    for key in keys {
        if let Some(val) = map.get(*key) {
            match val {
                Value::Number(n) => {
                    return n
                        .as_u64()
                        .ok_or_else(|| NotificationError::InvalidPayload {
                            reason: format!("`{key}` must be a non-negative integer"),
                        })
                        .map(Some);
                }
                Value::String(s) if !s.trim().is_empty() => {
                    return s.trim().parse::<u64>().map(Some).map_err(|_| {
                        NotificationError::InvalidPayload {
                            reason: format!("`{key}` must be a valid integer"),
                        }
                    });
                }
                _ => {}
            }
        }
    }
    Ok(None)
}

fn extract_badge(flat: &Map<String, Value>, aps: Option<&Map<String, Value>>) -> Option<u32> {
    let parse_val = |v: &Value| -> Option<u32> {
        let raw = match v {
            Value::Number(n) => n.as_u64()?,
            Value::String(s) => s.trim().parse::<u64>().ok()?,
            _ => return None,
        };
        Some(raw.min(MAX_PUSH_BADGE_COUNT) as u32)
    };
    for key in ["badgeCount", "badge_count", "badge"] {
        if let Some(b) = flat.get(key).and_then(parse_val) {
            return Some(b);
        }
    }
    aps.and_then(|a| a.get("badge")).and_then(parse_val)
}
