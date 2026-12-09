//! Provider sign-in and install: starting, answering, cancelling and signing out of a driver's
//! sign-in, running its install recipe, and recording the states the drivers report.

use super::*;

impl Providers {
    /// Keep a sign-in's values as the instance's environment variables (v1 keeps an env_var
    /// method's key there): merged into the secrets file, names on the instance (also as set by
    /// a sign-in, for sign-out), both saved atomically, values first. Never logged; the list
    /// shows the names only.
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
        host: &dyn ProvidersHost,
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

    /// `provider_auth_start`: a running flow of the instance is returned as is (v1).
    pub async fn auth_start(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        method_id: Option<String>,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        // v1 auth.ts:238-239 (the registry driver).
        if instance.driver == ACP_REGISTRY && !instance.enabled {
            return Err(ProviderRefusal::Invalid(
                "Enable this provider before signing in.".into(),
            ));
        }
        let running = self
            .state
            .lock()
            .expect("providers")
            .auth
            .get(instance_id)
            .filter(|a| auth_running(&a.phase))
            .cloned();
        if let Some(running) = running {
            return Ok(running);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let state = clean_auth(
            instance_id,
            bounded(factory.auth_start(&target, method_id, tx)).await?,
        );
        self.record_auth(host, instance_id, state.clone())?;
        if state.phase == ProviderAuthPhase::Succeeded {
            self.reprobe_after_sign_in(host, instance_id);
        }
        let watching = host.clone_host();
        let id = instance_id.to_owned();
        let flow = state.flow_id.clone();
        let task = tokio::spawn(async move { watch_auth(watching, id, flow, rx).await });
        host.track(&task);
        Ok(state)
    }

    pub async fn auth_cancel(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        flow_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let state = clean_auth(
            instance_id,
            bounded(factory.auth_cancel(&target, flow_id)).await?,
        );
        // Cancelling an older flow never hides the one that runs now.
        self.record_auth_if(host, instance_id, state.clone(), |current| {
            current.is_none_or(|c| c.flow_id.as_deref() == Some(flow_id))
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
        let state = clean_auth(
            instance_id,
            bounded(factory.auth_respond(&target, flow_id, interaction_id, response)).await?,
        );
        // An answer for another flow is refused, never stored: storing it would orphan the
        // running flow (its watcher keeps only updates for its own flow id).
        if state.flow_id.as_deref() != Some(flow_id) {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another sign-in flow".into(),
            ));
        }
        // Stored only while that flow still runs: a terminal update recorded meanwhile wins.
        let stored = self.record_auth_if(host, instance_id, state.clone(), |current| {
            current.is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        })?;
        // Signed in at once (e.g. a key checked on submit): the provider row is checked again,
        // as watch_auth does for a success that arrives later.
        if stored && state.phase == ProviderAuthPhase::Succeeded {
            self.reprobe_after_sign_in(host, instance_id);
        }
        Ok(state)
    }

    /// Re-probe one instance in a task after a sign-in succeeded (a command must not wait on
    /// a probe).
    pub(super) fn reprobe_after_sign_in(&self, host: &dyn ProvidersHost, instance_id: &str) {
        let probing = host.clone_host();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.providers().refresh(&*probing, Some(&id)).await;
        });
        host.track(&task);
    }

    pub fn can_logout_instance(&self, instance_id: &str) -> bool {
        let Ok((instance, _)) = self.lookup(instance_id) else {
            return false;
        };
        let probe_can_logout = self
            .state
            .lock()
            .expect("providers")
            .probes
            .get(instance_id)
            .and_then(|p| p.auth.can_logout);
        if probe_can_logout == Some(true) {
            return true;
        }
        probe_can_logout != Some(false) && instance.driver == "antigravity"
    }

    pub async fn auth_logout(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        // The signed-out account's rate limits are not this instance's any more (lane E read
        // of 9514279a23d, P2); dropped also if the agent's own sign-out fails.
        invalidate_probes(&mut self.state.lock().expect("providers"), instance_id);
        self.publish(host);
        let result = bounded(factory.auth_logout(&target)).await;
        // Re-probed in a task, also when the agent's own sign-out failed (the driver may have
        // forgotten the sign-in anyway): this answers a command and must not wait on a probe.
        let probing = host.clone_host();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.providers().refresh(&*probing, Some(&id)).await;
        });
        host.track(&task);
        let state = clean_auth(instance_id, result?);
        self.record_auth(host, instance_id, state.clone())?;
        Ok(state)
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
        let (tx, rx) = mpsc::unbounded_channel();
        let state = match self.install_recipe(&instance, factory.as_ref()) {
            Some(recipe) => {
                // A repair goes into the npm install the check found, when it is provably one.
                let found = (self.state.lock().expect("providers").probes)
                    .get(instance_id)
                    .filter(|p| install_known(p) == Some(true))
                    .and_then(|p| p.binary_path.clone());
                self.recipe_installs
                    .start(
                        recipe,
                        std::path::PathBuf::from("/bin/sh"),
                        vec!["-c".into(), install_recipes::script(recipe)],
                        install_recipes::repair_prefix(recipe, found.as_deref()),
                        tx,
                        install_recipes::INSTALL_TIMEOUT,
                    )
                    .map_err(ProviderRefusal::Internal)?
            }
            None => bounded(factory.install_start(None, tx)).await?,
        };
        self.record_install(host, &instance.driver, state.clone())?;
        let watching = host.clone_host();
        let driver = instance.driver.clone();
        let operation = state.operation_id.clone();
        let task =
            tokio::spawn(async move { watch_install(watching, driver, operation, rx).await });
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
            // A finished sign-in may be another account: the old limits go until the engine
            // reports the new ones.
            if state.phase == ProviderAuthPhase::Succeeded {
                forget_usage(&mut s, instance_id);
            }
            s.auth.insert(instance_id.to_owned(), state);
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

/// Later phases of one sign-in flow; an update of an older flow or another instance is dropped.
pub(super) async fn watch_auth(
    host: Arc<dyn ProvidersHost>,
    instance_id: String,
    flow_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderAuthState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = host.providers();
        if state.instance_id.as_str() != instance_id {
            tracing::warn!(instance = %instance_id, "sign-in update for another instance dropped");
            continue;
        }
        let terminal = auth_terminal(&state.phase);
        // Stored only while this is still the instance's current flow (one lock). Once the flow
        // has a terminal state (e.g. the Cancelled that auth_cancel recorded), a running phase
        // the driver queued before it never brings the flow back.
        let running = auth_running(&state.phase);
        let stored = providers
            .record_auth_if(&*host, &instance_id, state, |c| {
                c.is_some_and(|a| a.flow_id == flow_id && !(running && auth_terminal(&a.phase)))
            })
            .unwrap_or(false);
        // Every end of a flow checks the instance again: a success to show the sign-in, any
        // other end because the flow may have stopped a probe that waited for consent, whose
        // row would otherwise stay on "Checking" (final review of c36434a8a6, finding 3).
        if stored && terminal {
            let _ = providers.refresh(&*host, Some(&instance_id)).await;
        }
    }
}

/// Later phases of one install; an update of an older operation is dropped.
pub(super) async fn watch_install(
    host: Arc<dyn ProvidersHost>,
    driver: String,
    operation_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderInstallState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = host.providers();
        let succeeded = state.phase == ProviderInstallPhase::Succeeded;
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
            let _ = providers.refresh(&*host, None).await;
        }
    }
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
    state
}
