//! Provider sign-in and install: starting, answering, cancelling and signing out of a driver's
//! sign-in, running its install recipe, and recording the states the drivers report.

use super::fence_install::FencedInstall;
use super::instances::refuse_taken;
use super::*;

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
    pub(super) fn ensure_secrets_wal_clear(&self) -> Result<(), String> {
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

    /// The gate that serializes the instance's credential changes: sign-in start, answer, pasted
    /// address and sign-out.
    pub(super) fn auth_gate(&self, instance_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(
            self.auth_gates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(instance_id.to_owned())
                .or_default(),
        )
    }

    /// Whether `instance_id` is currently inside an auth-transition admission barrier or awaiting
    /// completion of a pending session recycle after a stop timeout.
    pub fn is_auth_transition_active(&self, instance_id: &str) -> bool {
        let state = self.state.lock().expect("providers");
        state.auth_barriers.get(instance_id).copied().unwrap_or(0) > 0
            || state.pending_session_recycle.contains(instance_id)
    }

    /// Acquire an admission barrier and stop all active and idle sessions bound to `instance_id`.
    /// Fails closed (releasing the barrier) if any session fails to stop before the deadline.
    pub async fn acquire_auth_barrier(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<(), ProviderRefusal> {
        {
            let mut state = self.state.lock().expect("providers");
            *state
                .auth_barriers
                .entry(instance_id.to_owned())
                .or_insert(0) += 1;
        }
        let report = host
            .auth_transition_sessions(instance_id, crate::AuthStopMode::Hold)
            .await;
        if report.timed_out > 0 {
            self.release_auth_barrier(host, instance_id).await;
            return Err(ProviderRefusal::Internal(
                "Timed out stopping active sessions for this provider before changing credentials. Try again."
                    .into(),
            ));
        }
        Ok(())
    }

    /// Release one auth-transition barrier on `instance_id` and wake queued work once no barriers
    /// or pending session recycles remain.
    pub async fn release_auth_barrier(&self, host: &dyn ProvidersHost, instance_id: &str) {
        let release_now = {
            let mut state = self.state.lock().expect("providers");
            let count_zero = match state.auth_barriers.get_mut(instance_id) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                Some(_) => {
                    state.auth_barriers.remove(instance_id);
                    true
                }
                None => false,
            };
            count_zero && !state.pending_session_recycle.contains(instance_id)
        };
        if release_now {
            let _ = host
                .auth_transition_sessions(instance_id, crate::AuthStopMode::Release)
                .await;
        }
    }

    /// Apply a provider instance update, wrapping Antigravity auth/storage changes in an
    /// auth-transition barrier so active sessions are stopped before config mutates. The answer is the one of
    /// [Self::set_instance].
    pub async fn set_instance_with_auth_barrier(
        &self,
        host: &dyn ProvidersHost,
        instance: ProviderInstance,
        config: &goat2_contracts::ProviderConfigPatch,
        environment: &[goat2_contracts::ProviderEnvironmentPatch],
        create_only: bool,
    ) -> Result<Option<String>, ProviderRefusal> {
        let id = instance.instance_id.clone();
        // Before the barrier: it would stop the sessions of the account that has this id.
        if create_only {
            refuse_taken(&self.locked().instances, &id)?;
        }
        let needs_barrier =
            crate::providers::settings::is_antigravity_auth_patch(&instance.driver, config);
        if needs_barrier {
            self.acquire_auth_barrier(host, &id).await?;
        }
        let result = self.write_instance(host, instance, config, environment, create_only);
        if needs_barrier {
            self.release_auth_barrier(host, &id).await;
        }
        result
    }

    /// Hold admission, stop all active/idle sessions on `instance_id`, then release the barrier
    /// and wake eligible queued work. If any actor times out, retains `pending_session_recycle`
    /// (keeping admission blocked) and performs one bounded retry before leaving the pending flag
    /// for the next probe to retry.
    pub(super) async fn recycle_with_auth_barrier(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) {
        self.state
            .lock()
            .expect("providers")
            .pending_session_recycle
            .insert(instance_id.to_owned());
        for attempt in 0..2 {
            match self.acquire_auth_barrier(host, instance_id).await {
                Ok(()) => {
                    self.state
                        .lock()
                        .expect("providers")
                        .pending_session_recycle
                        .remove(instance_id);
                    self.release_auth_barrier(host, instance_id).await;
                    return;
                }
                Err(err) => {
                    tracing::warn!(
                        instance = instance_id,
                        attempt = attempt + 1,
                        ?err,
                        "recycling sessions after external account change failed to stop all sessions before deadline; keeping admission blocked until retry succeeds"
                    );
                }
            }
        }
    }

    /// Returns `Ok(true)` if this caller newly acquired the barrier for `(instance_id, flow_id)`,
    /// or `Ok(false)` if an earlier response on the same flow already owns the barrier.
    pub(super) async fn acquire_flow_auth_barrier(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: &str,
    ) -> Result<bool, ProviderRefusal> {
        let _gate = self.auth_barrier_gate.lock().await;
        let key = (instance_id.to_owned(), flow_id.to_owned());
        if self
            .state
            .lock()
            .expect("providers")
            .auth_flow_barriers
            .contains(&key)
        {
            return Ok(false);
        }
        self.acquire_auth_barrier(host, instance_id).await?;
        self.state
            .lock()
            .expect("providers")
            .auth_flow_barriers
            .insert(key);
        Ok(true)
    }

    pub(super) async fn release_flow_auth_barrier(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: Option<&str>,
    ) -> bool {
        let Some(flow_id) = flow_id else {
            return false;
        };
        let _gate = self.auth_barrier_gate.lock().await;
        let key = (instance_id.to_owned(), flow_id.to_owned());
        let held = self
            .state
            .lock()
            .expect("providers")
            .auth_flow_barriers
            .remove(&key);
        if held {
            self.release_auth_barrier(host, instance_id).await;
        }
        held
    }

    /// `provider_auth_start`: a running flow of the instance is returned as is (v1).
    /// Returns `(state, created)` where `created == true` only when this call launched a new flow
    /// (never when returning an already-running flow). Starts of one instance run one at a time,
    /// so this holds for concurrent callers too.
    pub async fn auth_start(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        method_id: Option<String>,
    ) -> Result<(ProviderAuthState, bool), ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        // v1 auth.ts:238-239 (the registry driver).
        if instance.driver == ACP_REGISTRY && !instance.enabled {
            return Err(ProviderRefusal::Invalid(
                "Enable this provider before signing in.".into(),
            ));
        }
        // A finished sign-in still being checked holds the gate while it signs a refused entry out.
        if let Some(checked) = self.checked_flow(instance_id) {
            return Ok((checked, false));
        }
        let _change = self.auth_gate(instance_id).lock_owned().await;
        let running = self
            .state
            .lock()
            .expect("providers")
            .auth
            .get(instance_id)
            .filter(|a| auth_running(&a.phase))
            .cloned();
        if let Some(running) = running {
            return Ok((running, false));
        }
        self.clear_old_check(instance_id).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let mut state = clean_auth(
            instance_id,
            bounded(factory.auth_start(&target, method_id, tx)).await?,
        );
        let recorded = self.settle_sign_in(host, instance_id, state.clone(), |_| true)?;
        if let Some(checking) = recorded.checking {
            state = checking;
        } else if state.phase == ProviderAuthPhase::Succeeded {
            if recycles_sessions_on_auth_change(&instance.driver) {
                self.recycle_with_auth_barrier(host, instance_id).await;
            }
            invalidate_probes(&mut self.state.lock().expect("providers"), instance_id);
            self.reprobe_after_sign_in(host, instance_id);
        }
        let watching = host.clone_host();
        let id = instance_id.to_owned();
        let driver = instance.driver.clone();
        let flow = state.flow_id.clone();
        let task = tokio::spawn(async move { watch_auth(watching, id, driver, flow, rx).await });
        host.track(&task);
        Ok((state, true))
    }

    pub async fn auth_cancel(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        if let Some(state) = self.cancel_check(host, instance_id, flow_id) {
            return Ok(state);
        }
        let gate = self.auth_gate(instance_id);
        let _guard = gate.lock().await;
        // The sign-in may have finished while this waited.
        if let Some(state) = self.cancel_check(host, instance_id, flow_id) {
            return Ok(state);
        }
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let result = bounded(factory.auth_cancel(&target, flow_id)).await;
        if recycles_sessions_on_auth_change(&instance.driver) {
            let _ = self
                .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                .await;
        }
        let state = clean_auth(instance_id, result?);
        // Cancelling an older or already-terminal flow never hides the one that runs now or
        // overwrites a flow that already succeeded/failed.
        self.record_auth_if(host, instance_id, state.clone(), |current| {
            current
                .is_none_or(|c| c.flow_id.as_deref() == Some(flow_id) && !auth_terminal(&c.phase))
        })?;
        Ok(state)
    }

    /// `provider_auth_respond`: answer what the instance's running flow waits for. The
    /// response (an API key, terminal input) goes straight to the driver and is dropped: never
    /// logged or stored. An answer for an older flow never replaces the running one's state.
    pub async fn auth_respond(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        self.refuse_answer_during_check(instance_id, flow_id)?;
        // No sign-out, start or other answer of the instance runs meanwhile.
        let _change = self.auth_gate(instance_id).lock_owned().await;
        self.refuse_answer_during_check(instance_id, flow_id)?;
        // Only the instance's running flow takes an answer, so a secret is not sent for a flow
        // that ended, was replaced, or did not survive a restart. The check and the driver call
        // are not one step (a flow can end in between), so a driver still refuses flows it does
        // not hold.
        let current = self
            .state
            .lock()
            .expect("providers")
            .auth
            .get(instance_id)
            .cloned();
        if !current
            .as_ref()
            .is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        {
            return Err(ProviderRefusal::NotFound(format!(
                "No running sign-in flow {flow_id} for provider instance {instance_id}."
            )));
        }
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        // Hold admission and stop active/idle Antigravity sessions before exchanging the new OAuth
        // code so no live `agy acp` process can keep hitting the previous account's quota, race a
        // token refresh over the new credentials, or admit a turn mid-exchange.
        let recycles = recycles_sessions_on_auth_change(&instance.driver);
        let acquired_here = if recycles {
            self.acquire_flow_auth_barrier(host, instance_id, flow_id)
                .await?
        } else {
            false
        };
        let state =
            match bounded(factory.auth_respond(&target, flow_id, interaction_id, response)).await {
                Ok(state) => clean_auth(instance_id, state),
                Err(err) => {
                    // Only release if THIS call acquired the barrier (never tear down an in-flight
                    // exchange's barrier because a concurrent duplicate response was rejected).
                    if acquired_here {
                        let _ = self
                            .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                            .await;
                    }
                    return Err(err);
                }
            };
        // An answer for another flow is refused, never stored: storing it would orphan the
        // running flow (its watcher keeps only updates for its own flow id).
        if state.flow_id.as_deref() != Some(flow_id) {
            if acquired_here {
                let _ = self
                    .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                    .await;
            }
            return Err(ProviderRefusal::Internal(
                "the driver answered for another sign-in flow".into(),
            ));
        }
        // Stored only while that flow still runs: a terminal update recorded meanwhile wins.
        let recorded = self.settle_sign_in(host, instance_id, state.clone(), |current| {
            current.is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        })?;
        // A check owns the flow's barrier and its re-probe from here.
        if let Some(checking) = recorded.checking {
            return Ok(checking);
        }
        let stored = recorded.stored;
        // Release the barrier immediately if the flow ended here or was already terminal; while it
        // remains `Verifying`, `watch_auth` (or `auth_cancel`) releases it on terminal completion.
        if recycles && (auth_terminal(&state.phase) || (!stored && acquired_here)) {
            let _ = self
                .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                .await;
        }
        // Signed in at once (e.g. a key checked on submit): the provider row is checked again,
        // as watch_auth does for a success that arrives later.
        if stored && state.phase == ProviderAuthPhase::Succeeded {
            invalidate_probes(&mut self.state.lock().expect("providers"), instance_id);
            self.reprobe_after_sign_in(host, instance_id);
        }
        Ok(if stored {
            state
        } else {
            self.end_shown(instance_id, state)
        })
    }

    /// Re-probe one instance in a task after a sign-in succeeded (a command must not wait on
    /// a probe).
    pub(super) fn reprobe_after_sign_in(&self, host: &dyn ProvidersHost, instance_id: &str) {
        let probing = host.clone_host();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing
                .providers()
                .refresh_with_options(
                    &*probing,
                    Some(&id),
                    ProbeOptions::default().with_refresh_models(true),
                )
                .await;
        });
        host.track(&task);
    }

    pub fn can_logout_instance(&self, instance_id: &str) -> bool {
        if self.lookup(instance_id).is_err() {
            return false;
        }
        // Only a probe that says the provider cannot sign out spares the live sessions: when it
        // does not say (not probed yet, or the driver does not report it), or when GOAT itself
        // owns `sign_in_environment` credentials on this instance, they are stopped.
        let state = self.state.lock().expect("providers");
        if state
            .instances
            .iter()
            .any(|i| i.instance_id == instance_id && !i.sign_in_environment.is_empty())
        {
            return true;
        }
        state
            .probes
            .get(instance_id)
            .and_then(|p| p.auth.can_logout)
            != Some(false)
    }

    /// `provider_auth_logout`. The sign-out runs in a task of its own that finishes even when the
    /// caller goes away, so the Antigravity barrier it holds is always released; it holds the
    /// instance's auth gate until it ends, so no sign-in saves credentials it could still remove.
    pub async fn auth_logout(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let owned = host.clone_host();
        let id = instance_id.to_owned();
        let (answer, answered) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = answer.send(owned.providers().run_logout(&*owned, &id).await);
        });
        host.track(&task);
        answered.await.unwrap_or_else(|_| {
            Err(ProviderRefusal::Internal(
                "The sign-out stopped before it answered.".into(),
            ))
        })
    }

    async fn run_logout(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let _change = self.auth_gate(instance_id).lock_owned().await;
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        // Antigravity: admission is held and its sessions stopped while the agent signs out, so
        // no session starts on the credentials being removed (as for a sign-in's code exchange).
        let barrier = recycles_sessions_on_auth_change(&instance.driver);
        let state = self
            .sign_out_held(host, &instance, &*factory, &target, barrier)
            .await?;
        self.record_auth(host, instance_id, state.clone())?;
        Ok(state)
    }

    /// Sign the instance out with its auth gate held by the caller: with barrier its sessions stop first and none
    /// starts until the driver answered. The row and limits start over, and once the driver says it signed out the
    /// values its sign-in saved go and a default moves on. An answer can say that the sign-out failed (Codex), so its
    /// phase counts as well as the Result. Records no sign-in state.
    pub(super) async fn sign_out_held(
        &self,
        host: &dyn ProvidersHost,
        instance: &ProviderInstance,
        factory: &dyn EngineFactory,
        target: &ProviderTarget,
        barrier: bool,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let instance_id = instance.instance_id.as_str();
        if barrier {
            self.acquire_auth_barrier(host, instance_id).await?;
        }
        // The signed-out account's rate limits are not this instance's any more (lane E read
        // of 9514279a23d, P2); dropped also if the agent's own sign-out fails.
        invalidate_probes(&mut self.state.lock().expect("providers"), instance_id);
        self.publish(host);
        // A driver that panics must not leave the barrier held.
        let answer = std::panic::AssertUnwindSafe(bounded(factory.auth_logout(target)));
        let mut result = futures_util::FutureExt::catch_unwind(answer)
            .await
            .unwrap_or_else(|_| {
                Err(ProviderRefusal::Internal(
                    "The sign-out stopped before it answered.".into(),
                ))
            })
            .map(|state| clean_auth(instance_id, state));
        if signed_out(&result)
            && let Err(why) = self.forget_sign_in_environment(host, instance_id)
        {
            result = Err(ProviderRefusal::Internal(why));
        }
        if barrier {
            self.release_auth_barrier(host, instance_id).await;
        }
        // Re-probed in a task, also when the agent's own sign-out failed (the driver may have
        // forgotten the sign-in anyway): this answers a command and must not wait on a probe.
        let probing = host.clone_host();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing
                .providers()
                .refresh_with_options(
                    &*probing,
                    Some(&id),
                    ProbeOptions::default().with_refresh_models(true),
                )
                .await;
        });
        host.track(&task);
        if signed_out(&result) {
            sign_in_check::forget_last_sign_in(&mut self.locked(), instance_id);
            self.promote_next_open_default_after_logout(&instance.driver, instance_id);
        }
        result
    }

    /// Lets no provider install or removal start again and answers true, unless one runs now or `others`
    /// (the updater's own installs) refuses: then nothing changes (#7237).
    pub fn close_installs(&self, others: impl FnOnce() -> bool) -> bool {
        let Ok(mut closed) = self.installs_closed.try_lock() else {
            return false;
        };
        let installing = (self.state.lock().unwrap_or_else(|p| p.into_inner()))
            .installs
            .values()
            .any(|s| install_running(&s.phase));
        let removing = !(self.removing.lock().unwrap_or_else(|p| p.into_inner())).is_empty();
        if installing || removing || !others() {
            return false;
        }
        *closed = true;
        true
    }

    /// Held while an install or a removal starts. Refused once the host is stopping for its own update.
    pub(super) async fn admit_install(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, bool>, ProviderRefusal> {
        let closed = self.installs_closed.lock().await;
        if *closed {
            return Err(ProviderRefusal::NotAvailable(
                "GOAT is stopping for its own update. Try again when it is back.".into(),
            ));
        }
        Ok(closed)
    }

    /// `provider_install_start` (per driver): a running install of the driver is returned.
    pub async fn install_start(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        // Admitted one at a time with a removal of the same driver's CLI (providers/lifecycle.rs).
        let gate = self.lifecycle_gate(&instance.driver);
        let _admission = gate.lock().await;
        if self.is_removing(&instance.driver) {
            return Err(ProviderRefusal::Invalid(format!(
                "The {} CLI is being removed. Install it again when that ends.",
                instance.driver
            )));
        }
        let running = self
            .state
            .lock()
            .expect("providers")
            .installs
            .get(&instance.driver)
            .filter(|s| install_running(&s.phase))
            .cloned();
        if let Some(running) = running {
            return Ok(running);
        }
        // Taken only when an installer starts: the check before it may last a while.
        let _open;
        let (tx, rx) = mpsc::unbounded_channel();
        let fenced;
        let state = match self.install_recipe(&instance, factory.as_ref()) {
            Some(recipe) => {
                // A repair goes into the npm install the check found, when it is provably one.
                let last = self.last_probe(instance_id);
                let missing = last.as_ref().and_then(install_known) == Some(false);
                let seems_here = missing && install_recipes::is_on_host_path(recipe);
                if (self.is_installed_after_all(host, instance_id, seems_here)).await {
                    let state = Self::already_installed(recipe);
                    self.record_install(host, &instance.driver, state.clone())?;
                    return Ok(state);
                }
                // The check just made may have found a copy that does not start.
                let last = self.last_probe(instance_id);
                let known = last.filter(|p| install_known(p) == Some(true));
                let found = known.as_ref().and_then(|p| p.binary_path.clone());
                // A self-updating CLI's installer would end at once over an installed copy and
                // change nothing: say so instead of reporting a reinstall that never happened.
                if let Some(why) = install_recipes::reinstall_refusal(recipe, known.is_some()) {
                    return Err(ProviderRefusal::Invalid(why));
                }
                let prefix = install_recipes::repair_prefix(recipe, found.as_deref());
                let other = (found.as_deref().zip(install_recipes::npm_package(recipe)))
                    .filter(|_| prefix.is_none())
                    .and_then(|(at, npm)| install_recipes::manager_command(Path::new(at), npm));
                if let Some(command) = other {
                    return Err(ProviderRefusal::Invalid(format!(
                        "{} was not installed with npm here, so GOAT does not change it. Run this in a terminal: {command}",
                        recipe.display_name
                    )));
                }
                _open = self.admit_install().await?;
                fenced = FencedInstall::begin(recipe.display_name, Some(recipe), prefix.as_deref())
                    .await?;
                install_recipes::start_for_host(&self.recipe_installs, recipe, prefix, tx)
                    .map_err(ProviderRefusal::Internal)?
            }
            None => {
                _open = self.admit_install().await?;
                fenced = FencedInstall::begin(&instance.driver, None, None).await?;
                bounded(factory.install_start(None, tx)).await?
            }
        };
        let (state, rx) = match &fenced {
            Some(fenced) => (FencedInstall::warn(state), fenced.until_done(rx)),
            None => (state, rx),
        };
        self.record_install(host, &instance.driver, state.clone())?;
        let watching = host.clone_host();
        let driver = instance.driver.clone();
        let operation = state.operation_id.clone();
        let task =
            tokio::spawn(
                async move { watch_install(watching, driver, operation, rx, fenced).await },
            );
        host.track(&task);
        Ok(state)
    }

    pub async fn install_cancel(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        operation_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        if self.recipe_installs.cancel(operation_id) {
            // The install's own task reports Cancelled once its process group is gone.
            let current = self
                .state
                .lock()
                .expect("providers")
                .installs
                .get(&instance.driver)
                .cloned();
            if let Some(current) =
                current.filter(|c| c.operation_id.as_deref() == Some(operation_id))
            {
                return Ok(current);
            }
        }
        // A cancel after the end (a late click, a Pen 2 retry) answers how it ended.
        if let Some(done) = self
            .recipe_installs
            .finished(operation_id)
            .filter(|done| done.driver == instance.driver)
        {
            return Ok(done);
        }
        let state = bounded(factory.install_cancel(operation_id)).await?;
        // Cancelling an older operation never replaces the running one's state.
        self.record_install_if(host, &instance.driver, state.clone(), |current| {
            current.is_none_or(|i| i.operation_id.as_deref() == Some(operation_id))
        })?;
        Ok(state)
    }

    #[allow(clippy::type_complexity)] // reason: one (instance, factory) pair, read only by its callers here
    pub(super) fn lookup(
        &self,
        instance_id: &str,
    ) -> Result<(ProviderInstance, Arc<dyn EngineFactory>), ProviderRefusal> {
        let state = self.state.lock().expect("providers");
        state
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id && valid_instance_id(&i.instance_id))
            .and_then(|i| Some((i.clone(), self.factory_of(i)?)))
            .ok_or_else(|| {
                ProviderRefusal::NotFound(format!("No provider instance {instance_id}."))
            })
    }

    /// Store a sign-in state the driver answered for this instance; one for another instance is
    /// refused, never fixed up.
    #[doc(hidden)]
    pub fn record_auth(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        state: ProviderAuthState,
    ) -> Result<(), ProviderRefusal> {
        self.record_auth_if(host, instance_id, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_auth] when `keep` accepts the current state, checked and stored under one
    /// lock. Returns whether it was stored. A sign-in URL that is not a valid http(s) URL is
    /// dropped from the state (the phase stays): it would not serialize and would stop the list.
    pub(super) fn record_auth_if(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        mut state: ProviderAuthState,
        keep: impl FnOnce(Option<&ProviderAuthState>) -> bool,
    ) -> Result<bool, ProviderRefusal> {
        if state.instance_id.as_str() != instance_id {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another provider instance".into(),
            ));
        }
        state = clean_auth(instance_id, state);
        {
            let mut s = self.state.lock().expect("providers");
            if !keep(s.auth.get(instance_id)) {
                return Ok(false);
            }
            store_auth(&mut s, instance_id, state);
        }
        self.publish(host);
        Ok(true)
    }

    pub(super) fn record_install(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        state: ProviderInstallState,
    ) -> Result<(), ProviderRefusal> {
        self.record_install_if(host, driver, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_install] when `keep` accepts the current state, under one lock.
    pub(super) fn record_install_if(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        state: ProviderInstallState,
        keep: impl FnOnce(Option<&ProviderInstallState>) -> bool,
    ) -> Result<bool, ProviderRefusal> {
        if state.driver != driver {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another provider kind".into(),
            ));
        }
        {
            let mut s = self.state.lock().expect("providers");
            if !keep(s.installs.get(driver)) {
                return Ok(false);
            }
            s.installs.insert(driver.to_owned(), state);
        }
        self.publish(host);
        Ok(true)
    }
}

