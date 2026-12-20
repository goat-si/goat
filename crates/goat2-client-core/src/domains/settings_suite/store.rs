//! Pure deterministic per-environment Settings Suite store (`MIG-05`).
//!
//! Hydrates and projects canonical versioned JSON snapshots (`schemaVersion: 1`) per
//! `environment_id` across all Settings Suite domains, preserves sibling keys during partial
//! Notification Preferences patches, and strips one-time webhook secrets from cached state.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::domains::settings_suite::hydrators::{
    hydrate_mcp_servers, hydrate_provider_accounts, hydrate_scheduled_tasks, hydrate_skills,
    hydrate_webhooks,
};
use crate::domains::settings_suite::hydrators_secondary::{
    hydrate_app_events, hydrate_appearance, hydrate_bot_notes, hydrate_computer_use,
    hydrate_fleet_update, hydrate_proactive,
};
use crate::domains::settings_suite::notifications::merge_notification_patch;
use crate::domains::settings_suite::types::{
    EnvironmentSettingsSnapshot, MAX_ENVIRONMENTS, MAX_PAYLOAD_JSON_BYTES,
    SETTINGS_SUITE_SCHEMA_VERSION, SettingsSection, SettingsSectionEnvelope,
    SettingsSuiteDomainError,
};

const MAX_ENV_ID_UTF16: usize = 256;

/// Unified per-environment Settings Suite projection store.
#[derive(Debug, Clone, Default)]
pub struct SettingsSuiteStore {
    environments: BTreeMap<String, EnvironmentSettingsSnapshot>,
}

impl SettingsSuiteStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// List all tracked environment IDs in deterministic sorted order.
    pub fn list_environments(&self) -> Vec<String> {
        self.environments.keys().cloned().collect()
    }

    /// Return the current monotonic revision for an environment (`0` if never hydrated).
    pub fn revision(&self, environment_id: &str) -> Result<i64, SettingsSuiteDomainError> {
        let env_id = validate_environment_id(environment_id)?;
        Ok(self
            .environments
            .get(&env_id)
            .map_or(0, |snap| snap.revision))
    }

    /// Remove all cached settings state for an environment. Returns `true` if present.
    pub fn remove_environment(
        &mut self,
        environment_id: &str,
    ) -> Result<bool, SettingsSuiteDomainError> {
        let env_id = validate_environment_id(environment_id)?;
        Ok(self.environments.remove(&env_id).is_some())
    }

    /// Return the complete canonical snapshot for an environment (or an empty schema-v1 default).
    pub fn snapshot_environment(
        &self,
        environment_id: &str,
    ) -> Result<EnvironmentSettingsSnapshot, SettingsSuiteDomainError> {
        let env_id = validate_environment_id(environment_id)?;
        Ok(self
            .environments
            .get(&env_id)
            .cloned()
            .unwrap_or_else(|| EnvironmentSettingsSnapshot::empty(env_id)))
    }

    /// Serialize the complete canonical environment snapshot (`schemaVersion: 1`) to JSON.
    pub fn snapshot_environment_json(
        &self,
        environment_id: &str,
    ) -> Result<(i64, String), SettingsSuiteDomainError> {
        let snap = self.snapshot_environment(environment_id)?;
        let rev = snap.revision;
        let json = serde_json::to_string(&snap).map_err(|err| {
            SettingsSuiteDomainError::SerializationFailed {
                reason: err.to_string(),
            }
        })?;
        Ok((rev, json))
    }

    /// Serialize a single projected section wrapped in a versioned [`SettingsSectionEnvelope`].
    pub fn snapshot_section_json(
        &self,
        environment_id: &str,
        section: SettingsSection,
    ) -> Result<(i64, String), SettingsSuiteDomainError> {
        let snap = self.snapshot_environment(environment_id)?;
        let data = section_value(&snap, section)?;
        let envelope = SettingsSectionEnvelope {
            schema_version: SETTINGS_SUITE_SCHEMA_VERSION,
            environment_id: snap.environment_id,
            section,
            revision: snap.revision,
            data,
        };
        let json = serde_json::to_string(&envelope).map_err(|err| {
            SettingsSuiteDomainError::SerializationFailed {
                reason: err.to_string(),
            }
        })?;
        Ok((snap.revision, json))
    }

    /// Hydrate one settings domain section for an environment from canonical host RPC JSON.
    pub fn hydrate_section_json(
        &mut self,
        environment_id: &str,
        section: SettingsSection,
        payload_json: &str,
    ) -> Result<(i64, String), SettingsSuiteDomainError> {
        let env_id = validate_environment_id(environment_id)?;
        let payload = parse_json_payload(payload_json)?;
        let mut next = self.clone_or_prepare_env(&env_id)?;

        match section {
            SettingsSection::ProviderAccounts => hydrate_provider_accounts(&mut next, &payload)?,
            SettingsSection::Skills => hydrate_skills(&mut next, &payload)?,
            SettingsSection::McpServers => hydrate_mcp_servers(&mut next, &payload)?,
            SettingsSection::ScheduledTasks => hydrate_scheduled_tasks(&mut next, &payload)?,
            SettingsSection::Webhooks => hydrate_webhooks(&mut next, &payload)?,
            SettingsSection::AppEvents => hydrate_app_events(&mut next, &payload)?,
            SettingsSection::ComputerUse => hydrate_computer_use(&mut next, &payload)?,
            SettingsSection::Notifications => {
                merge_notification_patch(&mut next.notifications, &payload)?;
            }
            SettingsSection::BotNotes => hydrate_bot_notes(&mut next, &payload)?,
            SettingsSection::FleetUpdate => hydrate_fleet_update(&mut next, &env_id, &payload)?,
            SettingsSection::Appearance => hydrate_appearance(&mut next, &payload)?,
            SettingsSection::Proactive => hydrate_proactive(&mut next, &payload)?,
        }

        next.revision = next.revision.saturating_add(1);
        let rev = next.revision;
        self.environments.insert(env_id.clone(), next);
        let (_, json) = self.snapshot_section_json(&env_id, section)?;
        Ok((rev, json))
    }

    /// Merge a partial Notification Preferences patch without wiping sibling keys.
    pub fn merge_notification_preferences_json(
        &mut self,
        environment_id: &str,
        patch_json: &str,
    ) -> Result<(i64, String), SettingsSuiteDomainError> {
        let env_id = validate_environment_id(environment_id)?;
        let payload = parse_json_payload(patch_json)?;
        let mut next = self.clone_or_prepare_env(&env_id)?;
        merge_notification_patch(&mut next.notifications, &payload)?;
        next.revision = next.revision.saturating_add(1);
        let rev = next.revision;
        self.environments.insert(env_id.clone(), next);
        let (_, json) = self.snapshot_section_json(&env_id, SettingsSection::Notifications)?;
        Ok((rev, json))
    }

    fn clone_or_prepare_env(
        &self,
        env_id: &str,
    ) -> Result<EnvironmentSettingsSnapshot, SettingsSuiteDomainError> {
        if let Some(existing) = self.environments.get(env_id) {
            return Ok(existing.clone());
        }
        if self.environments.len() >= MAX_ENVIRONMENTS {
            return Err(SettingsSuiteDomainError::CapacityExceeded {
                resource: "environments".to_owned(),
                limit: MAX_ENVIRONMENTS as i32,
            });
        }
        Ok(EnvironmentSettingsSnapshot::empty(env_id.to_owned()))
    }
}

