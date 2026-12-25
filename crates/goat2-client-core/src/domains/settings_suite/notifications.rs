//! Sibling-preserving partial patch merger for per-environment Notification Preferences.

use goat2_contracts::PhoneDelivery;
use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::domains::settings_suite::types::{
    AgentNotificationScope, MAX_AWAY_AFTER_SECS, MAX_HELD_ESCALATION_SECS, MIN_AWAY_AFTER_SECS,
    NotificationPreferencesState, QuietHoursState, SettingsSuiteDomainError,
    TurnCompleteNotificationMode,
};

const MAX_EXTRA_KEYS: usize = 64;

fn expect_object<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a Map<String, Value>, SettingsSuiteDomainError> {
    value
        .as_object()
        .ok_or_else(|| SettingsSuiteDomainError::invalid(field, "expected JSON object"))
}

fn insert_bounded_extra(
    map: &mut BTreeMap<String, Value>,
    key: String,
    val: Value,
    resource: &str,
) -> Result<(), SettingsSuiteDomainError> {
    if !map.contains_key(&key) && map.len() >= MAX_EXTRA_KEYS {
        return Err(SettingsSuiteDomainError::CapacityExceeded {
            resource: resource.to_owned(),
            limit: MAX_EXTRA_KEYS as i32,
        });
    }
    map.insert(key, val);
    Ok(())
}

fn validate_hh_mm(field: &str, raw: &str) -> Result<String, SettingsSuiteDomainError> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return Err(SettingsSuiteDomainError::invalid(
            field,
            "must be strict 24-hour HH:MM format",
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
                    insert_bounded_extra(
                        &mut next.extra,
                        other.to_owned(),
                        val.clone(),
                        "quietHours.extra",
                    )?;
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
    let mut next = state.clone();

    let patch_obj: Option<&Map<String, Value>> = if let Some(settings_val) = root.get("settings") {
        let settings_obj = expect_object(settings_val, "settings")?;
        let mut applied_any = false;
        if let Some(alerts_val) = settings_obj.get("goatBotAlerts") {
            apply_goat_bot_alerts(&mut next, alerts_val)?;
            applied_any = true;
        }
        if let Some(notif_val) = settings_obj.get("notifications") {
            Some(expect_object(notif_val, "settings.notifications")?)
        } else if applied_any {
            None
        } else {
            return Err(SettingsSuiteDomainError::invalid(
                "settings",
                "expected settings.notifications or settings.goatBotAlerts",
            ));
        }
    } else if let Some(notif_val) = root.get("notifications") {
        if let Some(alerts_val) = root.get("goatBotAlerts") {
            apply_goat_bot_alerts(&mut next, alerts_val)?;
        }
        Some(expect_object(notif_val, "notifications")?)
    } else {
        Some(root)
    };

    if let Some(obj) = patch_obj {
        for (key, val) in obj {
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
                "phoneDelivery" => {
                    let delivery: PhoneDelivery =
                        serde_json::from_value(val.clone()).map_err(|_| {
                            SettingsSuiteDomainError::invalid(
                                "phoneDelivery",
                                "expected `always` or `when_away`",
                            )
                        })?;
                    next.phone_delivery = Some(delivery);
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
                    if secs < i64::from(MIN_AWAY_AFTER_SECS)
                        || secs > i64::from(MAX_AWAY_AFTER_SECS)
                    {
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
                        insert_bounded_extra(
                            &mut next.extra,
                            other.to_owned(),
                            val.clone(),
                            "notifications.extra",
                        )?;
                    }
                }
            }
        }
        // The two members always say the same. A change that names only the mirror moves the other too, for a host
        // that has it.
        if let Some(delivery) = next.phone_delivery {
            if obj.contains_key("phoneDelivery") || !obj.contains_key("phoneOnlyWhenAway") {
                next.phone_only_when_away = delivery == PhoneDelivery::WhenAway;
            } else if next.phone_only_when_away {
                next.phone_delivery = Some(PhoneDelivery::WhenAway);
            } else {
                next.phone_delivery = Some(PhoneDelivery::Always);
            }
        }
    }

    *state = next;
    Ok(())
}