/// Whether a sign-out worked: the driver can answer Ok with a failed state.
pub(super) fn signed_out(answer: &Result<ProviderAuthState, ProviderRefusal>) -> bool {
    answer
        .as_ref()
        .is_ok_and(|state| state.phase != ProviderAuthPhase::Failed)
}

/// Puts a driver's sign-in state in place. A finished sign-in makes the old probe (signed out, or
/// another account) and its limits stale in the same step: the list that carries the success shows
/// the row as checking, never "signed out", for as long as the re-probe runs. For drivers that hold
/// credentials in long-lived sessions (Antigravity), also fence session admission before
/// publishing Succeeded whenever no flow barrier is already held, so no follow-up turn can sneak
/// onto an old account's live process before recycle runs.
pub(super) fn store_auth(s: &mut State, instance_id: &str, state: ProviderAuthState) {
    if state.phase == ProviderAuthPhase::Succeeded {
        let recycles = s
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id)
            .is_some_and(|i| recycles_sessions_on_auth_change(&i.driver));
        let has_flow_barrier = state.flow_id.as_deref().is_some_and(|flow_id| {
            s.auth_flow_barriers
                .contains(&(instance_id.to_owned(), flow_id.to_owned()))
        });
        if recycles && !has_flow_barrier {
            s.pending_session_recycle.insert(instance_id.to_owned());
        }
        invalidate_probes(s, instance_id);
        account_select::kind_may_change(s, instance_id);
    }
    let was_open = s
        .auth
        .get(instance_id)
        .is_some_and(|flow| auth_running(&flow.phase));
    if was_open || state.phase == ProviderAuthPhase::Succeeded || auth_running(&state.phase) {
        sign_in_check::sign_in_moved(s, instance_id);
    }
    s.auth.insert(instance_id.to_owned(), state);
}

