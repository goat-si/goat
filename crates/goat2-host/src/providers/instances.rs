use std::collections::BTreeMap;
use std::path::Path;

use goat2_contracts::ServerProviderState;

use super::settings;
use super::state::{
    ACP_REGISTRY, CHECKING, ProviderInstance, ProviderRefusal, Providers, State, invalidate_probes,
    merged_config, partition_instance_secrets, secret_config_storage_key, short_secret,
    status_only, valid_instance_id,
};
use crate::core::Host;

impl Providers {
    /// Keep a sign-in's values as the instance's environment variables (v1 keeps an env_var
    /// method's key there): merged into the secrets file, names on the instance (also as set by
    /// a sign-in, for sign-out), both saved atomically, values first. Never logged; the list
    /// shows the names only.
    pub fn store_sign_in_environment(
        &self,
        host: &Host,
        instance_id: &str,
        values: BTreeMap<String, String>,
    ) -> Result<(), String> {
        // Checked before anything is written (see MIN_SECRET_CHARS).
        if let Some(refusal) = values
            .iter()
            .find_map(|(name, value)| short_secret(name, value))
        {
            return Err(refusal);
        }
        {
            let _writer = self.writer.lock().expect("provider settings writer");
            let (instances, secrets, version) = {
                let state = self.state.lock().expect("providers");
                let mut instances = state.instances.clone();
                let Some(instance) = instances.iter_mut().find(|i| i.instance_id == instance_id)
                else {
                    return Err(format!("No provider instance {instance_id}."));
                };
                for name in values.keys() {
                    if !instance.sign_in_environment.contains(name) {
                        instance.sign_in_environment.push(name.clone());
                    }
                }
                let patch: Vec<goat2_contracts::ProviderEnvironmentPatch> = values
                    .into_iter()
                    .map(|(name, value)| goat2_contracts::ProviderEnvironmentPatch {
                        name,
                        value: Some(value),
                        sensitive: Some(true),
                    })
                    .collect();
                let existing_secrets = state.secrets.get(instance_id).cloned().unwrap_or_default();
                let (mut config_secrets, env_secrets) =
                    partition_instance_secrets(&existing_secrets);
                let merged_env = settings::apply_environment(&env_secrets, &patch)?;
                instance.environment = merged_env.keys().cloned().collect();
                config_secrets.extend(merged_env);
                let mut secrets = state.secrets.clone();
                secrets.insert(instance_id.to_owned(), config_secrets);
                (instances, secrets, state.settings_version)
            };
            settings::save_private(&self.secrets_path, &secrets)
                .map_err(|_| "Could not save the sign-in values.".to_owned())?;
            save(&self.path, &instances)
                .map_err(|_| "Could not save the provider instance.".to_owned())?;
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            // A probe started with the old environment (also during the save) lands as stale;
            // the sign-in flow probes the instance again after it succeeds.
            invalidate_probes(&mut state, instance_id);
        }
        self.publish(host);
        Ok(())
    }

    /// Sign-out: remove the variables a sign-in set from the instance (secrets file and names),
    /// saved as [Self::store_sign_in_environment] saves. Returns the names removed.
    pub fn forget_sign_in_environment(
        &self,
        host: &Host,
        instance_id: &str,
    ) -> Result<Vec<String>, String> {
        let removed = {
            let _writer = self.writer.lock().expect("provider settings writer");
            let (instances, secrets, version, removed) = {
                let state = self.state.lock().expect("providers");
                let mut instances = state.instances.clone();
                let Some(instance) = instances.iter_mut().find(|i| i.instance_id == instance_id)
                else {
                    return Err(format!("No provider instance {instance_id}."));
                };
                let removed = std::mem::take(&mut instance.sign_in_environment);
                if removed.is_empty() {
                    return Ok(removed);
                }
                let mut values = state.secrets.get(instance_id).cloned().unwrap_or_default();
                for name in &removed {
                    values.remove(name);
                }
                instance.environment.retain(|name| !removed.contains(name));
                let mut secrets = state.secrets.clone();
                if values.is_empty() {
                    secrets.remove(instance_id);
                } else {
                    secrets.insert(instance_id.to_owned(), values);
                }
                (instances, secrets, state.settings_version, removed)
            };
            settings::save_private(&self.secrets_path, &secrets)
                .map_err(|_| "Could not remove the sign-in values.".to_owned())?;
            save(&self.path, &instances)
                .map_err(|_| "Could not save the provider instance.".to_owned())?;
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            // As for a sign-in: older probes land as stale; the sign-out probes again.
            invalidate_probes(&mut state, instance_id);
            removed
        };
        self.publish(host);
        Ok(removed)
    }

