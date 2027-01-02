//! Provider instance settings writes: adding, patching, importing and deleting instances, their
//! private homes, and the instances and secrets files.

use super::*;

/// Refuses the id of a new instance that one of `instances` has, in any letter case.
pub(super) fn refuse_taken(
    instances: &[ProviderInstance],
    instance_id: &str,
) -> Result<(), ProviderRefusal> {
    let taken = |i: &ProviderInstance| i.instance_id.eq_ignore_ascii_case(instance_id);
    match instances.iter().find(|i| taken(i)) {
        Some(other) => Err(ProviderRefusal::Exists(format!(
            "There is already an account with the id {}.",
            other.instance_id
        ))),
        None => Ok(()),
    }
}

impl Providers {
    /// Add or change an instance (v1 settings `providerInstances` upsert), save, publish.
    /// `config` and `environment` are patches over what the instance has (v1
    /// ProviderUpdateInput): omitted keys and variables stay as they are.
    ///
    /// Refused while the Vault fence is on when the change is not everybody's to make ([fence_change]). Gives what the person
    /// has to know when GOAT does not use a new value.
    pub fn set_instance(
        &self,
        host: &dyn ProvidersHost,
        next: ProviderInstance,
        config: &goat2_contracts::ProviderConfigPatch,
        environment: &[goat2_contracts::ProviderEnvironmentPatch],
    ) -> Result<Option<String>, ProviderRefusal> {
        self.write_instance(host, next, config, environment, false)
    }

