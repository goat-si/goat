//! Secondary domain hydrators (app events, computer use, bot notes, fleet update, appearance,
//! proactive) for `SettingsSuiteStore`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::domains::settings_suite::hydrators::{
    MAX_COLLECTION_ITEMS, MAX_DELIVERIES_PER_TASK, expect_object, insert_bounded, string_key,
};
use crate::domains::settings_suite::types::{
    BotNotesEntryState, EnvironmentSettingsSnapshot, SettingsSuiteDomainError,
};

const MAX_COMPUTER_USE_APPS: usize = 256;

pub(super) fn hydrate_app_events(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = expect_object(payload, "appEvents")?;
    let mut updated = false;

    if let Some(catalog) = obj
        .get("appEventCatalog")
        .or_else(|| obj.get("catalog"))
        .and_then(Value::as_array)
    {
        if catalog.len() > MAX_COLLECTION_ITEMS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "appEventCatalog".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
        snap.app_events.catalog = catalog.clone();
        updated = true;
    }

    if let Some(attempts) = obj
        .get("appEventAttempts")
        .or_else(|| obj.get("attempts"))
        .and_then(Value::as_array)
    {
        if attempts.len() > MAX_DELIVERIES_PER_TASK {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "appEventAttempts".to_owned(),
                limit: MAX_DELIVERIES_PER_TASK as i32,
            });
        }
        if let Some(task_id) = string_key(obj, &["scheduledTaskId", "taskId"]) {
            insert_bounded(
                &mut snap.app_events.attempts_by_task,
                task_id,
                attempts.clone(),
                MAX_COLLECTION_ITEMS,
                "appEventAttemptsByTask",
            )?;
        } else {
            let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for item in attempts {
                let item_obj = expect_object(item, "appEventAttempt")?;
                let task_id =
                    string_key(item_obj, &["taskId", "scheduledTaskId"]).ok_or_else(|| {
                        SettingsSuiteDomainError::invalid("appEventAttempt", "missing taskId")
                    })?;
                grouped.entry(task_id).or_default().push(item.clone());
            }
            for (task_id, list) in grouped {
                insert_bounded(
                    &mut snap.app_events.attempts_by_task,
                    task_id,
                    list,
                    MAX_COLLECTION_ITEMS,
                    "appEventAttemptsByTask",
                )?;
            }
        }
        updated = true;
    }

    if let Some(attempt) = obj.get("appEventAttempt") {
        let item_obj = expect_object(attempt, "appEventAttempt")?;
        let task_id = string_key(item_obj, &["taskId", "scheduledTaskId"])
            .or_else(|| string_key(obj, &["scheduledTaskId", "taskId"]))
            .ok_or_else(|| {
                SettingsSuiteDomainError::invalid("appEventAttempt", "missing taskId")
            })?;
        if !snap.app_events.attempts_by_task.contains_key(&task_id)
            && snap.app_events.attempts_by_task.len() >= MAX_COLLECTION_ITEMS
        {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "appEventAttemptsByTask".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
        let entry = snap.app_events.attempts_by_task.entry(task_id).or_default();
        if let Some(attempt_id) = string_key(item_obj, &["id"]) {
            entry.retain(|existing| {
                existing
                    .as_object()
                    .and_then(|o| o.get("id"))
                    .and_then(Value::as_str)
                    != Some(attempt_id.as_str())
            });
        }
        entry.insert(0, attempt.clone());
        entry.truncate(MAX_DELIVERIES_PER_TASK);
        updated = true;
    }

    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "appEvents",
            "expected appEventCatalog, appEventAttempts, or appEventAttempt",
        ));
    }
    snap.app_events.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_computer_use(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = expect_object(payload, "computerUse")?;
    let mut updated = false;

    if let Some(perms) = obj
        .get("computerUsePermissions")
        .or_else(|| obj.get("permissions"))
    {
        expect_object(perms, "computerUsePermissions")?;
        snap.computer_use.permissions = Some(perms.clone());
        updated = true;
    }
    if let Some(state) = obj
        .get("computerUseState")
        .or_else(|| obj.get("controlState"))
    {
        expect_object(state, "computerUseState")?;
        snap.computer_use.control_state = Some(state.clone());
        updated = true;
    }
    if let Some(apps_wrapper) = obj.get("computerUseApps") {
        let apps_obj = expect_object(apps_wrapper, "computerUseApps")?;
        let thread_id = string_key(apps_obj, &["threadId"]).ok_or_else(|| {
            SettingsSuiteDomainError::invalid("computerUseApps", "missing threadId")
        })?;
        let apps = apps_obj
            .get("apps")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SettingsSuiteDomainError::invalid("computerUseApps", "missing apps array")
            })?;
        if apps.len() > MAX_COMPUTER_USE_APPS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "computerUseApps".to_owned(),
                limit: MAX_COMPUTER_USE_APPS as i32,
            });
        }
        insert_bounded(
            &mut snap.computer_use.allowed_apps_by_thread,
            thread_id,
            apps.clone(),
            MAX_COLLECTION_ITEMS,
            "computerUseAllowedAppsByThread",
        )?;
        updated = true;
    } else if obj.contains_key("threadId") && obj.contains_key("apps") {
        let thread_id = string_key(obj, &["threadId"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("threadId", "must be non-empty"))?;
        let apps = obj
            .get("apps")
            .and_then(Value::as_array)
            .ok_or_else(|| SettingsSuiteDomainError::invalid("apps", "expected array"))?;
        if apps.len() > MAX_COMPUTER_USE_APPS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "computerUseApps".to_owned(),
                limit: MAX_COMPUTER_USE_APPS as i32,
            });
        }
        insert_bounded(
            &mut snap.computer_use.allowed_apps_by_thread,
            thread_id,
            apps.clone(),
            MAX_COLLECTION_ITEMS,
            "computerUseAllowedAppsByThread",
        )?;
        updated = true;
    } else if obj.contains_key("emergencyStopped") {
        snap.computer_use.control_state = Some(payload.clone());
        updated = true;
    } else if obj.contains_key("platform")
        && (obj.contains_key("state") || obj.contains_key("readiness"))
    {
        snap.computer_use.permissions = Some(payload.clone());
        updated = true;
    }

    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "computerUse",
            "expected computerUsePermissions, computerUseState, or computerUseApps",
        ));
    }
    snap.computer_use.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_bot_notes(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = expect_object(payload, "botNotes")?;
    let bot_id = string_key(obj, &["botId"])
        .ok_or_else(|| SettingsSuiteDomainError::invalid("botNotes", "missing botId"))?;
    let inner = obj.get("notes").and_then(Value::as_object).unwrap_or(obj);

    let revision = match inner.get("revision") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Null) | None => None,
        Some(_) => {
            return Err(SettingsSuiteDomainError::invalid(
                "botNotes.revision",
                "expected string or null",
            ));
        }
    };
    let notes = inner
        .get("notes")
        .and_then(Value::as_array)
        .ok_or_else(|| SettingsSuiteDomainError::invalid("botNotes.notes", "expected array"))?;
    if notes.len() > MAX_COLLECTION_ITEMS {
        return Err(SettingsSuiteDomainError::CapacityExceeded {
            resource: "botNotes".to_owned(),
            limit: MAX_COLLECTION_ITEMS as i32,
        });
    }
    let truncated = inner
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    insert_bounded(
        &mut snap.bot_notes.by_bot,
        bot_id,
        BotNotesEntryState {
            revision,
            notes: notes.clone(),
            truncated,
        },
        MAX_COLLECTION_ITEMS,
        "botNotesByBot",
    )?;
    snap.bot_notes.hydrated = true;
    Ok(())
}