    /// Add or change an instance (v1 settings `providerInstances` upsert), save, publish.
    /// `config` and `environment` are patches over what the instance has (v1
    /// ProviderUpdateInput): omitted keys and variables stay as they are.
    pub fn set_instance(
        &self,
        host: &Host,
        mut next: ProviderInstance,
        config: &goat2_contracts::ProviderConfigPatch,
        environment: &[goat2_contracts::ProviderEnvironmentPatch],
    ) -> Result<(), ProviderRefusal> {
        // The id names the instance's home folder: v1's slug rule, checked before any path.
        if !valid_instance_id(&next.instance_id) {
            return Err(ProviderRefusal::Invalid(
                "instanceId must start with a letter and use only letters, digits, '_' or '-' (at most 64)".into(),
            ));
        }
        if next.driver == ACP_REGISTRY && self.registry.get().is_none() {
            return Err(ProviderRefusal::DriverUnavailable(format!(
                "This GOAT 2 build has no {} driver yet.",
                next.driver
            )));
        }
        if next.driver != ACP_REGISTRY && self.factory_of(&next).is_none() {
            return Err(ProviderRefusal::DriverUnavailable(format!(
                "This GOAT 2 build has no {} driver yet.",
                next.driver
            )));
        }
        // Short secrets are refused before anything is written (see MIN_SECRET_CHARS): secret
        // config keys as apply_config stores them (trimmed); environment variables are checked
        // after apply_environment below so reserved names still fail with their own error.
        for (key, value) in &config.0 {
            if settings::is_secret_config_key(&next.driver, key)
                && let Some(refusal) = value.as_deref().and_then(|v| short_secret(key, v.trim()))
            {
                return Err(ProviderRefusal::Invalid(refusal));
            }
        }
        let _writer = self.writer.lock().expect("provider settings writer");
        let (instances, secrets, secrets_changed, full_config, version) = {
            let state = self.state.lock().expect("providers");
            // Ids name folders, and macOS folders ignore case: two ids that differ only in
            // case would share one home (and its credentials).
            if let Some(other) = state.instances.iter().find(|i| {
                i.instance_id != next.instance_id
                    && i.instance_id.eq_ignore_ascii_case(&next.instance_id)
            }) {
                return Err(ProviderRefusal::Invalid(format!(
                    "instanceId {} differs from the existing {} only in letter case",
                    next.instance_id, other.instance_id
                )));
            }
            // An instance keeps its driver and agent: two windows can pick the same id for two
            // different agents, and an update must never turn one agent's instance (its config,
            // secrets and home) into another's.
            if let Some(current) = state
                .instances
                .iter()
                .find(|i| i.instance_id == next.instance_id)
            {
                if current.driver != next.driver {
                    return Err(ProviderRefusal::Invalid(format!(
                        "{} uses driver {}; it cannot change to {}",
                        current.instance_id, current.driver, next.driver
                    )));
                }
                // Only a registry instance runs an agent; a built-in driver ignores the field.
                if current.driver == ACP_REGISTRY && current.acp_agent_id != next.acp_agent_id {
                    return Err(ProviderRefusal::Invalid(format!(
                        "{} already runs agent {}; it cannot become {}",
                        current.instance_id,
                        current.acp_agent_id.as_deref().unwrap_or("none"),
                        next.acp_agent_id.as_deref().unwrap_or("none")
                    )));
                }
            }
            // Saved first: a failed save changes nothing.
            let mut instances = state.instances.clone();
            let existing = instances.iter().find(|i| i.instance_id == next.instance_id);
            let signed_in_names = existing
                .map(|i| i.sign_in_environment.clone())
                .unwrap_or_default();
            let existing_secrets = state.secrets.get(&next.instance_id);
            let current_full_config = existing
                .map(|i| merged_config(i, existing_secrets))
                .unwrap_or_default();
            let full_config = settings::apply_config(
                &next.driver,
                next.instance_id == next.driver,
                &current_full_config,
                config,
            )
            .map_err(ProviderRefusal::Invalid)?;
            let mut non_secret_config = BTreeMap::new();
            let mut secret_config_names = Vec::new();
            let mut config_secrets = BTreeMap::new();
            for (k, v) in &full_config {
                if settings::is_secret_config_key(&next.driver, k) {
                    secret_config_names.push(k.clone());
                    config_secrets.insert(secret_config_storage_key(k), v.clone());
                } else {
                    non_secret_config.insert(k.clone(), v.clone());
                }
            }
            next.config = non_secret_config;
            next.secret_config = secret_config_names;
            if next.driver == ACP_REGISTRY
                && let Some(registry) = self.registry.get()
            {
                let source = next.config.get(settings::SOURCE).map(String::as_str);
                let agent_id = next.acp_agent_id.as_deref().filter(|a| !a.is_empty());
                let is_local = source == Some("local")
                    || (source != Some("registry")
                        && agent_id.is_some_and(|id| {
                            goat2_engine_acp::registry::local_presets::LocalPreset::find(id)
                                .is_some()
                        }));
                if !is_local && agent_id.is_none() {
                    return Err(ProviderRefusal::Invalid(
                        "An acpRegistry instance needs its acpAgentId.".into(),
                    ));
                }
                if let Some(id) = agent_id
                    && !registry.valid_agent_id(id)
                {
                    return Err(ProviderRefusal::Invalid(
                        "acpAgentId must be an ACP Registry agent id: lowercase letters, digits, '.', '_' or '-', at most 128 characters.".into(),
                    ));
                }
            }
            let (_, existing_env) = existing_secrets
                .map(partition_instance_secrets)
                .unwrap_or_default();
            let env_values = settings::apply_environment(&existing_env, environment)
                .map_err(ProviderRefusal::Invalid)?;
            // Fail closed when `sensitive` is omitted (`None`): every environment variable is
            // persisted in provider-secrets.json unless explicitly marked `sensitive: Some(false)`.
            for change in environment {
                if change.sensitive != Some(false)
                    && let Some(refusal) =
                        (change.value.as_deref()).and_then(|v| short_secret(&change.name, v))
                {
                    return Err(ProviderRefusal::Invalid(refusal));
                }
            }
            next.environment = env_values.keys().cloned().collect();
            // Names a sign-in set stay marked while the instance still has them.
            next.sign_in_environment = signed_in_names
                .into_iter()
                .filter(|name| env_values.contains_key(name))
                .collect();
            match instances
                .iter_mut()
                .find(|i| i.instance_id == next.instance_id)
            {
                Some(existing) => *existing = next.clone(),
                None => instances.push(next.clone()),
            }
            // Values first, then the instance that names them; both atomic. Nothing changes in
            // memory unless both are saved.
            let mut combined_secrets = env_values;
            combined_secrets.extend(config_secrets);
            let mut secrets = state.secrets.clone();
            if combined_secrets.is_empty() {
                secrets.remove(&next.instance_id);
            } else {
                secrets.insert(next.instance_id.clone(), combined_secrets);
            }
            let changed = secrets != state.secrets;
            (
                instances,
                secrets,
                changed,
                full_config,
                state.settings_version,
            )
        };
        // Saved with only the writer mutex held (never the state: probes, publishing and
        // refreshes go on meanwhile). Until the apply below, readers see the old settings; the
        // apply bumps the instance's generation, so a probe started from them lands as stale.
        if secrets_changed {
            settings::save_private(&self.secrets_path, &secrets).map_err(|e| {
                ProviderRefusal::Internal(format!("provider environment not saved: {e}"))
            })?;
        }
        save(&self.path, &instances)
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        {
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            invalidate_probes(&mut state, &next.instance_id);
            if next.driver == ACP_REGISTRY
                && let Some(registry) = self.registry.get()
            {
                registry.sync_instance(&next);
            }
            if next.driver == crate::engine::acp::ANTIGRAVITY {
                crate::engine::acp::update_antigravity_auth(
                    &self.data_dir,
                    &next.instance_id,
                    &full_config,
                );
            }
            if !next.enabled {
                state.probes.insert(
                    next.instance_id.clone(),
                    status_only(ServerProviderState::Disabled, "Turned off in settings."),
                );
                if next.driver == ACP_REGISTRY {
                    self.forget_registry_sign_in(&mut state, &next);
                }
            } else if state
                .probes
                .get(&next.instance_id)
                .is_none_or(|p| p.status == ServerProviderState::Disabled)
            {
                // Turned back on, or new: listed as being checked until its probe lands (a
                // frame is the whole list, so the row must not vanish meanwhile).
                state.probes.insert(
                    next.instance_id.clone(),
                    status_only(ServerProviderState::Warning, CHECKING),
                );
            }
        }
        self.publish(host);
        Ok(())
    }