fn validate_environment_id(raw: &str) -> Result<String, SettingsSuiteDomainError> {
    let utf16 = raw.encode_utf16().count();
    if utf16 == 0
        || utf16 > MAX_ENV_ID_UTF16
        || raw.trim() != raw
        || raw
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    {
        return Err(SettingsSuiteDomainError::invalid(
            "environmentId",
            "must be 1..=256 trimmed non-control UTF-16 code units",
        ));
    }
    Ok(raw.to_owned())
}

fn parse_json_payload(raw: &str) -> Result<Value, SettingsSuiteDomainError> {
    if raw.len() > MAX_PAYLOAD_JSON_BYTES {
        return Err(SettingsSuiteDomainError::CapacityExceeded {
            resource: "payloadJson".to_owned(),
            limit: MAX_PAYLOAD_JSON_BYTES as i32,
        });
    }
    serde_json::from_str(raw).map_err(|err| SettingsSuiteDomainError::InvalidJson {
        reason: err.to_string(),
    })
}

fn section_value(
    snap: &EnvironmentSettingsSnapshot,
    section: SettingsSection,
) -> Result<Value, SettingsSuiteDomainError> {
    let serialized = match section {
        SettingsSection::ProviderAccounts => serde_json::to_value(&snap.provider_accounts),
        SettingsSection::Skills => serde_json::to_value(&snap.skills),
        SettingsSection::McpServers => serde_json::to_value(&snap.mcp_servers),
        SettingsSection::ScheduledTasks => serde_json::to_value(&snap.scheduled_tasks),
        SettingsSection::Webhooks => serde_json::to_value(&snap.webhooks),
        SettingsSection::AppEvents => serde_json::to_value(&snap.app_events),
        SettingsSection::ComputerUse => serde_json::to_value(&snap.computer_use),
        SettingsSection::Notifications => serde_json::to_value(&snap.notifications),
        SettingsSection::BotNotes => serde_json::to_value(&snap.bot_notes),
        SettingsSection::FleetUpdate => serde_json::to_value(&snap.fleet_update),
        SettingsSection::Appearance => serde_json::to_value(&snap.appearance),
        SettingsSection::Proactive => serde_json::to_value(&snap.proactive),
    };
    serialized.map_err(|err| SettingsSuiteDomainError::SerializationFailed {
        reason: err.to_string(),
    })
}
