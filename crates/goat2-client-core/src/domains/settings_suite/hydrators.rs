//! Primary domain hydrators (providers, skills, MCP, scheduled tasks, webhooks) and recursive
//! webhook secret redaction for `SettingsSuiteStore`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::domains::settings_suite::types::{
    EnvironmentSettingsSnapshot, SettingsSuiteDomainError,
};

pub(super) const MAX_COLLECTION_ITEMS: usize = 512;
pub(super) const MAX_DELIVERIES_PER_TASK: usize = 200;
const MAX_REDACT_DEPTH: usize = 32;

pub(super) fn expect_object<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a Map<String, Value>, SettingsSuiteDomainError> {
    value
        .as_object()
        .ok_or_else(|| SettingsSuiteDomainError::invalid(field, "expected JSON object"))
}

pub(super) fn string_key(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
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

pub(super) fn insert_bounded<V>(
    map: &mut BTreeMap<String, V>,
    key: String,
    val: V,
    limit: usize,
    resource: &str,
) -> Result<(), SettingsSuiteDomainError> {
    if !map.contains_key(&key) && map.len() >= limit {
        return Err(SettingsSuiteDomainError::CapacityExceeded {
            resource: resource.to_owned(),
            limit: limit as i32,
        });
    }
    map.insert(key, val);
    Ok(())
}

/// Recursively strip one-time webhook secret fields so cached snapshots never retain secrets.
/// When `webhookSecretOnce` is stripped, sets `secretAlreadyRevealed: true` and `hasRotatedSecret: true`.
fn redact_webhook_secrets(value: &Value) -> Value {
    redact_webhook_secrets_depth(value, 0)
}

fn redact_webhook_secrets_depth(value: &Value, depth: usize) -> Value {
    if depth >= MAX_REDACT_DEPTH {
        return Value::Null;
    }
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| redact_webhook_secrets_depth(v, depth + 1))
                .collect(),
        ),
        Value::Object(obj) => {
            let mut cleaned = Map::new();
            let mut stripped_once = false;
            let mut stripped_any = false;
            for (k, v) in obj {
                if matches!(
                    k.as_str(),
                    "webhookSecretOnce" | "webhookSecret" | "secretOnce" | "token"
                ) {
                    if !v.is_null() && v.as_str().is_none_or(|s| !s.is_empty()) {
                        stripped_any = true;
                        if k == "webhookSecretOnce" {
                            stripped_once = true;
                        }
                    }
                    continue;
                }
                cleaned.insert(k.clone(), redact_webhook_secrets_depth(v, depth + 1));
            }
            if stripped_any {
                cleaned.insert("hasRotatedSecret".to_owned(), Value::Bool(true));
            }
            if stripped_once {
                cleaned.insert("secretAlreadyRevealed".to_owned(), Value::Bool(true));
            }
            Value::Object(cleaned)
        }
        other => other.clone(),
    }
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
        for (id, state) in auth_states {
            if !id.trim().is_empty() {
                insert_bounded(
                    &mut snap.provider_accounts.auth_states,
                    id.clone(),
                    state.clone(),
                    MAX_COLLECTION_ITEMS,
                    "authStates",
                )?;
            }
        }
        updated = true;
    }

    if let Some(auth_state) = obj.get("authState") {
        let auth_obj = expect_object(auth_state, "authState")?;
        let id = string_key(auth_obj, &["instanceId", "providerId"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("authState", "missing instanceId"))?;
        insert_bounded(
            &mut snap.provider_accounts.auth_states,
            id,
            auth_state.clone(),
            MAX_COLLECTION_ITEMS,
            "authStates",
        )?;
        updated = true;
    }

    if !updated && obj.contains_key("instanceId") && obj.contains_key("phase") {
        let id = string_key(obj, &["instanceId"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("instanceId", "must be non-empty"))?;
        insert_bounded(
            &mut snap.provider_accounts.auth_states,
            id,
            payload.clone(),
            MAX_COLLECTION_ITEMS,
            "authStates",
        )?;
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
    let has_global_wrapper = root
        .get("globalSkills")
        .and_then(Value::as_object)
        .is_some();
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
        if !has_global_wrapper {
            if let Some(scope_key) = string_key(root, &["projectScope", "cwd", "threadId"]) {
                insert_bounded(
                    &mut snap.skills.project_skills,
                    scope_key,
                    arr.clone(),
                    MAX_COLLECTION_ITEMS,
                    "projectSkills",
                )?;
            } else {
                snap.skills.global_skills = arr.clone();
            }
        } else {
            snap.skills.global_skills = arr.clone();
        }
        updated = true;
    }
    if let Some(project_map) = root.get("projectSkills").and_then(Value::as_object) {
        for (scope, list_val) in project_map {
            let list = list_val.as_array().ok_or_else(|| {
                SettingsSuiteDomainError::invalid("projectSkills", "expected array per scope")
            })?;
            if list.len() > MAX_COLLECTION_ITEMS {
                return Err(SettingsSuiteDomainError::CapacityExceeded {
                    resource: "projectSkills[]".to_owned(),
                    limit: MAX_COLLECTION_ITEMS as i32,
                });
            }
            insert_bounded(
                &mut snap.skills.project_skills,
                scope.clone(),
                list.clone(),
                MAX_COLLECTION_ITEMS,
                "projectSkills",
            )?;
        }
        updated = true;
    }
    let disabled_src = root.get("disabledBuiltInSkills").or_else(|| {
        root.get("settings")
            .and_then(Value::as_object)
            .and_then(|s| s.get("disabledBuiltInSkills"))
    });
    if let Some(disabled) = disabled_src.and_then(Value::as_array) {
        if disabled.len() > MAX_COLLECTION_ITEMS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "disabledBuiltInSkills".to_owned(),
                limit: MAX_COLLECTION_ITEMS as i32,
            });
        }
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
    let root = expect_object(payload, "mcpServers")?;
    let obj = root
        .get("settings")
        .and_then(Value::as_object)
        .unwrap_or(root);
    let mut updated = false;

    if let Some(collection) = obj.get("mcpServers").or_else(|| obj.get("servers")) {
        let mut servers = BTreeMap::new();
        if let Some(arr) = collection.as_array() {
            if arr.len() > MAX_COLLECTION_ITEMS {
                return Err(SettingsSuiteDomainError::CapacityExceeded {
                    resource: "mcpServers".to_owned(),
                    limit: MAX_COLLECTION_ITEMS as i32,
                });
            }
            for item in arr {
                let item_obj = expect_object(item, "mcpServer")?;
                let name = string_key(item_obj, &["name", "id"]).ok_or_else(|| {
                    SettingsSuiteDomainError::invalid("mcpServer", "missing name")
                })?;
                servers.insert(name, item.clone());
            }
        } else if let Some(map_obj) = collection.as_object() {
            if map_obj.len() > MAX_COLLECTION_ITEMS {
                return Err(SettingsSuiteDomainError::CapacityExceeded {
                    resource: "mcpServers".to_owned(),
                    limit: MAX_COLLECTION_ITEMS as i32,
                });
            }
            for (name, val) in map_obj {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return Err(SettingsSuiteDomainError::invalid(
                        "mcpServers",
                        "server name key must not be blank",
                    ));
                }
                expect_object(val, "mcpServer")?;
                servers.insert(trimmed.to_owned(), val.clone());
            }
        } else {
            return Err(SettingsSuiteDomainError::invalid(
                "mcpServers",
                "expected JSON object map or array",
            ));
        }
        snap.mcp_servers.servers = servers;
        updated = true;
    }

    if let Some(single) = obj.get("mcpServer") {
        let item_obj = expect_object(single, "mcpServer")?;
        let name = string_key(item_obj, &["name", "id"])
            .ok_or_else(|| SettingsSuiteDomainError::invalid("mcpServer", "missing name"))?;
        insert_bounded(
            &mut snap.mcp_servers.servers,
            name,
            single.clone(),
            MAX_COLLECTION_ITEMS,
            "mcpServers",
        )?;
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
        insert_bounded(
            &mut snap.scheduled_tasks.tasks,
            id,
            redact_webhook_secrets(single),
            MAX_COLLECTION_ITEMS,
            "scheduledTasks",
        )?;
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
            insert_bounded(
                &mut snap.webhooks.deliveries_by_task,
                task_id,
                deliveries.clone(),
                MAX_COLLECTION_ITEMS,
                "webhookDeliveriesByTask",
            )?;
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
                insert_bounded(
                    &mut snap.webhooks.deliveries_by_task,
                    task_id,
                    list,
                    MAX_COLLECTION_ITEMS,
                    "webhookDeliveriesByTask",
                )?;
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
            .or_else(|| {
                rot_obj
                    .get("task")
                    .and_then(Value::as_object)
                    .and_then(|t| string_key(t, &["scheduledTaskId", "taskId", "id"]))
            })
            .or_else(|| string_key(obj, &["scheduledTaskId", "taskId"]))
            .ok_or_else(|| {
                SettingsSuiteDomainError::invalid("scheduledTaskWebhookRotation", "missing taskId")
            })?;
        insert_bounded(
            &mut snap.webhooks.rotation_meta_by_task,
            task_id,
            redact_webhook_secrets(rotation),
            MAX_COLLECTION_ITEMS,
            "webhookRotationMetaByTask",
        )?;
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