    /// Delete a user-added provider instance (extra account or ACP agent), its stored config and
    /// environment secrets, and its GOAT-owned per-instance credential/home files. Refuses
    /// deleting built-in default instances (where `driver != "acpRegistry"` and
    /// `instance_id == driver`).
    pub fn delete_instance(&self, host: &Host, instance_id: &str) -> Result<(), ProviderRefusal> {
        if !valid_instance_id(instance_id) {
            return Err(ProviderRefusal::Invalid(
                "instanceId must start with a letter and use only letters, digits, '_' or '-' (at most 64)".into(),
            ));
        }
        let _writer = self.writer.lock().expect("provider settings writer");
        let (removed, instances, secrets, secrets_changed, version) = {
            let state = self.state.lock().expect("providers");
            let Some(pos) = state
                .instances
                .iter()
                .position(|i| i.instance_id == instance_id)
            else {
                return Err(ProviderRefusal::NotFound(format!(
                    "No provider instance {instance_id}."
                )));
            };
            let existing = &state.instances[pos];
            if existing.driver != ACP_REGISTRY && existing.instance_id == existing.driver {
                return Err(ProviderRefusal::Invalid(format!(
                    "The built-in {} provider cannot be deleted. Disable it instead.",
                    existing.driver
                )));
            }
            let mut instances = state.instances.clone();
            let removed = instances.remove(pos);
            let mut secrets = state.secrets.clone();
            secrets.remove(instance_id);
            let changed = secrets != state.secrets;
            (removed, instances, secrets, changed, state.settings_version)
        };
        // Save instances first so a failed write of `providers.json` never erases secrets for an
        // instance that is still listed on disk.
        save(&self.path, &instances)
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        if secrets_changed {
            settings::save_private(&self.secrets_path, &secrets).map_err(|e| {
                ProviderRefusal::Internal(format!("provider environment not saved: {e}"))
            })?;
        }
        let home = self.homes.join(instance_id);
        {
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            // Keep `state.gens` monotonically bumped (via `invalidate_probes`) so an in-flight
            // probe for the deleted instance cannot land as fresh if the same id is re-added.
            invalidate_probes(&mut state, instance_id);
            state.probes.remove(instance_id);
            state.auth.remove(instance_id);
            state.row_gens.remove(instance_id);
            if removed.driver == ACP_REGISTRY {
                self.forget_registry_sign_in(&mut state, &removed);
                if let Some(registry) = self.registry.get() {
                    registry.remove_instance(&removed);
                }
            }
            if removed.driver == crate::engine::acp::ANTIGRAVITY {
                crate::engine::acp::remove_antigravity_auth(
                    &self.data_dir,
                    instance_id,
                    Some(&home),
                );
            }
        }
        // Best-effort cleanup of GOAT-owned per-instance credentials and isolated home directories.
        // Never touches user-supplied `homePath` or `shadowHomePath`.
        if std::fs::symlink_metadata(&home).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        {
            let _ = std::fs::remove_dir_all(&home);
        }
        if removed.driver == crate::engine::acp::GROK {
            let grok_auth = goat2_engine_acp::agents::grok_auth::GrokAuth::new(
                self.data_dir
                    .join("providers")
                    .join(crate::engine::acp::GROK),
            );
            let _ = grok_auth.remove_key(instance_id);
        }
        if removed.driver == crate::engine::acp::ANTIGRAVITY {
            let dirs = goat2_engine_acp::agents::antigravity_auth::instance_directories(
                &self.data_dir,
                instance_id,
            );
            if std::fs::symlink_metadata(&dirs.profile)
                .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            {
                let _ = std::fs::remove_dir_all(&dirs.profile);
            }
            let tmp_root = self.data_dir.join("antigravity-tmp");
            if dirs.runtime_temp.starts_with(&tmp_root)
                && std::fs::symlink_metadata(&dirs.runtime_temp)
                    .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            {
                let _ = std::fs::remove_dir_all(&dirs.runtime_temp);
            }
        }
        self.publish(host);
        Ok(())
    }

    /// The in-memory half of a settings write, after both files are saved. The writer read
    /// `version` under the same writer mutex it still holds, so no other write came between.
    fn apply_settings(
        &self,
        state: &mut State,
        version: u64,
        instances: Vec<ProviderInstance>,
        secrets: BTreeMap<String, BTreeMap<String, String>>,
    ) {
        debug_assert_eq!(
            state.settings_version, version,
            "a provider settings write ran without the writer mutex"
        );
        state.settings_version += 1;
        state.instances = instances;
        state.secrets = secrets;
    }
}

/// The instances file, readable by this user only (it can hold paths).
fn save(path: &Path, instances: &[ProviderInstance]) -> std::io::Result<()> {
    settings::save_private(path, &instances)
}
