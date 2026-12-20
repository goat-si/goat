//! Per-section domain hydrators and webhook one-time secret redaction for `SettingsSuiteStore`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::domains::settings_suite::types::{
    BotNotesEntryState, EnvironmentSettingsSnapshot, SettingsSuiteDomainError,
};

const MAX_COLLECTION_ITEMS: usize = 512;
const MAX_DELIVERIES_PER_TASK: usize = 200;

fn expect_object<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a Map<String, Value>, SettingsSuiteDomainError> {
    value
        .as_object()
        .ok_or_else(|| SettingsSuiteDomainError::invalid(field, "expected JSON object"))
}

fn string_key(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = obj.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Strip one-time webhook secret fields so cached snapshots never retain bearer/HMAC secrets.
fn redact_webhook_secrets(value: &Value) -> Value {
    let Some(obj) = value.as_object() else {
        return value.clone();
    };
    let mut cleaned = Map::new();
    let mut had_secret = false;
    for (k, v) in obj {
        if matches!(
            k.as_str(),
            "webhookSecretOnce" | "webhookSecret" | "secretOnce" | "token"
        ) {
            if !v.is_null() && v.as_str().is_none_or(|s| !s.is_empty()) {
                had_secret = true;
            }
            continue;
        }
        cleaned.insert(k.clone(), v.clone());
    }
    if had_secret {
        cleaned.insert("hasRotatedSecret".to_owned(), Value::Bool(true));
    }
    Value::Object(cleaned)
}

pub(super) fn hydrate_provider_accounts(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = expect_object(payload, "providerAccounts")?;
    let mut updated = false;

    for key in ["providers", "providerAccounts", "accounts"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            if arr.len() > MAX_COLLECTION_ITEMS {
                return Err(SettingsSuiteDomainError::CapacityExceeded {
                    resource: "providerAccounts".to_owned(),
                    limit: MAX_COLLECTION_ITEMS as i32,
                });
            }
            let mut accounts = BTreeMap::new();
            for item in arr {
                let item_obj = expect_object(item, "providerAccount")?;
                let id =
                    string_key(item_obj, &["instanceId", "id", "provider"]).ok_or_else(|| {
                        SettingsSuiteDomainError::invalid("providerAccount", "missing instanceId")
                    })?;
                accounts.insert(id, item.clone());
            }
            snap.provider_accounts.accounts = accounts;
            updated = true;
        }
    }

    if let Some(auth_states) = obj.get("authStates").and_then(Value::as_object) {
        if auth_states.len() > MAX_COLLECTION_ITEMS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "authStates".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
        for (id, state) in auth_states {
            if !id.trim().is_empty() {
                snap.provider_accounts
                    .auth_states
                    .insert(id.clone(), state.clone());
            }
        }
        updated = true;
    }

    if let Some(auth_state) = obj.get("authState") {
        let auth_obj = expect_object(auth_state, "authState")?;
        let id = string_key(auth_obj, &["instanceId", "providerId"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("authState", "missing instanceId"))?;
        snap.provider_accounts
            .auth_states
            .insert(id, auth_state.clone());
        updated = true;
    }

    if !updated && obj.contains_key("instanceId") && obj.contains_key("phase") {
        let id = string_key(obj, &["instanceId"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("instanceId", "must be non-empty"))?;
        snap.provider_accounts
            .auth_states
            .insert(id, payload.clone());
        updated = true;
    }

    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "providerAccounts",
            "expected providers/providerAccounts/accounts, authState, or authStates",
        ));
    }
    snap.provider_accounts.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_skills(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let root = expect_object(payload, "skills")?;
    let target = root
        .get("globalSkills")
        .and_then(Value::as_object)
        .unwrap_or(root);
    let mut updated = false;

    if let Some(dir) = target.get("globalSkillsDir").and_then(Value::as_str) {
        snap.skills.global_skills_dir = Some(dir.to_owned());
        updated = true;
    }
    if let Some(arr) = target.get("skills").and_then(Value::as_array) {
        if arr.len() > MAX_COLLECTION_ITEMS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "skills".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
        if let Some(scope_key) = string_key(root, &["projectScope", "cwd", "threadId"]) {
            snap.skills.project_skills.insert(scope_key, arr.clone());
        } else {
            snap.skills.global_skills = arr.clone();
        }
        updated = true;
    }
    if let Some(project_map) = root.get("projectSkills").and_then(Value::as_object) {
        if project_map.len() > MAX_COLLECTION_ITEMS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "projectSkills".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
        for (scope, list_val) in project_map {
            let list = list_val.as_array().ok_or_else(|| {
                SettingsSuiteDomainError::invalid("projectSkills", "expected array per scope")
            })?;
            snap.skills
                .project_skills
                .insert(scope.clone(), list.clone());
        }
        updated = true;
    }
    if let Some(disabled) = root.get("disabledBuiltInSkills").and_then(Value::as_array) {
        let mut deduped = Vec::new();
        for entry in disabled {
            let name = entry.as_str().ok_or_else(|| {
                SettingsSuiteDomainError::invalid("disabledBuiltInSkills", "expected strings")
            })?;
            if !name.is_empty() && !deduped.iter().any(|s| s == name) {
                deduped.push(name.to_owned());
            }
        }
        snap.skills.disabled_built_in_skills = deduped;
        updated = true;
    }
    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "skills",
            "expected globalSkills, skills, projectSkills, or disabledBuiltInSkills",
        ));
    }
    snap.skills.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_mcp_servers(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = expect_object(payload, "mcpServers")?;
    let mut updated = false;

    if let Some(arr) = obj
        .get("mcpServers")
        .or_else(|| obj.get("servers"))
        .and_then(Value::as_array)
    {
        if arr.len() > MAX_COLLECTION_ITEMS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "mcpServers".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
        let mut servers = BTreeMap::new();
        for item in arr {
            let item_obj = expect_object(item, "mcpServer")?;
            let name = string_key(item_obj, &["name", "id"])
                .ok_or_else(|| SettingsSuiteDomainError::invalid("mcpServer", "missing name"))?;
            servers.insert(name, item.clone());
        }
        snap.mcp_servers.servers = servers;
        updated = true;
    }

    if let Some(single) = obj.get("mcpServer") {
        let item_obj = expect_object(single, "mcpServer")?;
        let name = string_key(item_obj, &["name", "id"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("mcpServer", "missing name"))?;
        snap.mcp_servers.servers.insert(name, single.clone());
        updated = true;
    }

    if let Some(removed) = obj.get("removedName").and_then(Value::as_str) {
        snap.mcp_servers.servers.remove(removed);
        updated = true;
    }

    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "mcpServers",
            "expected mcpServers, servers, mcpServer, or removedName",
        ));
    }
    snap.mcp_servers.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_scheduled_tasks(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = expect_object(payload, "scheduledTasks")?;
    let mut updated = false;

    if let Some(arr) = obj
        .get("scheduledTasks")
        .or_else(|| obj.get("tasks"))
        .and_then(Value::as_array)
    {
        if arr.len() > MAX_COLLECTION_ITEMS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "scheduledTasks".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
        let mut tasks = BTreeMap::new();
        for item in arr {
            let item_obj = expect_object(item, "scheduledTask")?;
            let id = string_key(item_obj, &["id", "scheduledTaskId"])
                .ok_or_else(|| SettingsSuiteDomainError::invalid("scheduledTask", "missing id"))?;
            tasks.insert(id, redact_webhook_secrets(item));
        }
        snap.scheduled_tasks.tasks = tasks;
        updated = true;
    }

    if let Some(single) = obj.get("scheduledTask") {
        let item_obj = expect_object(single, "scheduledTask")?;
        let id = string_key(item_obj, &["id", "scheduledTaskId"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("scheduledTask", "missing id"))?;
        snap.scheduled_tasks
            .tasks
            .insert(id, redact_webhook_secrets(single));
        updated = true;
    }

    if let Some(deleted_id) = obj.get("deletedTaskId").and_then(Value::as_str) {
        snap.scheduled_tasks.tasks.remove(deleted_id);
        snap.webhooks.deliveries_by_task.remove(deleted_id);
        snap.webhooks.rotation_meta_by_task.remove(deleted_id);
        snap.app_events.attempts_by_task.remove(deleted_id);
        updated = true;
    }

    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "scheduledTasks",
            "expected scheduledTasks, tasks, scheduledTask, or deletedTaskId",
        ));
    }
    snap.scheduled_tasks.hydrated = true;
    Ok(())
}