/// Later phases of one sign-in flow; an update of an older flow or another instance is dropped.
pub(super) async fn watch_auth(
    host: Arc<dyn ProvidersHost>,
    instance_id: String,
    driver: String,
    flow_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderAuthState>,
) {
    let recycles = recycles_sessions_on_auth_change(&driver);
    while let Some(state) = rx.recv().await {
        let providers = host.providers();
        if state.instance_id.as_str() != instance_id {
            tracing::warn!(instance = %instance_id, "sign-in update for another instance dropped");
            continue;
        }
        let terminal = auth_terminal(&state.phase);
        let succeeded = state.phase == ProviderAuthPhase::Succeeded;
        // Stored only while this is still the instance's current non-terminal flow (one lock).
        // Once the flow has a terminal state (e.g. Cancelled from auth_cancel or Succeeded from
        // auth_respond), neither a running phase nor a duplicate terminal phase is stored again.
        let mut current_flow = false;
        let recorded = providers.settle_sign_in(&*host, &instance_id, state, |c| {
            current_flow = c.is_some_and(|a| a.flow_id == flow_id);
            current_flow && c.is_some_and(|a| !auth_terminal(&a.phase))
        });
        // A check ends the flow, its barrier and the row itself.
        if matches!(&recorded, Ok(recorded) if recorded.checking.is_some()) {
            continue;
        }
        let stored = recorded.is_ok_and(|recorded| recorded.stored);
        // Every end of a flow checks the instance again: a success to show the sign-in, any
        // other end because the flow may have stopped a probe that waited for consent, whose
        // row would otherwise stay on "Checking" (final review of c36434a8a6, finding 3).
        if stored && succeeded {
            if recycles {
                let held = providers
                    .release_flow_auth_barrier(&*host, &instance_id, flow_id.as_deref())
                    .await;
                if !held {
                    providers
                        .recycle_with_auth_barrier(&*host, &instance_id)
                        .await;
                }
            }
            invalidate_probes(
                &mut providers.state.lock().expect("providers"),
                &instance_id,
            );
        } else if stored && terminal && recycles {
            let _ = providers
                .release_flow_auth_barrier(&*host, &instance_id, flow_id.as_deref())
                .await;
        }
        // The check runs even when auth_cancel or auth_respond recorded the end first and this
        // terminal update is not stored again: otherwise a probe the flow stopped stays on
        // "Checking" whenever the caller's record wins the race with the driver's update.
        if terminal && (stored || current_flow) {
            let _ = providers
                .refresh_with_options(
                    &*host,
                    Some(&instance_id),
                    ProbeOptions::default().with_refresh_models(true),
                )
                .await;
        }
    }
    if recycles {
        // The driver closes the flow at its success: a check that still runs keeps the barrier.
        host.providers()
            .check_over(&instance_id, flow_id.as_deref())
            .await;
        let _ = host
            .providers()
            .release_flow_auth_barrier(&*host, &instance_id, flow_id.as_deref())
            .await;
    }
}

