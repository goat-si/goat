use crate::diagnostics::redact_text;
use crate::preferences::NotificationPrivacyMode;

use super::{
    IncomingNotification, LiveActivityInput, NotificationCategory, NotificationError,
    ProjectedLiveActivity, ProjectedNotification,
};

/// Maximum UTF-8 byte length of a notification title in `FullPreview` mode.
pub const MAX_PREVIEW_TITLE_BYTES: usize = 120;
/// Maximum UTF-8 byte length of a notification body in `FullPreview` mode.
pub const MAX_PREVIEW_BODY_BYTES: usize = 240;

const GENERIC_TITLE: &str = "GOAT";

/// Opaque, privacy-validated notification payload constructible only via
/// [`project_notification_prepared`], preventing callers from bypassing `B-18` privacy projection
/// before calling [`super::NotificationCoordinator::evaluate_prepared`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedNotification(ProjectedNotification);

impl PreparedNotification {
    pub(super) fn into_inner(self) -> ProjectedNotification {
        self.0
    }
}

/// Project an incoming notification into an opaque [`PreparedNotification`] outside any lock.
pub fn project_notification_prepared(
    incoming: &IncomingNotification,
    privacy_mode: NotificationPrivacyMode,
) -> Result<PreparedNotification, NotificationError> {
    project_notification(incoming, privacy_mode).map(PreparedNotification)
}

/// Project an incoming notification under the active privacy contract (`B-18`).
///
/// In [`NotificationPrivacyMode::SafeGeneric`] (default), all user-generated content (`raw_title`,
/// `raw_subtitle`, `raw_body`) is completely discarded and replaced with fixed safe generic copy.
/// Only opaque routing identifiers (`event_id`, `environment_id`, `thread_id`, `bot_id`,
/// `request_id`) are retained so tapping the alert routes accurately after unlock.
///
/// In [`NotificationPrivacyMode::FullPreview`], copy is still scrubbed through
/// [`crate::diagnostics::redact_text`] and safely bounded as defense in depth.
pub fn project_notification(
    incoming: &IncomingNotification,
    privacy_mode: NotificationPrivacyMode,
) -> Result<ProjectedNotification, NotificationError> {
    validate_opaque_id("event_id", &incoming.event_id)?;
    if let Some(ref env_id) = incoming.environment_id {
        validate_opaque_id("environment_id", env_id)?;
    }
    if let Some(ref thread_id) = incoming.thread_id {
        validate_opaque_id("thread_id", thread_id)?;
    }
    if let Some(ref bot_id) = incoming.bot_id {
        validate_opaque_id("bot_id", bot_id)?;
    }
    if let Some(ref req_id) = incoming.request_id {
        validate_opaque_id("request_id", req_id)?;
    }

    let (title, subtitle, body) = match privacy_mode {
        NotificationPrivacyMode::SafeGeneric => (
            GENERIC_TITLE.to_owned(),
            None,
            generic_body_for_category(incoming.category).to_owned(),
        ),
        NotificationPrivacyMode::FullPreview => {
            let title = incoming
                .raw_title
                .as_deref()
                .map(sanitize_preview_text)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8(&s, MAX_PREVIEW_TITLE_BYTES))
                .unwrap_or_else(|| GENERIC_TITLE.to_owned());

            let subtitle = incoming
                .raw_subtitle
                .as_deref()
                .map(sanitize_preview_text)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8(&s, MAX_PREVIEW_TITLE_BYTES));

            let body = incoming
                .raw_body
                .as_deref()
                .map(sanitize_preview_text)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8(&s, MAX_PREVIEW_BODY_BYTES))
                .unwrap_or_else(|| generic_body_for_category(incoming.category).to_owned());

            (title, subtitle, body)
        }
    };

    Ok(ProjectedNotification {
        event_id: incoming.event_id.trim().to_owned(),
        category: incoming.category,
        privacy_mode,
        title,
        subtitle,
        body,
        environment_id: incoming
            .environment_id
            .as_deref()
            .map(|s| s.trim().to_owned()),
        thread_id: incoming.thread_id.as_deref().map(|s| s.trim().to_owned()),
        bot_id: incoming.bot_id.as_deref().map(|s| s.trim().to_owned()),
        request_id: incoming.request_id.as_deref().map(|s| s.trim().to_owned()),
        badge_count: incoming.badge_count,
    })
}

/// Project a lock-screen Live Activity / ongoing agent progress payload under the `B-18` privacy
/// contract. In `SafeGeneric` mode, project titles, thread titles, and status details are omitted.
pub fn project_live_activity(
    input: &LiveActivityInput,
    privacy_mode: NotificationPrivacyMode,
) -> ProjectedLiveActivity {
    let phase = normalize_live_phase(&input.phase);
    match privacy_mode {
        NotificationPrivacyMode::SafeGeneric => {
            let subtitle = match input.active_count {
                0 => "No active agents".to_owned(),
                1 => "1 agent active".to_owned(),
                n => format!("{n} agents active"),
            };
            ProjectedLiveActivity {
                privacy_mode,
                title: GENERIC_TITLE.to_owned(),
                subtitle,
                active_count: input.active_count,
                phase,
            }
        }
        NotificationPrivacyMode::FullPreview => {
            let title = input
                .raw_project_title
                .as_deref()
                .map(sanitize_preview_text)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8(&s, MAX_PREVIEW_TITLE_BYTES))
                .unwrap_or_else(|| GENERIC_TITLE.to_owned());

            let subtitle = input
                .raw_status_detail
                .as_deref()
                .or(input.raw_thread_title.as_deref())
                .map(sanitize_preview_text)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8(&s, MAX_PREVIEW_BODY_BYTES))
                .unwrap_or_else(|| format!("{} agent(s) active", input.active_count));

            ProjectedLiveActivity {
                privacy_mode,
                title,
                subtitle,
                active_count: input.active_count,
                phase,
            }
        }
    }
}

fn generic_body_for_category(category: NotificationCategory) -> &'static str {
    match category {
        NotificationCategory::NeedsApproval => "An agent needs your decision",
        NotificationCategory::BotReply => "New reply from GOAT Bot",
        NotificationCategory::TurnCompleted => "An agent finished a task",
        NotificationCategory::TurnFailed => "An agent task needs attention",
        NotificationCategory::SystemAlert => "New activity in GOAT",
    }
}

fn normalize_live_phase(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "starting" => "starting".into(),
        "working" | "running" => "working".into(),
        "needs_you" | "waiting" => "needs_you".into(),
        "completed" | "done" => "completed".into(),
        "failed" | "error" => "failed".into(),
        _ => "active".into(),
    }
}

fn sanitize_preview_text(raw: &str) -> String {
    let scrubbed = redact_text(raw);
    let collapsed: String = scrubbed
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let normalized = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    redact_text(&normalized)
}

fn validate_opaque_id(field: &str, raw: &str) -> Result<(), NotificationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err(NotificationError::InvalidPayload {
            reason: format!("`{field}` must be 1..=256 bytes"),
        });
    }
    if trimmed.chars().any(char::is_control)
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(NotificationError::InvalidPayload {
            reason: format!("`{field}` contains forbidden control or path characters"),
        });
    }
    Ok(())
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}