    /// [Self::set_instance], or with `create_only` the same for a new instance only: a taken id is refused under the
    /// writer lock, so of two adds that picked the same id one is made and the other is told.
    pub(super) fn write_instance(
        &self,
        host: &dyn ProvidersHost,
        mut next: ProviderInstance,
        config: &goat2_contracts::ProviderConfigPatch,
        environment: &[goat2_contracts::ProviderEnvironmentPatch],
        create_only: bool,
    ) -> Result<Option<String>, ProviderRefusal> {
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
        let _writer = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.ensure_secrets_wal_clear()
            .map_err(ProviderRefusal::Internal)?;
        let before = self.before_change();
        let (instances, secrets, secrets_changed, row_stays, full_config, version) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if create_only {
                refuse_taken(&state.instances, &next.instance_id)?;
            }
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
            let env_values = settings::apply_environment(&next, &existing_env, environment)
                .map_err(ProviderRefusal::Invalid)?;
            next.own_data_home = match instances.iter().find(|i| i.instance_id == next.instance_id)
            {
                Some(existing) => existing.own_data_home,
                None => cloud_accounts::needs_own_data_home(&next, &instances),
            };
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
            let row_stays = instances
                .iter()
                .find(|i| i.instance_id == next.instance_id)
                .is_some_and(|now| only_auto_compact_window_differs(now, &next));
            match instances
                .iter_mut()
                .find(|i| i.instance_id == next.instance_id)
            {
                Some(existing) => *existing = next.clone(),
                None => instances.push(next.clone()),
            }
            // `autoSwitchAccount` is a per-host, per-provider preference: propagate explicit
            // updates across sibling accounts of the same provider so toggling off on account A
            // and back on from account B never leaves a stale opt-out behind, and removing A
            // preserves the provider's setting on B.
            if config.0.contains_key(settings::AUTO_SWITCH_ACCOUNT) {
                let synced = next.config.get(settings::AUTO_SWITCH_ACCOUNT).cloned();
                for sibling in &mut instances {
                    if sibling.instance_id != next.instance_id
                        && account_select::same_provider(&next, sibling)
                    {
                        match &synced {
                            Some(val) => {
                                sibling
                                    .config
                                    .insert(settings::AUTO_SWITCH_ACCOUNT.to_owned(), val.clone());
                            }
                            None => {
                                sibling.config.remove(settings::AUTO_SWITCH_ACCOUNT);
                            }
                        }
                    }
                }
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
                row_stays && !changed,
                full_config,
                state.settings_version,
            )
        };
        let change = (before.map(|before| before.admit(&self.data_dir, &instances, &secrets)))
            .transpose()?;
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
        // Before the settings below reach a start.
        let note = change.and_then(fence_change::Change::take_over);
        {
            let mut state = self.locked();
            let changed = self.apply_settings(&mut state, version, instances, secrets);
            if !row_stays {
                restart_row(&mut state, &next.instance_id, &changed);
            }
            sync_driver_config(
                &self.data_dir,
                self.registry.get().map(Arc::as_ref),
                &next,
                &full_config,
            );
            if !next.enabled {
                state.probes.insert(
                    next.instance_id.clone(),
                    status_only(ServerProviderState::Disabled, "Turned off in settings."),
                );
                if next.driver == ACP_REGISTRY {
                    self.forget_registry_sign_in(&mut state, &next);
                }
            }
        }
        self.publish(host);
        for card in host
            .store()
            .cards()
            .into_iter()
            .filter(|card| card.engine.provider_instance_id.as_str() == next.instance_id)
        {
            host.publish_refreshed(&card.id);
        }
        Ok(note)
    }

    /// Atomically patches `enabled` and/or `codeMode` on an ALREADY-EXISTING provider instance
    /// under `self.writer`. Never recreates a deleted instance (`ProviderRefusal::NotFound`), and
    /// preserves the target host's latest `driver`, `acp_agent_id`, `display_name`, secrets, and
    /// unrelated config keys across concurrent person edits.
    pub fn patch_existing_instance(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        enabled: Option<bool>,
        code_mode: Option<goat2_contracts::ProviderCodeMode>,
    ) -> Result<(bool, goat2_contracts::ProviderCodeMode), ProviderRefusal> {
        if enabled.is_none() && code_mode.is_none() {
            return Err(ProviderRefusal::Invalid(
                "at least one of enabled or codeMode must be provided".into(),
            ));
        }
        let mut config_patch = goat2_contracts::ProviderConfigPatch::default();
        if let Some(mode) = code_mode {
            let val = match mode {
                goat2_contracts::ProviderCodeMode::Auto => "auto",
                goat2_contracts::ProviderCodeMode::Off => "off",
            };
            config_patch
                .0
                .insert(settings::CODE_MODE.to_owned(), Some(val.to_owned()));
        }
        let _writer = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.ensure_secrets_wal_clear()
            .map_err(ProviderRefusal::Internal)?;
        let (next, instances, secrets, full_config, version, effective_code_mode) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut instances = state.instances.clone();
            let Some(existing_idx) = instances.iter().position(|i| i.instance_id == instance_id)
            else {
                return Err(ProviderRefusal::NotFound(format!(
                    "No provider instance named '{instance_id}'."
                )));
            };
            let mut next = instances[existing_idx].clone();
            if let Some(next_enabled) = enabled {
                next.enabled = next_enabled;
                // The person set it: GOAT no longer decides this slot (#4258).
                next.auto_enabled = Some(false);
            }
            let existing_secrets = state.secrets.get(&next.instance_id);
            let current_full_config = merged_config(&next, existing_secrets);
            let full_config = if code_mode.is_some() {
                let updated = settings::apply_config(
                    &next.driver,
                    next.instance_id == next.driver,
                    &current_full_config,
                    &config_patch,
                )
                .map_err(ProviderRefusal::Invalid)?;
                let mut non_secret_config = BTreeMap::new();
                for (k, v) in &updated {
                    if !settings::is_secret_config_key(&next.driver, k) {
                        non_secret_config.insert(k.clone(), v.clone());
                    }
                }
                next.config = non_secret_config;
                updated
            } else {
                current_full_config
            };
            let effective_code_mode = settings::code_mode_of(&next.config);
            instances[existing_idx] = next.clone();
            (
                next,
                instances,
                state.secrets.clone(),
                full_config,
                state.settings_version,
                effective_code_mode,
            )
        };
        save(&self.path, &instances)
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        {
            let mut state = self.locked();
            let changed = self.apply_settings(&mut state, version, instances, secrets);
            restart_row(&mut state, &next.instance_id, &changed);
            sync_driver_config(
                &self.data_dir,
                self.registry.get().map(Arc::as_ref),
                &next,
                &full_config,
            );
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
                state.probes.insert(
                    next.instance_id.clone(),
                    status_only(ServerProviderState::Warning, CHECKING),
                );
            }
        }
        self.publish(host);
        for card in host
            .store()
            .cards()
            .into_iter()
            .filter(|card| card.engine.provider_instance_id.as_str() == next.instance_id)
        {
            host.publish_refreshed(&card.id);
        }
        Ok((next.enabled, effective_code_mode))
    }

    /// Names an existing account of driver, or clears its name, and changes nothing else of it. Whether GOAT
    /// still decides if the slot is on stays as it was. Written under the same lock as every other change of the
    /// instances file, so a concurrent edit of another account stays.
    pub fn set_display_name(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        instance_id: &str,
        display_name: Option<String>,
    ) -> Result<(), ProviderRefusal> {
        let _writer = self.writer.lock().expect("provider settings writer");
        self.ensure_secrets_wal_clear()
            .map_err(ProviderRefusal::Internal)?;
        let (instances, secrets, version) = {
            let state = self.state.lock().expect("providers");
            let mut instances = state.instances.clone();
            let Some(account) = instances
                .iter_mut()
                .find(|i| i.instance_id == instance_id && i.driver == driver)
            else {
                return Err(ProviderRefusal::NotFound(format!(
                    "No provider instance named '{instance_id}'."
                )));
            };
            if account.display_name == display_name {
                return Ok(());
            }
            account.display_name = display_name;
            (instances, state.secrets.clone(), state.settings_version)
        };
        save(&self.path, &instances)
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        {
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
        }
        self.publish(host);
        for card in host
            .store()
            .cards()
            .into_iter()
            .filter(|card| card.engine.provider_instance_id.as_str() == instance_id)
        {
            host.publish_refreshed(&card.id);
        }
        Ok(())
    }

    /// Import sanitized `ProviderInstance` entries into `<dataDir>/provider-instances.json` only
    /// when no `provider-instances.json` file exists yet on disk (never overwriting an existing
    /// file, never importing secrets or provider login homes).
    ///
    /// Returns `Ok(Some(imported_count))` if written and published, or `Ok(None)` if
    /// `provider-instances.json` already existed.
    pub fn import_if_absent(
        &self,
        host: &dyn ProvidersHost,
        imported: Vec<ProviderInstance>,
    ) -> Result<Option<u32>, ProviderRefusal> {
        let _writer = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if std::fs::symlink_metadata(&self.path).is_ok() {
            return Ok(None);
        }
        let imported_count = u32::try_from(imported.len()).unwrap_or(u32::MAX);
        let mut next_instances: Vec<ProviderInstance> = Vec::with_capacity(imported.len());
        for mut instance in imported {
            instance.own_data_home =
                cloud_accounts::needs_own_data_home(&instance, &next_instances);
            next_instances.push(instance);
        }
        // Keep a default instance for every built-in factory not explicitly listed in Dev.
        for driver in self.factories.keys() {
            if !next_instances.iter().any(|i| &i.instance_id == driver) {
                next_instances.push(ProviderInstance::default_slot(driver));
            }
        }
        let before = self.before_change();
        let (secrets, version) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (state.secrets.clone(), state.settings_version)
        };
        let change = (before.map(|before| before.admit(&self.data_dir, &next_instances, &secrets)))
            .transpose()?;
        let wrote = settings::save_private_if_absent(&self.path, &for_file(&next_instances))
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        if !wrote {
            return Ok(None);
        }
        if let Some(note) = change.and_then(fence_change::Change::take_over) {
            tracing::warn!(%note, "an imported account cannot be used as it is");
        }
        let refresh_targets = {
            let mut state = self.locked();
            let changed = self.apply_settings(&mut state, version, next_instances.clone(), secrets);
            for instance in &next_instances {
                restart_row(&mut state, &instance.instance_id, &changed);
                sync_driver_config(
                    &self.data_dir,
                    self.registry.get().map(Arc::as_ref),
                    instance,
                    &instance.config,
                );
                if !instance.enabled {
                    state.probes.insert(
                        instance.instance_id.clone(),
                        status_only(ServerProviderState::Disabled, "Turned off in settings."),
                    );
                    if instance.driver == ACP_REGISTRY {
                        self.forget_registry_sign_in(&mut state, instance);
                    }
                } else {
                    state.probes.insert(
                        instance.instance_id.clone(),
                        status_only(ServerProviderState::Warning, CHECKING),
                    );
                }
            }
            if self.initial_probe.load(std::sync::atomic::Ordering::SeqCst) {
                self.begin_refresh_locked(&mut state, None).ok()
            } else {
                None
            }
        };
        self.publish(host);
        if let Some(targets) = refresh_targets
            && !targets.is_empty()
        {
            let host_clone = host.clone_host();
            tokio::spawn(async move {
                host_clone
                    .providers()
                    .probe_targets(&*host_clone, targets, None, ProbeOptions::default())
                    .await;
            });
        }
        Ok(Some(imported_count))
    }

    /// Delete a user-added provider instance (extra account or ACP agent), its stored config and
    /// environment secrets, and its GOAT-owned per-instance credential/home files. Refuses
    /// deleting built-in default instances (where `driver != "acpRegistry"` and
    /// `instance_id == driver`).
    pub fn delete_instance(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<(), ProviderRefusal> {
        if !valid_instance_id(instance_id) {
            return Err(ProviderRefusal::Invalid(
                "instanceId must start with a letter and use only letters, digits, '_' or '-' (at most 64)".into(),
            ));
        }
        let _writer = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.ensure_secrets_wal_clear()
            .map_err(ProviderRefusal::Internal)?;
        let before = self.before_change();
        let (removed, instances, secrets, secrets_changed, version) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let change = (before.map(|before| before.admit(&self.data_dir, &instances, &secrets)))
            .transpose()?;
        // Save instances first so a failed write of `providers.json` never erases secrets for an
        // instance that is still listed on disk.
        save(&self.path, &instances)
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        if secrets_changed {
            settings::save_private(&self.secrets_path, &secrets).map_err(|e| {
                ProviderRefusal::Internal(format!("provider environment not saved: {e}"))
            })?;
        }
        if let Some(change) = change {
            // An account that is gone has nothing left to say.
            drop(change.take_over());
        }
        self.forget_account_settings(&removed.driver, instance_id);
        let home = self.homes.join(instance_id);
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.apply_settings(&mut state, version, instances, secrets);
            // Keep `state.gens` monotonically bumped (via `invalidate_probes`) so an in-flight
            // probe for the deleted instance cannot land as fresh if the same id is re-added.
            invalidate_probes(&mut state, instance_id);
            state.probes.remove(instance_id);
            state.health.set_kind(instance_id, None);
            state.auth.remove(instance_id);
            state.row_gens.remove(instance_id);
            self.auto_refresh.remove(instance_id);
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
            crate::engine::acp::remove_grok_config(&self.data_dir, instance_id);
            let grok_auth =
                goat2_engine_acp::agents::grok_auth::GrokAuth::with_data_dir(&self.data_dir);
            let _ = grok_auth.remove_key(instance_id);
            let _ = grok_auth.slots().clear_slot(
                goat2_engine_acp::agents::grok_slots::GrokAuthSlot::Unified,
                instance_id,
            );
            let _ = grok_auth.slots().clear_slot(
                goat2_engine_acp::agents::grok_slots::GrokAuthSlot::LegacySub,
                instance_id,
            );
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
}

/// The instances file, readable by this user only (it can hold paths).
impl Providers {
    /// The in-memory half of a settings write, after both files are saved. The writer read
    /// `version` under the same writer mutex it still holds, so no other write came between.
    /// Returns the instances that may be signed in as someone else afterwards.
    pub(super) fn apply_settings(
        &self,
        state: &mut State,
        version: u64,
        instances: Vec<ProviderInstance>,
        secrets: BTreeMap<String, BTreeMap<String, String>>,
    ) -> Vec<String> {
        debug_assert_eq!(
            state.settings_version, version,
            "a provider settings write ran without the writer mutex"
        );
        state.settings_version += 1;
        // A GOAT-decided slot a check switched while this write was saving keeps the check's
        // decision (the writer copied the list before it); a person's write already made the
        // slot theirs.
        let mut instances = instances;
        for next in instances.iter_mut().filter(|i| i.auto()) {
            if let Some(current) = state
                .instances
                .iter()
                .find(|c| c.instance_id == next.instance_id && c.auto())
            {
                next.enabled = current.enabled;
            }
        }
        let sign_in_may_change: Vec<String> = instances
            .iter()
            .filter(|next| sign_in_may_differ(state, next, &secrets))
            .map(|next| next.instance_id.clone())
            .collect();
        for id in &sign_in_may_change {
            account_select::kind_may_change(state, id);
        }
        let relaunch = self.changed_codex_launches(state, &instances, &secrets);
        state.instances = instances;
        state.secrets = secrets;
        // Under the state lock: a start that reads the new settings also reads the new generation.
        for id in relaunch {
            goat2_engine_codex::engine::launch_settings_changed(&id);
        }
        sign_in_may_change
    }
}

impl Providers {
    /// The Codex accounts that would start with another program, arguments, environment or home than
    /// now, or are gone: their running sessions are stale.
    fn changed_codex_launches(
        &self,
        state: &State,
        next: &[ProviderInstance],
        next_secrets: &BTreeMap<String, BTreeMap<String, String>>,
    ) -> Vec<String> {
        let starts = |instance: &ProviderInstance, secrets: &BTreeMap<String, BTreeMap<_, _>>| {
            launch::planned_target(&self.homes, instance, secrets.get(&instance.instance_id))
                .map(|target| (target.launch, target.home, target.shared_home))
        };
        state
            .instances
            .iter()
            .filter(|now| now.driver == "codex")
            .filter(|now| {
                next.iter()
                    .find(|i| i.instance_id == now.instance_id)
                    .is_none_or(|next| starts(now, &state.secrets) != starts(next, next_secrets))
            })
            .map(|now| now.instance_id.clone())
            .collect()
    }
}

/// Whether next and its secrets can be signed in as someone else than the instance is now.
fn sign_in_may_differ(
    state: &State,
    next: &ProviderInstance,
    secrets: &BTreeMap<String, BTreeMap<String, String>>,
) -> bool {
    let id = &next.instance_id;
    let Some(now) = state.instances.iter().find(|i| i.instance_id == *id) else {
        return true;
    };
    let config = |i: &ProviderInstance| -> BTreeMap<String, String> {
        let mut config = i.config.clone();
        config.retain(|key, _| settings::may_change_sign_in(key));
        config
    };
    config(now) != config(next)
        || now.environment != next.environment
        || state.secrets.get(id) != secrets.get(id)
}

/// Whether a write changes nothing but metadata settings (`autoCompactWindow` or
/// `autoSwitchAccount`) that no CLI probe reads, so the existing probe row stays intact.
fn only_auto_compact_window_differs(now: &ProviderInstance, next: &ProviderInstance) -> bool {
    let without_meta = |instance: &ProviderInstance| {
        let mut instance = instance.clone();
        instance.config.remove(settings::AUTO_COMPACT_WINDOW);
        instance.config.remove(settings::AUTO_SWITCH_ACCOUNT);
        instance.auto_enabled = None;
        instance
    };
    let meta_changed = now.config.get(settings::AUTO_COMPACT_WINDOW)
        != next.config.get(settings::AUTO_COMPACT_WINDOW)
        || now.config.get(settings::AUTO_SWITCH_ACCOUNT)
            != next.config.get(settings::AUTO_SWITCH_ACCOUNT);
    meta_changed && without_meta(now) == without_meta(next)
}

/// The instance's row starts over after a settings write, and its account too when that may be another one now.
fn restart_row(state: &mut State, instance_id: &str, sign_in_may_change: &[String]) {
    if sign_in_may_change.iter().any(|id| id == instance_id) {
        invalidate_probes(state, instance_id);
    } else {
        refresh::invalidate_row(state, instance_id);
    }
}

pub(super) fn sync_driver_config(
    data_dir: &Path,
    registry: Option<&dyn RegistryAgents>,
    instance: &ProviderInstance,
    config: &BTreeMap<String, String>,
) {
    if instance.driver == ACP_REGISTRY
        && let Some(registry) = registry
    {
        registry.sync_instance(instance);
    }
    if instance.driver == crate::engine::acp::ANTIGRAVITY {
        crate::engine::acp::update_antigravity_auth(data_dir, &instance.instance_id, config);
    } else if instance.driver == crate::engine::acp::GROK {
        crate::engine::acp::update_grok_config(data_dir, &instance.instance_id, config);
    }
}

pub(super) fn save(path: &Path, instances: &[ProviderInstance]) -> std::io::Result<()> {
    settings::save_private(path, &for_file(instances))
}

pub(crate) fn secret_config_storage_key(key: &str) -> String {
    format!("{}{key}", settings::SECRET_CONFIG_PREFIX)
}

pub(super) fn is_secret_config_storage_key(name: &str) -> bool {
    name.starts_with(settings::SECRET_CONFIG_PREFIX)
}

pub(super) fn partition_instance_secrets(
    values: &BTreeMap<String, String>,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut config_secrets = BTreeMap::new();
    let mut env_secrets = BTreeMap::new();
    for (k, v) in values {
        if is_secret_config_storage_key(k) {
            config_secrets.insert(k.clone(), v.clone());
        } else {
            env_secrets.insert(k.clone(), v.clone());
        }
    }
    (config_secrets, env_secrets)
}

pub(super) fn merged_config(
    instance: &ProviderInstance,
    secrets: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut full = instance.config.clone();
    if let Some(values) = secrets {
        for key in &instance.secret_config {
            if let Some(val) = values.get(&secret_config_storage_key(key)) {
                full.insert(key.clone(), val.clone());
            }
        }
    }
    full
}

/// v1 `ProviderInstanceId` (providerInstance.ts slug): a letter, then letters, digits, `_` or
/// `-`, at most 64 characters. No dot, slash or NUL can reach the home path.
pub fn valid_instance_id(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Create `root` and `home` (its direct child) as private folders, or check existing ones:
/// each must be a real folder, never a symlink or Windows junction (which could point the home
/// outside `root`), and ends up owner-only (0700 on Unix; owner-only DACL on Windows). Errors name
/// no path.
pub(super) fn prepare_home(root: &Path, home: &Path) -> std::io::Result<()> {
    for dir in [root, home] {
        plain_dir_or_absent(dir)?;
        #[cfg(windows)]
        {
            if dir.parent().is_some_and(|parent| !parent.exists()) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "provider home parent directory does not exist",
                ));
            }
            goat2_engine_api::private_fs::create_private_dir_all(dir)?;
        }
        #[cfg(not(windows))]
        {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        // Checked again after creating: nothing may have swapped in a link meanwhile.
        plain_dir_or_absent(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

pub(super) fn plain_dir_or_absent(dir: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta)
            if goat2_engine_api::private_fs::is_link_or_reparse_point(&meta) || !meta.is_dir() =>
        {
            Err(std::io::Error::other(
                "a provider home folder is a link or not a folder",
            ))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(all(test, unix))]
#[path = "instances_tests.rs"]
mod tests;