/// Later phases of one install; an update of an older operation is dropped.
pub(super) async fn watch_install(
    host: Arc<dyn ProvidersHost>,
    driver: String,
    operation_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderInstallState>,
    mut fenced: Option<FencedInstall>,
) {
    while let Some(mut state) = rx.recv().await {
        let providers = host.providers();
        let succeeded = state.phase == ProviderInstallPhase::Succeeded;
        // Before the check below starts the program.
        if install_terminal(&state.phase)
            && let Some(fenced) = fenced.take()
            && let Some(note) = fenced.finish(&state).await
        {
            state.message = Some(note);
        }
        let finished = succeeded.then(|| state.clone());
        // Same rule as sign-in: a terminal install state is never replaced by a running phase
        // queued before it.
        let running = install_running(&state.phase);
        let stored = match providers.record_install_if(&*host, &driver, state, |c| {
            c.is_some_and(|i| {
                i.operation_id == operation_id && !(running && install_terminal(&i.phase))
            })
        }) {
            Ok(stored) => stored,
            Err(_) => {
                tracing::warn!(%driver, "install update for another provider kind dropped");
                continue;
            }
        };
        if stored && succeeded {
            if let Some(finished) = &finished {
                providers.note_install(&driver, finished);
            }
            providers
                .refresh_driver_with_options(
                    &*host,
                    &driver,
                    ProbeOptions::default().with_refresh_models(true),
                )
                .await;
        }
    }
}

