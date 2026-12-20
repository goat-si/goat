//! Closed-schema field validators matching `goat2-contracts::ClientFrame` constraints.

use crate::domains::settings_suite::types::{
    ProactiveActionInput, SettingsSuiteDomainError, WireMachineRefInput,
};

pub(super) const MAX_CLIENT_FRAME_ID_UTF16: usize = 256;
pub(super) const MAX_TASK_OR_ENTITY_ID_UTF16: usize = 256;
pub(super) const MAX_WEBHOOK_TEST_BODY_CHARS: usize = 65_536;
pub(super) const MAX_APP_EVENT_TEST_TEXT_CHARS: usize = 8_000;
pub(super) const MAX_CONTROL_REASON_UTF16: usize = 512;
pub(super) const MAX_APP_NAME_UTF16: usize = 256;
pub(super) const MAX_CWD_UTF16: usize = 4_096;
pub(super) const MAX_BOT_NOTES_TEXT_BYTES: usize = 256 * 1024;
pub(super) const MAX_FLEET_HOSTS: usize = 256;
pub(super) const MAX_PROACTIVE_ACTION_JSON_BYTES: usize = 256 * 1024;

pub(super) fn is_plain_line(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
}

fn is_ecmascript_ws(c: char) -> bool {
    c != '\u{0085}' && (c.is_whitespace() || c == '\u{feff}')
}

pub(super) fn validate_client_frame_id(
    field: &str,
    value: &str,
) -> Result<String, SettingsSuiteDomainError> {
    let utf16 = value.encode_utf16().count();
    if utf16 == 0 || utf16 > MAX_CLIENT_FRAME_ID_UTF16 {
        return Err(SettingsSuiteDomainError::invalid(
            field,
            format!("must be 1..={MAX_CLIENT_FRAME_ID_UTF16} UTF-16 code units"),
        ));
    }
    if !is_plain_line(value) {
        return Err(SettingsSuiteDomainError::invalid(
            field,
            "must not contain control or line-separator characters",
        ));
    }
    Ok(value.to_owned())
}

pub(super) fn validate_entity_id(
    field: &str,
    value: &str,
) -> Result<String, SettingsSuiteDomainError> {
    let utf16 = value.encode_utf16().count();
    if utf16 == 0 || utf16 > MAX_TASK_OR_ENTITY_ID_UTF16 || value.trim().is_empty() {
        return Err(SettingsSuiteDomainError::invalid(
            field,
            format!("must be 1..={MAX_TASK_OR_ENTITY_ID_UTF16} non-blank UTF-16 code units"),
        ));
    }
    if !is_plain_line(value) {
        return Err(SettingsSuiteDomainError::invalid(
            field,
            "must not contain control or line-separator characters",
        ));
    }
    Ok(value.to_owned())
}

pub(super) fn validate_machine_ref(
    machine: Option<WireMachineRefInput>,
) -> Result<Option<WireMachineRefInput>, SettingsSuiteDomainError> {
    let Some(m) = machine else {
        return Ok(None);
    };
    if m.node_id.is_empty()
        || m.node_id.len() > MAX_TASK_OR_ENTITY_ID_UTF16
        || !m
            .node_id
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')))
    {
        return Err(SettingsSuiteDomainError::invalid(
            "machine.nodeId",
            "must match ^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$",
        ));
    }
    let trimmed = m.name.trim_matches(is_ecmascript_ws);
    let name_utf16 = trimmed.encode_utf16().count();
    if name_utf16 == 0 || name_utf16 > MAX_TASK_OR_ENTITY_ID_UTF16 || !is_plain_line(trimmed) {
        return Err(SettingsSuiteDomainError::invalid(
            "machine.name",
            "must be 1..=256 non-control UTF-16 code units",
        ));
    }
    Ok(Some(WireMachineRefInput {
        node_id: m.node_id,
        name: trimmed.to_owned(),
    }))
}

pub(super) fn validate_app_name(app: &str) -> Result<String, SettingsSuiteDomainError> {
    let utf16 = app.encode_utf16().count();
    if utf16 == 0 || utf16 > MAX_APP_NAME_UTF16 || app.trim() != app || !is_plain_line(app) {
        return Err(SettingsSuiteDomainError::invalid(
            "app",
            "must be 1..=256 trimmed non-control UTF-16 code units",
        ));
    }
    Ok(app.to_owned())
}