fn extract_available_version(payload: &Map<String, Value>, environment_id: &str) -> Option<String> {
    if let Some(servers) = payload.get("appAndServers").and_then(Value::as_array) {
        let mut first_available: Option<String> = None;
        for entry in servers {
            let Some(e) = entry.as_object() else {
                continue;
            };
            if !e
                .get("updateAvailable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let Some(avail) = string_key(e, &["availableVersion"]) else {
                continue;
            };
            let is_local = e.get("isLocal").and_then(Value::as_bool).unwrap_or(false);
            let matches_env = string_key(e, &["id"]).as_deref() == Some(environment_id)
                || string_key(e, &["nodeId"]).as_deref() == Some(environment_id);
            if is_local || matches_env {
                return Some(avail);
            }
            if first_available.is_none() {
                first_available = Some(avail);
            }
        }
        if first_available.is_some() {
            return first_available;
        }
    }
    string_key(payload, &["targetVersion", "availableVersion"])
}

pub(super) fn hydrate_fleet_update(
    snap: &mut EnvironmentSettingsSnapshot,
    environment_id: &str,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let root = expect_object(payload, "fleetUpdate")?;
    let mut updated = false;

    if let Some(check) = root.get("fleetUpdateCheck") {
        let check_obj = expect_object(check, "fleetUpdateCheck")?;
        snap.fleet_update.checked_at = string_key(check_obj, &["checkedAt"]);
        snap.fleet_update.checking_more = check_obj
            .get("checkingMore")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        snap.fleet_update.available_version = extract_available_version(check_obj, environment_id);
        snap.fleet_update.latest_check = Some(check.clone());
        updated = true;
    } else if root.contains_key("appAndServers") || root.contains_key("checkedAt") {
        snap.fleet_update.checked_at = string_key(root, &["checkedAt"]);
        snap.fleet_update.checking_more = root
            .get("checkingMore")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        snap.fleet_update.available_version = extract_available_version(root, environment_id);
        snap.fleet_update.latest_check = Some(payload.clone());
        updated = true;
    }

    if let Some(apply) = root.get("fleetUpdateApply") {
        expect_object(apply, "fleetUpdateApply")?;
        snap.fleet_update.latest_apply = Some(apply.clone());
        updated = true;
    }

    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "fleetUpdate",
            "expected fleetUpdateCheck, fleetUpdateApply, or checkedAt/appAndServers",
        ));
    }
    snap.fleet_update.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_appearance(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let root = expect_object(payload, "appearance")?;
    let inner = root.get("appearance").unwrap_or(payload);
    expect_object(inner, "appearance")?;
    snap.appearance.appearance = Some(inner.clone());
    snap.appearance.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_proactive(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let root = expect_object(payload, "proactive")?;
    let inner = root.get("proactive").unwrap_or(payload);
    let inner_obj = expect_object(inner, "proactive")?;
    if let Some(status) = inner_obj.get("status") {
        snap.proactive.status = Some(status.clone());
    } else if inner_obj.contains_key("unreadBriefings") && inner_obj.contains_key("enabled") {
        snap.proactive.status = Some(inner.clone());
    }
    snap.proactive.latest_result = Some(inner.clone());
    snap.proactive.hydrated = true;
    Ok(())
}