/// Whether a provider's long-lived engine sessions hold in-memory credentials that must be
/// stopped and recycled across account switches and auth config changes.
pub(super) fn recycles_sessions_on_auth_change(driver: &str) -> bool {
    driver == crate::engine::acp::ANTIGRAVITY
}

pub(super) fn auth_running(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting | ProviderAuthPhase::Verifying
    )
}

pub(super) fn install_running(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Downloading
            | ProviderInstallPhase::Extracting
            | ProviderInstallPhase::Verifying
    )
}

pub(super) fn auth_terminal(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    )
}

pub(super) fn install_terminal(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Succeeded
            | ProviderInstallPhase::Failed
            | ProviderInstallPhase::Cancelled
    )
}

pub(super) fn idle_auth(
    instance_id: &str,
    methods: Vec<goat2_contracts::ProviderAuthMethod>,
) -> ProviderAuthState {
    ProviderAuthState {
        instance_id: ProviderInstanceId::new(instance_id.to_owned()),
        phase: ProviderAuthPhase::Idle,
        flow_id: None,
        authorization_url: None,
        expires_at: None,
        message: None,
        methods: Some(methods),
        interaction: None,
        credential_owner: None,
        loopback_relay: None,
        failure: None,
    }
}

pub(super) fn engine_refusal(err: EngineError) -> ProviderRefusal {
    match err {
        EngineError::Unsupported(what) => ProviderRefusal::NotAvailable(format!(
            "This provider does not support {what} from GOAT."
        )),
        other => ProviderRefusal::Internal(other.to_string()),
    }
}

/// Upper bound on one driver sign-in or install call made while a command waits on it.
pub(super) const DRIVER_CALL_DEADLINE: Duration = Duration::from_secs(30);

/// A driver call a command waits on, bounded so a hanging driver cannot hold the command lock.
pub(super) async fn bounded<T>(
    call: impl std::future::Future<Output = Result<T, EngineError>>,
) -> Result<T, ProviderRefusal> {
    match tokio::time::timeout(DRIVER_CALL_DEADLINE, call).await {
        Ok(result) => result.map_err(engine_refusal),
        Err(_) => Err(ProviderRefusal::Internal(
            "the provider did not answer in time".into(),
        )),
    }
}

/// The contract's sign-in URL rule (trimmed http(s)), as checked before serializing.
pub(super) fn valid_sign_in_url(url: &str) -> bool {
    goat2_contracts::serde_util::sign_in_url::check(url).is_ok()
}

/// A driver's sign-in state with an unusable URL dropped (the phase stays): such a URL would
/// not serialize and would stop the whole providers list and the command reply. A browser or
/// device-code interaction with such a URL is dropped whole.
pub(super) fn clean_auth(instance_id: &str, mut state: ProviderAuthState) -> ProviderAuthState {
    if state
        .authorization_url
        .as_deref()
        .is_some_and(|u| !valid_sign_in_url(u))
    {
        tracing::warn!(instance = %instance_id, "a sign-in URL that is not a valid http(s) URL was dropped");
        state.authorization_url = None;
    }
    let bad_interaction = match &state.interaction {
        Some(Some(
            goat2_contracts::ProviderAuthInteraction::Browser { url, .. }
            | goat2_contracts::ProviderAuthInteraction::DeviceCode { url, .. },
        )) => !valid_sign_in_url(url),
        _ => false,
    };
    if bad_interaction {
        tracing::warn!(instance = %instance_id, "a sign-in interaction whose URL is not a valid http(s) URL was dropped");
        state.interaction = None;
    }
    if state.authorization_url.is_none()
        && let Some(Some(goat2_contracts::ProviderAuthInteraction::Terminal {
            accepts_callback,
            ..
        })) = state.interaction.as_mut()
    {
        *accepts_callback = None;
    }
    state
}

