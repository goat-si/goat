//! Sibling-preserving partial patch merger for per-environment Notification Preferences.

use serde_json::{Map, Value};

use crate::domains::settings_suite::types::{
    AgentNotificationScope, MAX_AWAY_AFTER_SECS, MAX_HELD_ESCALATION_SECS, MIN_AWAY_AFTER_SECS,
    NotificationPreferencesState, QuietHoursState, SettingsSuiteDomainError,
    TurnCompleteNotificationMode,
};

fn expect_object<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a Map<String, Value>, SettingsSuiteDomainError> {
    value
        .as_object()
        .ok_or_else(|| SettingsSuiteDomainError::invalid(field, "expected JSON object"))
}

fn validate_hh_mm(field: &str, raw: &str) -> Result<String, SettingsSuiteDomainError> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return Err(SettingsSuiteDomainError::invalid(
            field,
            "must be 24-hour HH:MM format",
        ));
    }
    let hours: u32 = trimmed[0..2]
        .parse()
        .map_err(|_| SettingsSuiteDomainError::invalid(field, "invalid hours in HH:MM"))?;
    let mins: u32 = trimmed[3..5]
        .parse()
        .map_err(|_| SettingsSuiteDomainError::invalid(field, "invalid minutes in HH:MM"))?;
    if hours > 23 || mins > 59 {
        return Err(SettingsSuiteDomainError::invalid(
            field,
            "hours must be 00..=23 and minutes 00..=59",
        ));
    }
    Ok(trimmed.to_owned())
}

fn merge_quiet_hours_patch(
    slot: &mut Option<QuietHoursState>,
    value: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    if value.is_null() {
        *slot = None;
        return Ok(());
    }
    let obj = expect_object(value, "quietHours")?;
    let mut next = slot.clone().unwrap_or_default();
    for (key, val) in obj {
        match key.as_str() {
            "enabled" => {
                next.enabled = val.as_bool().ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("quietHours.enabled", "expected boolean")
                })?;
            }
            "start" => {
                let s = val.as_str().ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("quietHours.start", "expected HH:MM string")
                })?;
                next.start = validate_hh_mm("quietHours.start", s)?;
            }
            "end" => {
                let s = val.as_str().ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("quietHours.end", "expected HH:MM string")
                })?;
                next.end = validate_hh_mm("quietHours.end", s)?;
            }
            "timezone" => {
                if val.is_null() {
                    next.timezone = None;
                } else {
                    let tz = val.as_str().ok_or_else(|| {
                        SettingsSuiteDomainError::invalid("quietHours.timezone", "expected string")
                    })?;
                    let trimmed = tz.trim();
                    next.timezone = if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_owned())
                    };
                }
            }
            other => {
                if val.is_null() {
                    next.extra.remove(other);
                } else {
                    next.extra.insert(other.to_owned(), val.clone());
                }
            }
        }
    }
    *slot = Some(next);
    Ok(())
}

fn apply_goat_bot_alerts(
    state: &mut NotificationPreferencesState,
    val: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    if val.is_null() {
        state.goat_bot_alerts = None;
        return Ok(());
    }
    let s = val.as_str().ok_or_else(|| {
        SettingsSuiteDomainError::invalid("goatBotAlerts", "expected string or null")
    })?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(SettingsSuiteDomainError::invalid(
            "goatBotAlerts",
            "must not be blank",
        ));
    }
    state.goat_bot_alerts = Some(trimmed.to_owned());
    Ok(())
}

/// Merge a partial Notification Preferences patch onto `state` without wiping sibling keys.
pub(super) fn merge_notification_patch(
    state: &mut NotificationPreferencesState,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let root = expect_object(payload, "notifications")?;
    let patch_obj = if let Some(inner) = root.get("notifications").and_then(Value::as_object) {
        inner
    } else if let Some(inner) = root
        .get("settings")
        .and_then(Value::as_object)
        .and_then(|s| s.get("notifications"))
        .and_then(Value::as_object)
    {
        inner
    } else {
        root
    };

    // Validate and merge onto a clone so malformed patches fail atomically.
    let mut next = state.clone();
    if let Some(alerts_val) = root.get("goatBotAlerts") {
        apply_goat_bot_alerts(&mut next, alerts_val)?;
    }

    for (key, val) in patch_obj {
        match key.as_str() {
            "agentScope" => {
                if val.is_null() {
                    next.agent_scope = None;
                } else {
                    let scope: AgentNotificationScope = serde_json::from_value(val.clone())
                        .map_err(|_| {
                            SettingsSuiteDomainError::invalid(
                                "agentScope",
                                "expected `all_agents` or `owned_agents_only`",
                            )
                        })?;
                    next.agent_scope = Some(scope);
                }
            }
            "quietHours" => merge_quiet_hours_patch(&mut next.quiet_hours, val)?,
            "turnCompleteMode" => {
                let mode: TurnCompleteNotificationMode = serde_json::from_value(val.clone())
                    .map_err(|_| {
                        SettingsSuiteDomainError::invalid(
                            "turnCompleteMode",
                            "expected `off`, `unfocused`, `long_only`, or `always`",
                        )
                    })?;
                next.turn_complete_mode = mode;
            }
            "phoneOnlyWhenAway" => {
                next.phone_only_when_away = val.as_bool().ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("phoneOnlyWhenAway", "expected boolean")
                })?;
            }
            "awayAfterSecs" => {
                let secs = val.as_i64().ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("awayAfterSecs", "expected integer")
                })?;
                if secs < i64::from(MIN_AWAY_AFTER_SECS) || secs > i64::from(MAX_AWAY_AFTER_SECS) {
                    return Err(SettingsSuiteDomainError::invalid(
                        "awayAfterSecs",
                        format!("must be in {MIN_AWAY_AFTER_SECS}..={MAX_AWAY_AFTER_SECS}"),
                    ));
                }
                next.away_after_secs = secs as i32;
            }
            "heldEscalationSecs" => {
                let secs = val.as_i64().ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("heldEscalationSecs", "expected integer")
                })?;
                if secs < 0 || secs > i64::from(MAX_HELD_ESCALATION_SECS) {
                    return Err(SettingsSuiteDomainError::invalid(
                        "heldEscalationSecs",
                        format!("must be in 0..={MAX_HELD_ESCALATION_SECS}"),
                    ));
                }
                next.held_escalation_secs = secs as i32;
            }
            "muteExemptNeedsYou" => {
                next.mute_exempt_needs_you = val.as_bool().ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("muteExemptNeedsYou", "expected boolean")
                })?;
            }
            "goatBotAlerts" => apply_goat_bot_alerts(&mut next, val)?,
            other => {
                if val.is_null() {
                    next.extra.remove(other);
                } else {
                    next.extra.insert(other.to_owned(), val.clone());
                }
            }
        }
    }

    *state = next;
    Ok(())
}
