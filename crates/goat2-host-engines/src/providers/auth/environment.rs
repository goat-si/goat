//! Sign-in environment variables and two-phase write-ahead journal (`provider-secrets.json.wal`).

use super::super::*;

impl Providers {
    /// Commit paired `(secrets, instances)` updates using a two-phase write-ahead journal:
    /// 1. Write `provider-secrets.json.wal` (0600, fsynced) containing the previous secrets snapshot
    ///    and the exact SHA-256 of the target `provider-instances.json` bytes.
    /// 2. Atomically replace `provider-secrets.json`.
    /// 3. Atomically replace `provider-instances.json` (commit point).
    /// 4. Remove the WAL.
    ///
    /// On failure of step 3, immediately restores the previous secrets snapshot; if that rollback
    /// also fails, leaves the WAL on disk and marks `secrets_recovery_blocked` (fail closed).
    fn commit_secrets_and_instances_wal(
        &self,
        previous_secrets: &BTreeMap<String, BTreeMap<String, String>>,
        next_secrets: &BTreeMap<String, BTreeMap<String, String>>,
        next_instances: &[ProviderInstance],
        secrets_err_msg: &str,
    ) -> Result<(), String> {
        let instances_bytes = serde_json::to_vec_pretty(&for_file(next_instances))
            .map_err(|_| "Could not serialize the provider instance.".to_owned())?;
        let previous_providers_sha256 = match std::fs::read(&self.path) {
            Ok(bytes) => Some(sha256_hex(&bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => {
                return Err("Could not read current provider instances before saving.".to_owned());
            }
        };
        let previous_secrets_existed = std::fs::symlink_metadata(&self.secrets_path).is_ok();
        let wal = SecretsWal {
            previous_providers_sha256,
            expected_providers_sha256: sha256_hex(&instances_bytes),
            previous_secrets: previous_secrets.clone(),
            previous_secrets_existed,
        };
        settings::save_private(&self.secrets_wal_path, &wal)
            .map_err(|_| secrets_err_msg.to_owned())?;
        if settings::save_private(&self.secrets_path, next_secrets).is_err() {
            let _ = std::fs::remove_file(&self.secrets_wal_path);
            return Err(secrets_err_msg.to_owned());
        }
        if settings::save_private_bytes(&self.path, &instances_bytes).is_err() {
            let restored = if previous_secrets_existed {
                settings::save_private(&self.secrets_path, previous_secrets).is_ok()
            } else {
                match std::fs::remove_file(&self.secrets_path) {
                    Ok(()) => true,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
                    Err(_) => false,
                }
            };
            if restored {
                let _ = std::fs::remove_file(&self.secrets_wal_path);
                return Err("Could not save the provider instance.".to_owned());
            }
            self.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .secrets_recovery_blocked = true;
            return Err(
                "Could not save the provider instance or restore previous credentials; restart GOAT to recover."
                    .to_owned(),
            );
        }
        if std::fs::remove_file(&self.secrets_wal_path).is_err() {
            // Leave the store marked blocked so subsequent writers cannot diverge `providers.json`
            // while an old WAL remains on disk (prevents rollback over newer edits on restart).
            self.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .secrets_recovery_blocked = true;
            tracing::warn!(
                "could not remove committed provider secrets WAL; blocking further writes until recovery clears it"
            );
        }
        Ok(())
    }

    /// Ensure no unrecovered WAL blocks secrets or instances persistence; retries recovery once
    /// under the writer mutex (and reloads recovered secrets from disk) before failing closed.
    pub(in crate::providers) fn ensure_secrets_wal_clear(&self) -> Result<(), String> {
        let blocked = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .secrets_recovery_blocked;
        let wal_present = std::fs::symlink_metadata(&self.secrets_wal_path).is_ok();
        if !blocked && !wal_present {
            return Ok(());
        }
        if recover_secrets_wal(&self.path, &self.secrets_path, &self.secrets_wal_path).is_ok() {
            // Reload recovered secrets from disk so an initially-blocked empty in-memory map
            // never overwrites `provider-secrets.json` on the first write after recovery succeeds.
            let reloaded = match std::fs::read(&self.secrets_path) {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                    "Recovered provider secrets file is unreadable; blocking writes.".to_owned()
                })?,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
                Err(_) => {
                    return Err(
                        "Could not read recovered provider secrets file; blocking writes."
                            .to_owned(),
                    );
                }
            };
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.secrets = reloaded;
            state.secrets_recovery_blocked = false;
            return Ok(());
        }
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .secrets_recovery_blocked = true;
        Err("Provider credential store needs recovery before saving changes.".to_owned())
    }

    /// Keep a sign-in's values as the instance's environment variables (v1 keeps an env_var
    /// method's key there): merged into the secrets file, names on the instance (also as set by
    /// a sign-in, for sign-out), both saved atomically with a two-phase WAL. Refuses to overwrite
    /// user-configured environment variables that were not created by sign-in. Never logged; the
    /// list shows the names only.
    pub fn store_sign_in_environment(
        &self,
        host: &dyn ProvidersHost,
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
            self.ensure_secrets_wal_clear()?;
            let (instances, previous_secrets, secrets, version) = {
                let state = self.state.lock().expect("providers");
                let mut instances = state.instances.clone();
                let Some(instance) = instances.iter_mut().find(|i| i.instance_id == instance_id)
                else {
                    return Err(format!("No provider instance {instance_id}."));
                };
                for name in values.keys() {
                    if instance.environment.contains(name)
                        && !instance.sign_in_environment.contains(name)
                    {
                        return Err(format!(
                            "{name} is already configured in this provider's environment settings. Remove or update it there instead."
                        ));
                    }
                }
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
                let merged_env = settings::apply_environment(instance, &env_secrets, &patch)?;
                instance.environment = merged_env.keys().cloned().collect();
                config_secrets.extend(merged_env);
                let previous_secrets = state.secrets.clone();
                let mut secrets = previous_secrets.clone();
                secrets.insert(instance_id.to_owned(), config_secrets);
                (instances, previous_secrets, secrets, state.settings_version)
            };
            self.check_sign_in_values(&instances, &secrets)?;
            self.commit_secrets_and_instances_wal(
                &previous_secrets,
                &secrets,
                &instances,
                "Could not save the sign-in values.",
            )?;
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
    /// saved with the same two-phase WAL as [Self::store_sign_in_environment]. User-configured
    /// environment variables outside `sign_in_environment` are preserved. Returns the names removed.
    pub fn forget_sign_in_environment(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<Vec<String>, String> {
        let removed = {
            let _writer = self.writer.lock().expect("provider settings writer");
            self.ensure_secrets_wal_clear()?;
            let (instances, previous_secrets, secrets, version, removed) = {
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
                let previous_secrets = state.secrets.clone();
                let mut secrets = previous_secrets.clone();
                if values.is_empty() {
                    secrets.remove(instance_id);
                } else {
                    secrets.insert(instance_id.to_owned(), values);
                }
                (
                    instances,
                    previous_secrets,
                    secrets,
                    state.settings_version,
                    removed,
                )
            };
            self.commit_secrets_and_instances_wal(
                &previous_secrets,
                &secrets,
                &instances,
                "Could not remove the sign-in values.",
            )?;
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            // As for a sign-in: older probes land as stale; the sign-out probes again.
            invalidate_probes(&mut state, instance_id);
            removed
        };
        self.publish(host);
        Ok(removed)
    }
}