#[cfg(test)]
mod barrier_tests {
    use super::*;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use goat2_contracts::{ProviderAuthMethod, ProviderAuthResponse, ProviderInstanceId};
    use goat2_host_store::{LaneAStore, ThreadStore};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StalledTransitionHost {
        providers: Arc<Providers>,
        store: Arc<dyn ThreadStore>,
        hold_entered: Arc<tokio::sync::Notify>,
        release_hold: Arc<tokio::sync::Notify>,
        hold_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl ProvidersHost for StalledTransitionHost {
        fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
        fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
            false
        }
        fn signin_links(&self) -> Vec<crate::SigninLink> {
            Vec::new()
        }
        fn store(&self) -> &Arc<dyn ThreadStore> {
            &self.store
        }
        fn providers(&self) -> &Providers {
            &self.providers
        }
        fn sandbox_gate_reason(&self) -> Option<String> {
            None
        }
        fn plan_mode_enabled(&self) -> bool {
            false
        }
        async fn host_skills(
            &self,
            _driver: &str,
            _cwd: Option<&str>,
        ) -> Vec<goat2_contracts::ServerProviderSkill> {
            Vec::new()
        }
        async fn auth_transition_sessions(
            &self,
            _instance_id: &str,
            mode: crate::AuthStopMode,
        ) -> crate::AuthSessionStopReport {
            if mode == crate::AuthStopMode::Hold {
                self.hold_calls.fetch_add(1, Ordering::SeqCst);
                self.hold_entered.notify_one();
                self.release_hold.notified().await;
            }
            crate::AuthSessionStopReport::default()
        }
        fn clone_host(&self) -> Arc<dyn ProvidersHost> {
            Arc::new(Self {
                providers: Arc::clone(&self.providers),
                store: Arc::clone(&self.store),
                hold_entered: Arc::clone(&self.hold_entered),
                release_hold: Arc::clone(&self.release_hold),
                hold_calls: Arc::clone(&self.hold_calls),
            })
        }
    }

    #[tokio::test]
    async fn concurrent_auth_responses_wait_for_in_progress_barrier_acquisition() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let method: ProviderAuthMethod = serde_json::from_value(serde_json::json!({
            "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
        }))
        .unwrap();
        let waiting = ProviderAuthState {
            instance_id: ProviderInstanceId::new("antigravity"),
            phase: ProviderAuthPhase::Waiting,
            flow_id: Some("flow-1".into()),
            authorization_url: None,
            expires_at: None,
            message: None,
            methods: Some(vec![method.clone()]),
            interaction: None,
            credential_owner: None,
            loopback_relay: None,
            failure: None,
        };
        fake.set_provider_setup(Some((vec![method.clone()], waiting)), None);
        let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
        factories.insert(
            crate::engine::acp::ANTIGRAVITY.to_owned(),
            Arc::new(fake.clone()),
        );
        let providers = Arc::new(Providers::open(dir.path(), factories));
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let hold_entered = Arc::new(tokio::sync::Notify::new());
        let release_hold = Arc::new(tokio::sync::Notify::new());
        let hold_calls = Arc::new(AtomicUsize::new(0));
        let host = Arc::new(StalledTransitionHost {
            providers: Arc::clone(&providers),
            store: Arc::new(store),
            hold_entered: Arc::clone(&hold_entered),
            release_hold: Arc::clone(&release_hold),
            hold_calls: Arc::clone(&hold_calls),
        });

        providers
            .auth_start(&*host, "antigravity", Some("oauth-personal".into()))
            .await
            .unwrap();

        let resp = || ProviderAuthResponse::Credentials {
            values: [("code".to_owned(), "oauth-code-1".to_owned())].into(),
        };
        let h1 = Arc::clone(&host);
        let p1 = Arc::clone(&providers);
        let t1 = tokio::spawn(async move {
            p1.auth_respond(&*h1, "antigravity", "flow-1", "int-1", resp())
                .await
        });
        // Wait until first response is stalled inside `auth_transition_sessions(Hold)`.
        hold_entered.notified().await;

        let h2 = Arc::clone(&host);
        let p2 = Arc::clone(&providers);
        let t2 = tokio::spawn(async move {
            p2.auth_respond(&*h2, "antigravity", "flow-1", "int-1", resp())
                .await
        });
        // Second response must NOT bypass the in-progress barrier acquisition to call the driver.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(fake.auth_responses().len(), 0);
        assert_eq!(hold_calls.load(Ordering::SeqCst), 1);

        // Once the stalled stop finishes, both responses complete without duplicating Hold.
        release_hold.notify_one();
        t1.await.unwrap().unwrap();
        t2.await.unwrap().unwrap();
        assert_eq!(hold_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fake.auth_responses().len(), 2);