pub(super) fn validate_control_reason(
    reason: Option<&str>,
) -> Result<Option<String>, SettingsSuiteDomainError> {
    let Some(r) = reason else {
        return Ok(None);
    };
    let utf16 = r.encode_utf16().count();
    if utf16 == 0 || utf16 > MAX_CONTROL_REASON_UTF16 || r.trim() != r || !is_plain_line(r) {
        return Err(SettingsSuiteDomainError::invalid(
            "reason",
            "must be 1..=512 trimmed non-control UTF-16 code units",
        ));
    }
    Ok(Some(r.to_owned()))
}

pub(super) fn validate_proactive_action_json_keys(
    raw: &serde_json::Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = raw
        .as_object()
        .ok_or_else(|| SettingsSuiteDomainError::InvalidJson {
            reason: "actionJson must be a JSON object".to_owned(),
        })?;
    let action = obj
        .get("action")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| SettingsSuiteDomainError::InvalidJson {
            reason: "actionJson requires string `action` discriminator".to_owned(),
        })?;
    let allowed: &[&str] = match action {
        "get_status" => &["action"],
        "list_briefings" | "list_audit" => &["action", "limit"],
        "run_now" => &["action", "forceIncludeRecent"],
        "dismiss_briefing" | "mark_briefing_read" => &["action", "briefingId"],
        "snooze_item" => &["action", "causeKey", "untilMs"],
        "mute_source" => &["action", "kind", "sourceId", "muted"],
        "prepare_draft_send" | "discard_draft" => &["action", "draftId"],
        "send_draft" => &[
            "action",
            "draftId",
            "approvalNonce",
            "expectedChannelId",
            "expectedThreadTs",
            "text",
            "approvedTextSha256",
        ],
        "update_discord_token" => &["action", "token"],
        _ => {
            return Err(SettingsSuiteDomainError::InvalidJson {
                reason: "actionJson contains unsupported proactive action".to_owned(),
            });
        }
    };
    if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(SettingsSuiteDomainError::InvalidJson {
            reason: "actionJson contains unknown field for proactive action".to_owned(),
        });
    }
    Ok(())
}

pub(super) fn validate_proactive_action(
    action: &ProactiveActionInput,
) -> Result<(), SettingsSuiteDomainError> {
    match action {
        ProactiveActionInput::GetStatus
        | ProactiveActionInput::ListBriefings { .. }
        | ProactiveActionInput::RunNow { .. }
        | ProactiveActionInput::ListAudit { .. } => Ok(()),
        ProactiveActionInput::DismissBriefing { briefing_id }
        | ProactiveActionInput::MarkBriefingRead { briefing_id } => {
            validate_entity_id("action.briefingId", briefing_id).map(|_| ())
        }
        ProactiveActionInput::SnoozeItem {
            cause_key,
            until_ms,
        } => {
            validate_entity_id("action.causeKey", cause_key)?;
            if *until_ms < 0 {
                return Err(SettingsSuiteDomainError::invalid(
                    "action.untilMs",
                    "must be a non-negative Unix timestamp in milliseconds",
                ));
            }
            Ok(())
        }
        ProactiveActionInput::MuteSource { source_id, .. } => {
            validate_entity_id("action.sourceId", source_id).map(|_| ())
        }
        ProactiveActionInput::PrepareDraftSend { draft_id }
        | ProactiveActionInput::DiscardDraft { draft_id } => {
            validate_entity_id("action.draftId", draft_id).map(|_| ())
        }
        ProactiveActionInput::SendDraft {
            draft_id,
            approval_nonce,
            expected_channel_id,
            expected_thread_ts,
            text,
            approved_text_sha256,
        } => {
            validate_entity_id("action.draftId", draft_id)?;
            validate_entity_id("action.approvalNonce", approval_nonce)?;
            validate_entity_id("action.expectedChannelId", expected_channel_id)?;
            if let Some(ts) = expected_thread_ts {
                validate_entity_id("action.expectedThreadTs", ts)?;
            }
            if text.is_empty() || text.len() > MAX_BOT_NOTES_TEXT_BYTES {
                return Err(SettingsSuiteDomainError::invalid(
                    "action.text",
                    "must be non-empty and within 256 KiB",
                ));
            }
            validate_entity_id("action.approvedTextSha256", approved_text_sha256).map(|_| ())
        }
        ProactiveActionInput::UpdateDiscordToken { token } => {
            if let Some(raw) = token {
                // Never echo the token value in errors.
                if raw.is_empty() || raw.len() > 4096 || !is_plain_line(raw) {
                    return Err(SettingsSuiteDomainError::invalid(
                        "action.token",
                        "must be a non-empty single-line token within 4096 bytes",
                    ));
                }
            }
            Ok(())
        }
    }
}
