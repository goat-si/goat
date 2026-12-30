//! Canonical APNs + FCM push notification & deep-link normalizer (`Wave 19-R R-19D`).
//!
//! Normalizes raw APNs (`userInfo` JSON) and FCM (`RemoteMessage.data` JSON or string map)
//! payloads into one deterministic [`CanonicalPushRoute`] enum, including threadId-less
//! `bot_reply` / `needs_you`, `decision`, `handoff`, `pr`, `artifact`, `machineId`/`nodeId`,
//! and `url`/`deepLink` with fail-closed security validation.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

use super::push_url::{build_canonical_path, parse_push_url_route, validate_repo_slug};
use super::router::canonicalize_id;
use super::{NotificationError, PushPlatform};

/// Hard byte ceiling on raw APNs/FCM push JSON payloads parsed by the normalizer.
pub const MAX_PUSH_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_PUSH_BADGE_COUNT: i64 = 1_000_000;

const KIND_KEYS: [&str; 5] = ["kind", "type", "eventKind", "event_kind", "category"];
const DISMISS_KINDS: [&str; 3] = ["dismiss", "notification_dismissed", "silent_dismiss"];
/// Unlike a bare "number", these always mean a pull request.
const PR_NUMBER_KEYS: [&str; 4] = [
    "prNumber",
    "pr_number",
    "pullRequestNumber",
    "pull_request_number",
];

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
    /// The link of the push opens a page that only the app knows. Path and query, without the scheme.
    Page {
        address: String,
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

/// What else a push says about the page it opens. A value the app cannot use is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushDetails {
    /// The link as it came.
    pub explicit_url: Option<String>,
    pub project_id: Option<String>,
    pub version: Option<u64>,
    pub machine_label: Option<String>,
    pub show_actions: bool,
    /// The web page of a pull request.
    pub navigation_url: Option<String>,
    pub preview: Option<String>,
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
    pub details: PushDetails,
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

    let kind = first_str(&flat, &KIND_KEYS).map(|s| s.to_ascii_lowercase());
    let family = kind.as_deref().map(kind_family);
    let says = |key: &str, words: &[&str]| {
        first_str(&flat, &[key]).is_some_and(|s| words.contains(&s.to_ascii_lowercase().as_str()))
    };
    // A dismissal says so in either field and has to work even when it names something this build cannot read.
    let is_dismiss = KIND_KEYS.iter().any(|key| says(key, &DISMISS_KINDS))
        || says("reason", &["request_resolved", "thread_read"]);
    let opt_id = |field: &str, raw: Option<&str>| match opt_id(field, raw) {
        Err(_) if is_dismiss => Ok(None),
        read => read,
    };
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
        Some(raw) => opt_id("thread_id", Some(raw))?,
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
    // Any push may count something or name a repository. Only a pull request has to be readable.
    let is_pr = family == Some("pr")
        || (!matches!(
            family,
            Some("bot" | "artifact" | "handoff" | "decision" | "needs_you")
        ) && PR_NUMBER_KEYS.iter().any(|key| flat.contains_key(*key)));
    let pr_repo = first_str(
        &flat,
        &[
            "repository",
            "repo",
            "prRepo",
            "pr_repo",
            "prRepository",
            "pr_repository",
        ],
    )
    .map(validate_repo_slug)
    .transpose();
    let pr_number = match first_u64(&flat, &PR_NUMBER_KEYS) {
        Ok(None) => first_u64(&flat, &["number"]),
        read => read,
    };
    let (pr_repo, pr_number) = match (pr_repo, pr_number) {
        _ if family == Some("bot") || is_dismiss => (None, None),
        (repo, number) if is_pr => (repo?, number?),
        (repo, number) => (repo.unwrap_or_default(), number.unwrap_or_default()),
    };
    if is_pr && pr_number == Some(0) {
        return Err(NotificationError::InvalidPayload {
            reason: "pull request number must be >= 1".into(),
        });
    }
    let mut pr_host_keys = vec!["prHost", "pr_host", "forgeHost", "forge_host"];
    if is_pr {
        pr_host_keys.push("host");
    }
    let pr_host = opt_id("pr_host", first_str(&flat, &pr_host_keys))?;
    let badge_count = extract_badge(&flat, aps);
    let raw_url = first_str(&flat, &["url", "deepLink", "deep_link", "link"]);
    let details = read_details(&flat, raw_url);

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

    if is_dismiss || has_aps_silent_dismiss {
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
            details,
        });
    }

    if matches!(
        kind.as_deref(),
        Some("settings_test" | "test_notification" | "goat-test")
    ) {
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
            details,
        });
    }

    let route = if let Some(raw_url) = raw_url {
        parse_push_url_route(raw_url, environment_id.as_deref(), machine_id.as_deref())?
    } else {
        resolve_structured_route(
            family,
            environment_id.clone(),
            machine_id.clone(),
            thread_id.clone(),
            bot_id.clone(),
            decision_id,
            request_id.clone(),
            handoff_id,
            artifact_id,
            is_pr,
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
        details,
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
    is_pr: bool,
    pr_repo: Option<String>,
    pr_number: Option<u64>,
    pr_host: Option<String>,
    message_id: Option<String>,
) -> CanonicalPushRoute {
    if kind == Some("handoff") || handoff_id.is_some() {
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
    // Only a push without a kind is a pull request because it names a repository and a number.
    let names_pr = kind.is_none() && pr_repo.is_some() && pr_number.is_some_and(|n| n > 0);
    if is_pr || names_pr {
        return CanonicalPushRoute::PullRequest {
            environment_id,
            machine_id,
            repository: pr_repo,
            number: pr_number,
            host: pr_host,
            thread_id,
        };
    }
    // The request of a bot alert is one of its chat, not a page of its own.
    if matches!(kind, Some("decision" | "needs_you"))
        || decision_id.is_some()
        || (request_id.is_some() && kind != Some("bot"))
    {
        return CanonicalPushRoute::Decision {
            environment_id,
            machine_id,
            decision_id,
            request_id,
            thread_id,
        };
    }
    if kind == Some("bot") || (bot_id.is_some() && thread_id.is_none()) {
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

/// One name for the kinds that open the same page.
fn kind_family(kind: &str) -> &str {
    match kind {
        "pr" | "pull_request" | "pull-request" | "pull_requests" | "pr_update" | "pr_review"
        | "pr_comment" | "pr_checks" | "pr_merged" => "pr",
        "decision" | "decisions" | "decision_request" | "approval" | "approval_request"
        | "needs_approval" => "decision",
        "handoff" | "human_handoff" | "handoff_request" | "needs_handoff" | "secret_handoff" => {
            "handoff"
        }
        "artifact" | "artifact_ready" | "artifact_updated" | "artifact_created" => "artifact",
        "bot" | "bot_reply" | "goat-bot-attention" => "bot",
        other => other,
    }
}

fn read_details(flat: &Map<String, Value>, raw_url: Option<&str>) -> PushDetails {
    let label = |keys: &[&str]| {
        first_str(flat, keys)
            .filter(|s| s.len() <= 128 && !s.contains("..") && !s.chars().any(char::is_control))
            .map(str::to_owned)
    };
    PushDetails {
        explicit_url: raw_url.map(str::to_owned),
        project_id: opt_id("project_id", first_str(flat, &["projectId", "project_id"]))
            .unwrap_or_default(),
        version: first_u64(flat, &["version", "artifactVersion", "artifact_version"])
            .unwrap_or_default()
            .filter(|version| *version > 0),
        machine_label: label(&[
            "machineLabel",
            "machine_label",
            "machineName",
            "machine_name",
            "environmentName",
        ]),
        show_actions: match flat.get("showActions").or_else(|| flat.get("show_actions")) {
            Some(Value::Bool(shown)) => *shown,
            Some(Value::String(shown)) => shown.trim().eq_ignore_ascii_case("true"),
            _ => false,
        },
        navigation_url: first_str(
            flat,
            &["navigationUrl", "navigation_url", "prUrl", "pr_url"],
        )
        .filter(|raw| {
            !raw.chars().any(char::is_control)
                && Url::parse(raw).is_ok_and(|url| {
                    matches!(url.scheme(), "https" | "http")
                        && url.host_str().is_some()
                        && url.username().is_empty()
                        && url.password().is_none()
                })
        })
        .map(str::to_owned),
        preview: first_str(flat, &["preview"]).map(str::to_owned),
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
            Value::Number(n) => n.as_i64()?,
            Value::String(s) => s.trim().parse::<i64>().ok()?,
            _ => return None,
        };
        Some(raw.clamp(0, MAX_PUSH_BADGE_COUNT) as u32)
    };
    for key in ["badgeCount", "badge_count", "badge"] {
        if let Some(b) = flat.get(key).and_then(parse_val) {
            return Some(b);
        }
    }
    aps.and_then(|a| a.get("badge")).and_then(parse_val)
}

#[cfg(test)]
mod tests {
    use super::{
        CanonicalPushRoute as Route, NormalizedPushNotification, normalize_push_payload_json,
    };
    use serde_json::{Value, json};

    fn read(payload: Value) -> NormalizedPushNotification {
        normalize_push_payload_json(None, &payload.to_string())
            .unwrap_or_else(|error| panic!("{payload}: {error}"))
    }

    #[test]
    fn every_name_of_a_kind_opens_its_page() {
        for (payload, route) in [
            (json!({"category": "approval_request"}), "Decision"),
            (
                json!({"kind": "needs_you", "threadId": "t", "prNumber": 7}),
                "Decision",
            ),
            (json!({"type": "decision_request"}), "Decision"),
            (json!({"kind": "human_handoff"}), "Handoff"),
            (json!({"kind": "pull_request"}), "PullRequest"),
            (json!({"type": "needs_handoff"}), "Handoff"),
            (json!({"kind": "artifact_ready"}), "Inbox"),
            (json!({"kind": "goat-test"}), "Ignore"),
            (
                json!({"kind": "bot_reply", "requestId": "r", "botId": "ops"}),
                "Bot",
            ),
            (json!({"prNumber": 7}), "PullRequest"),
            (json!({"number": 5, "repo": "a/b"}), "PullRequest"),
            // What only looks like a pull request does not change or spoil another push.
            (
                json!({"kind": "turn_completed", "threadId": "t", "number": 5, "repo": "a/b"}),
                "Thread",
            ),
            (
                json!({"threadId": "t", "number": -5, "repository": "??"}),
                "Thread",
            ),
            // A dismissal works in either field, and whatever else the push holds.
            (
                json!({"kind": "needs_you", "type": "dismiss", "requestId": "a/b"}),
                "SilentDismiss",
            ),
        ] {
            let read = format!("{:?}", read(payload.clone()).route);
            assert!(read.starts_with(route), "{payload}: {read}");
        }
        assert_eq!(
            read(json!({"type": "dismiss", "aps": {"badge": -3}})).badge_count,
            Some(0)
        );
    }

    #[test]
    fn a_push_carries_the_details_of_its_page() {
        let pr = read(json!({
            "kind": "pr_review", "prRepository": "group/sub/app", "pr_number": "7", "host": "gitlab.com",
            "projectId": "p-1", "prUrl": "https://gitlab.com/x", "machineLabel": "Mac", "version": "3", "showActions": " TRUE "
        }));
        assert!(
            matches!(&pr.route, Route::PullRequest { repository: Some(r), number: Some(7), host: Some(h), .. }
            if r == "group/sub/app" && h == "gitlab.com")
        );
        let shown = format!("{:?}", pr.details);
        for part in [
            "p-1",
            "https://gitlab.com/x",
            "\"Mac\"",
            "version: Some(3)",
            "show_actions: true",
        ] {
            assert!(shown.contains(part), "{shown}");
        }
        let unusable = json!({"artifactId": "a", "machineLabel": "a\nb", "version": 0, "navigationUrl": "https://u:p@x.test/"});
        assert_eq!(read(unusable).details, super::PushDetails::default());
        let script = json!({"artifactId": "a", "prUrl": "javascript:alert(1)"});
        assert_eq!(read(script).details, super::PushDetails::default());
    }

    #[test]
    fn a_link_to_a_page_only_the_app_knows_keeps_its_address() {
        for (url, address) in [
            ("/library", "library"),
            (
                "goat2-dev://pull-requests/e/p/goat-si%2Fgoat/42?tab=files",
                "pull-requests/e/p/goat-si%2Fgoat/42?tab=files",
            ),
            (
                "https://goat.si/threads/env-1/t-1/git#x",
                "threads/env-1/t-1/git",
            ),
        ] {
            assert_eq!(
                read(json!({"url": url})).route,
                Route::Page {
                    address: address.into()
                }
            );
        }
        for url in [
            "goat2-evil://inbox",
            "https://pair.goat.si/?pen=abc",
            "/threads/e/t/files/.%2e/x",
            "/settings/auth",
            "/threads/e/t/git-confirm?confirmAction=push",
            "goat2://connections/New?pen=a",
            "/settings/environment-new",
            "https://goat.si/settings/account/delete",
        ] {
            assert!(
                normalize_push_payload_json(None, &json!({"url": url}).to_string()).is_err(),
                "{url}"
            );
        }
    }
}