        // Cleanup barrier on flow cancel.
        providers
            .auth_cancel(&*host, "antigravity", "flow-1")
            .await
            .unwrap();
        assert!(!providers.is_auth_transition_active("antigravity"));
    }

    #[tokio::test]
    async fn duplicate_rejected_auth_response_does_not_release_verifying_barrier() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let method: ProviderAuthMethod = serde_json::from_value(serde_json::json!({
            "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
        }))
        .unwrap();
        let waiting = ProviderAuthState {
            instance_id: ProviderInstanceId::new("antigravity"),
            phase: ProviderAuthPhase::Waiting,
            flow_id: Some("flow-1".into()),
            authorization_url: None,
            expires_at: None,
            message: None,
            methods: Some(vec![method.clone()]),
            interaction: None,
            credential_owner: None,
            loopback_relay: None,
            failure: None,
        };
        fake.set_provider_setup(Some((vec![method.clone()], waiting)), None);
        let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
        factories.insert(
            crate::engine::acp::ANTIGRAVITY.to_owned(),
            Arc::new(fake.clone()),
        );
        let providers = Arc::new(Providers::open(dir.path(), factories));
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Arc::new(StalledTransitionHost {
            providers: Arc::clone(&providers),
            store: Arc::new(store),
            hold_entered: Arc::new(tokio::sync::Notify::new()),
            release_hold: Arc::new(tokio::sync::Notify::new()),
            hold_calls: Arc::new(AtomicUsize::new(0)),
        });
        // Pre-notify release_hold so the first Hold does not stall.
        host.release_hold.notify_one();
        providers
            .auth_start(&*host, "antigravity", Some("oauth-personal".into()))
            .await
            .unwrap();

        let resp = || ProviderAuthResponse::Credentials {
            values: [("code".to_owned(), "oauth-code-1".to_owned())].into(),
        };
        // First response succeeds and enters Verifying, owning the flow barrier.
        let verifying = providers
            .auth_respond(&*host, "antigravity", "flow-1", "int-1", resp())
            .await
            .unwrap();
        assert_eq!(verifying.phase, ProviderAuthPhase::Verifying);
        assert!(providers.is_auth_transition_active("antigravity"));

        // Duplicate response gets rejected by the driver while verification is still in flight;
        // the barrier MUST stay active.
        fake.set_provider_setup(None, None);
        let dup_err = providers
            .auth_respond(&*host, "antigravity", "flow-1", "int-1", resp())
            .await;
        assert!(dup_err.is_err());
        assert!(providers.is_auth_transition_active("antigravity"));

        // Restore provider setup for cancel cleanup, then cancel releases the barrier cleanly.
        fake.set_provider_setup(
            Some((
                vec![method],
                ProviderAuthState {
                    instance_id: ProviderInstanceId::new("antigravity"),
                    phase: ProviderAuthPhase::Cancelled,
                    flow_id: Some("flow-1".into()),
                    authorization_url: None,
                    expires_at: None,
                    message: None,
                    methods: None,
                    interaction: None,
                    credential_owner: None,
                    loopback_relay: None,
                    failure: None,
                },
            )),
            None,
        );
        providers
            .auth_cancel(&*host, "antigravity", "flow-1")
            .await
            .unwrap();
        assert!(!providers.is_auth_transition_active("antigravity"));
    }

    #[tokio::test]
    async fn timed_out_external_recycle_holds_admission_and_retries_on_identical_probe() {
        struct TimeoutOnceHost {
            providers: Arc<Providers>,
            store: Arc<dyn ThreadStore>,
            fail_holds: Arc<AtomicUsize>,
            release_calls: Arc<AtomicUsize>,
        }
        #[async_trait::async_trait]
        impl ProvidersHost for TimeoutOnceHost {
            fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
            fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
                false
            }
            fn signin_links(&self) -> Vec<crate::SigninLink> {
                Vec::new()
            }
            fn store(&self) -> &Arc<dyn ThreadStore> {
                &self.store
            }
            fn providers(&self) -> &Providers {
                &self.providers
            }
            fn sandbox_gate_reason(&self) -> Option<String> {
                None
            }
            fn plan_mode_enabled(&self) -> bool {
                false
            }
            async fn host_skills(
                &self,
                _driver: &str,
                _cwd: Option<&str>,
            ) -> Vec<goat2_contracts::ServerProviderSkill> {
                Vec::new()
            }
            async fn auth_transition_sessions(
                &self,
                _instance_id: &str,
                mode: crate::AuthStopMode,
            ) -> crate::AuthSessionStopReport {
                match mode {
                    crate::AuthStopMode::Hold => {
                        if self.fail_holds.load(Ordering::SeqCst) > 0 {
                            self.fail_holds.fetch_sub(1, Ordering::SeqCst);
                            crate::AuthSessionStopReport {
                                stopped: 0,
                                timed_out: 1,
                            }
                        } else {
                            crate::AuthSessionStopReport {
                                stopped: 1,
                                timed_out: 0,
                            }
                        }
                    }
                    crate::AuthStopMode::Release => {
                        self.release_calls.fetch_add(1, Ordering::SeqCst);
                        crate::AuthSessionStopReport::default()
                    }
                    crate::AuthStopMode::Recycle => crate::AuthSessionStopReport::default(),
                }
            }
            fn clone_host(&self) -> Arc<dyn ProvidersHost> {
                Arc::new(Self {
                    providers: Arc::clone(&self.providers),
                    store: Arc::clone(&self.store),
                    fail_holds: Arc::clone(&self.fail_holds),
                    release_calls: Arc::clone(&self.release_calls),
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
        factories.insert(
            crate::engine::acp::ANTIGRAVITY.to_owned(),
            Arc::new(fake.clone()),
        );
        let providers = Arc::new(Providers::open(dir.path(), factories));
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fail_holds = Arc::new(AtomicUsize::new(2));
        let release_calls = Arc::new(AtomicUsize::new(0));
        let host = Arc::new(TimeoutOnceHost {
            providers: Arc::clone(&providers),
            store: Arc::new(store),
            fail_holds: Arc::clone(&fail_holds),
            release_calls: Arc::clone(&release_calls),
        });

        let make_probe = |email: &str| ProviderProbeResult {
            status: ServerProviderState::Ready,
            checked_at: "2026-12-11T00:00:00Z".into(),
            installed: true,
            cli: Some(goat2_contracts::ServerProviderCli::Present),
            version: Some("1.5.28".into()),
            installed_version: None,
            binary_path: None,
            auth: ServerProviderAuth {
                status: ServerProviderAuthStatus::Authenticated,
                email: Some(email.into()),
                ..unknown_auth()
            },
            message: None,
            models: Vec::new(),
            provider_sources: None,
            slash_commands: None,
            skills: None,
            catalog_freshness: None,
            catalog_fetched_at: None,
        };
        fake.set_probe(Ok(make_probe("a@example.com")));
        providers
            .refresh(&*host, Some("antigravity"))
            .await
            .unwrap();
        assert!(!providers.is_auth_transition_active("antigravity"));

        // External account switch where both initial attempts time out: pending flag keeps
        // admission blocked and no Release is sent yet.
        fake.set_probe(Ok(make_probe("b@example.com")));
        providers
            .refresh(&*host, Some("antigravity"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(providers.is_auth_transition_active("antigravity"));
        assert_eq!(release_calls.load(Ordering::SeqCst), 0);

        // Next probe sees the SAME account ("b@example.com"), yet retries because
        // `pending_session_recycle` is still set; now stop succeeds and admission releases!
        providers
            .refresh(&*host, Some("antigravity"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!providers.is_auth_transition_active("antigravity"));
        assert_eq!(release_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn store_sign_in_environment_refuses_to_overwrite_user_configured_env_and_recovers_wal() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
        factories.insert("claudeAgent".to_owned(), Arc::new(fake));
        let providers = Arc::new(Providers::open(dir.path(), factories.clone()));
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Arc::new(StalledTransitionHost {
            providers: Arc::clone(&providers),
            store: Arc::new(store),
            hold_entered: Arc::new(tokio::sync::Notify::new()),
            release_hold: Arc::new(tokio::sync::Notify::new()),
            hold_calls: Arc::new(AtomicUsize::new(0)),
        });

        // User configures ANTHROPIC_API_KEY manually in provider settings (not via sign-in).
        let inst = providers.instance("claudeAgent").unwrap();
        providers
            .set_instance(
                &*host,
                inst,
                &goat2_contracts::ProviderConfigPatch::default(),
                &[goat2_contracts::ProviderEnvironmentPatch {
                    name: "ANTHROPIC_API_KEY".into(),
                    value: Some("sk-ant-user-owned-key".into()),
                    sensitive: Some(true),
                }],
            )
            .unwrap();

        // Sign-in must REFUSE to overwrite the user-configured env var (P1-4).
        let err = providers
            .store_sign_in_environment(
                &*host,
                "claudeAgent",
                BTreeMap::from([("ANTHROPIC_API_KEY".into(), "sk-ant-signin-key".into())]),
            )
            .unwrap_err();
        assert!(
            err.contains("already configured"),
            "expected user-env collision error, got: {err}"
        );

        // Saving a managed CLAUDE_CODE_OAUTH_TOKEN succeeds and leaves no WAL behind.
        providers
            .store_sign_in_environment(
                &*host,
                "claudeAgent",
                BTreeMap::from([(
                    "CLAUDE_CODE_OAUTH_TOKEN".into(),
                    "oat-managed-123456".into(),
                )]),
            )
            .unwrap();
        assert!(!dir.path().join(SECRETS_WAL_FILE).exists());

        // Simulate crash between writing secrets and writing provider-instances.json:
        // WAL carries the pre-commit instances SHA and a different expected SHA, so
        // Providers::open MUST restore previous secrets!
        let current_instances_sha = sha256_hex(&std::fs::read(dir.path().join(FILE)).unwrap());
        let prev_secrets: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::from([(
            "claudeAgent".to_owned(),
            BTreeMap::from([(
                "ANTHROPIC_API_KEY".to_owned(),
                "sk-ant-user-owned-key".to_owned(),
            )]),
        )]);
        let wal = SecretsWal {
            previous_providers_sha256: Some(current_instances_sha),
            expected_providers_sha256:
                "0000000000000000000000000000000000000000000000000000000000000000".into(),
            previous_secrets: prev_secrets.clone(),
            previous_secrets_existed: true,
        };
        settings::save_private(&dir.path().join(SECRETS_WAL_FILE), &wal).unwrap();
        let reopened = Providers::open(dir.path(), factories.clone());
        assert!(
            !dir.path().join(SECRETS_WAL_FILE).exists(),
            "WAL must be removed after rollback recovery"
        );
        let recovered_secrets = reopened.state.lock().unwrap().secrets.clone();
        assert_eq!(recovered_secrets, prev_secrets);

        // Diverged WAL (current providers.json hash matches NEITHER previous nor expected) MUST
        // fail closed without rolling secrets backward!
        let secrets_before_diverged = std::fs::read(dir.path().join(SECRETS_FILE)).unwrap();
        let diverged_wal = SecretsWal {
            previous_providers_sha256: Some(
                "1111111111111111111111111111111111111111111111111111111111111111".into(),
            ),
            expected_providers_sha256:
                "2222222222222222222222222222222222222222222222222222222222222222".into(),
            previous_secrets: BTreeMap::new(),
            previous_secrets_existed: true,
        };
        settings::save_private(&dir.path().join(SECRETS_WAL_FILE), &diverged_wal).unwrap();
        let diverged = Providers::open(dir.path(), factories.clone());
        assert!(diverged.state.lock().unwrap().secrets_recovery_blocked);
        assert_eq!(
            std::fs::read(dir.path().join(SECRETS_FILE)).unwrap(),
            secrets_before_diverged,
            "diverged WAL must not roll provider-secrets.json backward"
        );

        // Simulate corrupt WAL: Providers::open must fail closed and block EVERY writer
        // (sign-in store, set_instance, patch_existing_instance, remove_instance) while leaving
        // provider-secrets.json byte-identical!
        std::fs::write(dir.path().join(SECRETS_WAL_FILE), b"{not valid json").unwrap();
        let blocked = Providers::open(dir.path(), factories);
        assert!(blocked.state.lock().unwrap().secrets_recovery_blocked);
        let secrets_before_blocked = std::fs::read(dir.path().join(SECRETS_FILE)).unwrap();
        let write_err = blocked
            .store_sign_in_environment(
                &*host,
                "claudeAgent",
                BTreeMap::from([("CLAUDE_CODE_OAUTH_TOKEN".into(), "oat-after-corrupt".into())]),
            )
            .unwrap_err();
        assert!(write_err.contains("needs recovery"), "{write_err}");

        let set_err = blocked
            .set_instance(
                &*host,
                ProviderInstance {
                    instance_id: "claudeAgent".into(),
                    driver: "claudeAgent".into(),
                    acp_agent_id: None,
                    display_name: None,
                    enabled: true,
                    auto_enabled: None,
                    own_data_home: false,
                    config: BTreeMap::new(),
                    secret_config: Vec::new(),
                    environment: vec!["OTHER_ENV".into()],
                    sign_in_environment: Vec::new(),
                },
                &goat2_contracts::ProviderConfigPatch::default(),
                &[goat2_contracts::ProviderEnvironmentPatch {
                    name: "OTHER_ENV".into(),
                    value: Some("123456".into()),
                    sensitive: None,
                }],
            )
            .unwrap_err();
        assert!(
            format!("{set_err:?}").contains("needs recovery"),
            "{set_err:?}"
        );
        let patch_err = blocked
            .patch_existing_instance(&*host, "claudeAgent", Some(false), None)
            .unwrap_err();
        assert!(
            format!("{patch_err:?}").contains("needs recovery"),
            "{patch_err:?}"
        );
        let remove_err = blocked.delete_instance(&*host, "claudeAgent").unwrap_err();
        assert!(
            format!("{remove_err:?}").contains("needs recovery"),
            "{remove_err:?}"
        );
        assert_eq!(
            std::fs::read(dir.path().join(SECRETS_FILE)).unwrap(),
            secrets_before_blocked,
            "blocked writers must leave provider-secrets.json byte-identical"
        );
    }

    #[tokio::test]
    async fn auth_complete_enforces_antigravity_session_barrier_and_rejects_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let method: ProviderAuthMethod = serde_json::from_value(serde_json::json!({
            "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
        }))
        .unwrap();
        let waiting = ProviderAuthState {
            instance_id: ProviderInstanceId::new("antigravity"),
            phase: ProviderAuthPhase::Waiting,
            flow_id: Some("flow-cb-1".into()),
            authorization_url: None,
            expires_at: None,
            message: None,
            methods: Some(vec![method.clone()]),
            interaction: None,
            credential_owner: None,
            loopback_relay: None,
            failure: None,
        };
        fake.set_provider_setup(Some((vec![method], waiting)), None);
        let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
        factories.insert(
            crate::engine::acp::ANTIGRAVITY.to_owned(),
            Arc::new(fake.clone()),
        );
        let providers = Arc::new(Providers::open(dir.path(), factories));
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let hold_calls = Arc::new(AtomicUsize::new(0));
        let host = Arc::new(StalledTransitionHost {
            providers: Arc::clone(&providers),
            store: Arc::new(store),
            hold_entered: Arc::new(tokio::sync::Notify::new()),
            release_hold: Arc::new(tokio::sync::Notify::new()),
            hold_calls: Arc::clone(&hold_calls),
        });
        host.release_hold.notify_one();

        let (_, created) = providers
            .auth_start(&*host, "antigravity", Some("oauth-personal".into()))
            .await
            .unwrap();
        assert!(created);

        // First auth_complete acquires the Antigravity barrier and transitions to Verifying.
        let res = providers
            .auth_complete(
                &*host,
                "antigravity",
                "flow-cb-1",
                "http://localhost:1455/callback?code=c1&state=s1",
            )
            .await
            .unwrap();
        assert_eq!(res.phase, ProviderAuthPhase::Verifying);
        assert_eq!(hold_calls.load(Ordering::SeqCst), 1);
        assert!(providers.is_auth_transition_active("antigravity"));

        // Second auth_complete on the same flow while Verifying is rejected without hitting driver.
        let dup = providers
            .auth_complete(
                &*host,
                "antigravity",
                "flow-cb-1",
                "http://localhost:1455/callback?code=c2&state=s1",
            )
            .await;
        assert!(dup.is_err());
        assert_eq!(fake.auth_completions().len(), 1);
        assert!(providers.is_auth_transition_active("antigravity"));

        // Cancel releases the barrier cleanly.
        providers
            .auth_cancel(&*host, "antigravity", "flow-cb-1")
            .await
            .unwrap();
        assert!(!providers.is_auth_transition_active("antigravity"));
    }
}