pub(super) fn hydrate_webhooks(
    snap: &mut EnvironmentSettingsSnapshot,
    payload: &Value,
) -> Result<(), SettingsSuiteDomainError> {
    let obj = expect_object(payload, "webhooks")?;
    let mut updated = false;

    if let Some(deliveries) = obj
        .get("webhookDeliveries")
        .or_else(|| obj.get("deliveries"))
        .and_then(Value::as_array)
    {
        if deliveries.len() > MAX_DELIVERIES_PER_TASK {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "webhookDeliveries".to_owned(),
                limit: MAX_DELIVERIES_PER_TASK as i32,
            });
        }
        if let Some(task_id) = string_key(obj, &["scheduledTaskId", "taskId"]) {
            snap.webhooks
                .deliveries_by_task
                .insert(task_id, deliveries.clone());
        } else {
            let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for item in deliveries {
                let item_obj = expect_object(item, "webhookDelivery")?;
                let task_id =
                    string_key(item_obj, &["taskId", "scheduledTaskId"]).ok_or_else(|| {
                        SettingsSuiteDomainError::invalid("webhookDelivery", "missing taskId")
                    })?;
                grouped.entry(task_id).or_default().push(item.clone());
            }
            for (task_id, list) in grouped {
                snap.webhooks.deliveries_by_task.insert(task_id, list);
            }
        }
        updated = true;
    }

    if let Some(rotation) = obj
        .get("scheduledTaskWebhookRotation")
        .or_else(|| obj.get("webhookRotation"))
    {
        let rot_obj = expect_object(rotation, "scheduledTaskWebhookRotation")?;
        let task_id = string_key(rot_obj, &["scheduledTaskId", "taskId", "id"])
            .or_else(|| string_key(obj, &["scheduledTaskId", "taskId"]))
            .ok_or_else(|| {
                SettingsSuiteDomainError::invalid("scheduledTaskWebhookRotation", "missing taskId")
            })?;
        snap.webhooks
            .rotation_meta_by_task
            .insert(task_id, redact_webhook_secrets(rotation));
        updated = true;
    }

    if !updated {
        return Err(SettingsSuiteDomainError::invalid(
            "webhooks",
            "expected webhookDeliveries/deliveries or scheduledTaskWebhookRotation",
        ));
    }
    snap.webhooks.hydrated = true;
    Ok(())
}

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
            snap.app_events
                .attempts_by_task
                .insert(task_id, attempts.clone());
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
                snap.app_events.attempts_by_task.insert(task_id, list);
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
        snap.computer_use
            .allowed_apps_by_thread
            .insert(thread_id, apps.clone());
        updated = true;
    } else if obj.contains_key("threadId") && obj.contains_key("apps") {
        let thread_id = string_key(obj, &["threadId"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("threadId", "must be non-empty"))?;
        let apps = obj
            .get("apps")
            .and_then(Value::as_array)
            .ok_or_else(|| SettingsSuiteDomainError::invalid("apps", "expected array"))?;
        snap.computer_use
            .allowed_apps_by_thread
            .insert(thread_id, apps.clone());
        updated = true;
    } else if obj.contains_key("emergencyStopped") {
        snap.computer_use.control_state = Some(payload.clone());
        updated = true;
    } else if obj.contains_key("readiness") && obj.contains_key("platform") {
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

    snap.bot_notes.by_bot.insert(
        bot_id,
        BotNotesEntryState {
            revision,
            notes: notes.clone(),
            truncated,
        },
    );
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
