use std::sync::Arc;

use goat2_contracts::{
    ProviderAuthPhase, ProviderAuthState, ProviderInstallPhase, ProviderInstallState,
};
use tokio::sync::mpsc;

use super::state::{
    ACP_REGISTRY, DRIVER_CALL_DEADLINE, ProviderInstance, ProviderRefusal, Providers, forget_usage,
    valid_instance_id, valid_sign_in_url,
};
use crate::core::Host;
use crate::engine::{EngineError, EngineFactory};

impl Providers {
    /// `provider_auth_start`: a running flow of the instance is returned as is (v1).
    pub async fn auth_start(
        &self,
        host: &Host,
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
        let watching = host.clone();
        let id = instance_id.to_owned();
        let flow = state.flow_id.clone();
        let task = tokio::spawn(async move { watch_auth(watching, id, flow, rx).await });
        host.track(&task);
        Ok(state)
    }

    pub async fn auth_cancel(
        &self,
        host: &Host,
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
        host: &Host,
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
    fn reprobe_after_sign_in(&self, host: &Host, instance_id: &str) {
        let probing = host.clone();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
        });
        host.track(&task);
    }

    pub async fn auth_logout(
        &self,
        host: &Host,
        instance_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        // The signed-out account's rate limits are not this instance's any more (lane E read
        // of 9514279a23d, P2); dropped also if the agent's own sign-out fails.
        forget_usage(&mut self.state.lock().expect("providers"), instance_id);
        self.publish(host);
        let result = bounded(factory.auth_logout(&target)).await;
        // Re-probed in a task, also when the agent's own sign-out failed (the driver may have
        // forgotten the sign-in anyway): this answers a command and must not wait on a probe.
        let probing = host.clone();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
        });
        host.track(&task);
        let state = clean_auth(instance_id, result?);
        self.record_auth(host, instance_id, state.clone())?;
        Ok(state)
    }

    /// `provider_install_start` (per driver): a running install of the driver is returned.
    pub async fn install_start(
        &self,
        host: &Host,
        instance_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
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
        let state = bounded(factory.install_start(None, tx)).await?;
        self.record_install(host, &instance.driver, state.clone())?;
        let watching = host.clone();
        let driver = instance.driver.clone();
        let operation = state.operation_id.clone();
        let task =
            tokio::spawn(async move { watch_install(watching, driver, operation, rx).await });
        host.track(&task);
        Ok(state)
    }

    pub async fn install_cancel(
        &self,
        host: &Host,
        instance_id: &str,
        operation_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let state = bounded(factory.install_cancel(operation_id)).await?;
        // Cancelling an older operation never replaces the running one's state.
        self.record_install_if(host, &instance.driver, state.clone(), |current| {
            current.is_none_or(|i| i.operation_id.as_deref() == Some(operation_id))
        })?;
        Ok(state)
    }

    #[allow(clippy::type_complexity)]
    fn lookup(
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
    pub(super) fn record_auth(
        &self,
        host: &Host,
        instance_id: &str,
        state: ProviderAuthState,
    ) -> Result<(), ProviderRefusal> {
        self.record_auth_if(host, instance_id, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_auth] when `keep` accepts the current state, checked and stored under one
    /// lock. Returns whether it was stored. A sign-in URL that is not a valid http(s) URL is
    /// dropped from the state (the phase stays): it would not serialize and would stop the list.
    fn record_auth_if(
        &self,
        host: &Host,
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

    fn record_install(
        &self,
        host: &Host,
        driver: &str,
        state: ProviderInstallState,
    ) -> Result<(), ProviderRefusal> {
        self.record_install_if(host, driver, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_install] when `keep` accepts the current state, under one lock.
    fn record_install_if(
        &self,
        host: &Host,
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
async fn watch_auth(
    host: Host,
    instance_id: String,
    flow_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderAuthState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = &host.inner.providers;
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
            .record_auth_if(&host, &instance_id, state, |c| {
                c.is_some_and(|a| a.flow_id == flow_id && !(running && auth_terminal(&a.phase)))
            })
            .unwrap_or(false);
        // Every end of a flow checks the instance again: a success to show the sign-in, any
        // other end because the flow may have stopped a probe that waited for consent, whose
        // row would otherwise stay on "Checking" (final review of c36434a8a6, finding 3).
        if stored && terminal {
            let _ = providers.refresh(&host, Some(&instance_id)).await;
        }
    }
}

/// Later phases of one install; an update of an older operation is dropped.
async fn watch_install(
    host: Host,
    driver: String,
    operation_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderInstallState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = &host.inner.providers;
        let succeeded = state.phase == ProviderInstallPhase::Succeeded;
        // Same rule as sign-in: a terminal install state is never replaced by a running phase
        // queued before it.
        let running = install_running(&state.phase);
        let stored = match providers.record_install_if(&host, &driver, state, |c| {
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
            let _ = providers.refresh(&host, None).await;
        }
    }
}

fn auth_running(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting | ProviderAuthPhase::Verifying
    )
}

fn install_running(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Downloading
            | ProviderInstallPhase::Extracting
            | ProviderInstallPhase::Verifying
    )
}

fn auth_terminal(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    )
}

fn install_terminal(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Succeeded
            | ProviderInstallPhase::Failed
            | ProviderInstallPhase::Cancelled
    )
}

fn engine_refusal(err: EngineError) -> ProviderRefusal {
    match err {
        EngineError::Unsupported(what) => ProviderRefusal::NotAvailable(format!(
            "This provider does not support {what} from GOAT."
        )),
        other => ProviderRefusal::Internal(other.to_string()),
    }
}

/// A driver call a command waits on, bounded so a hanging driver cannot hold the command lock.
async fn bounded<T>(
    call: impl std::future::Future<Output = Result<T, EngineError>>,
) -> Result<T, ProviderRefusal> {
    match tokio::time::timeout(DRIVER_CALL_DEADLINE, call).await {
        Ok(result) => result.map_err(engine_refusal),
        Err(_) => Err(ProviderRefusal::Internal(
            "the provider did not answer in time".into(),
        )),
    }
}

/// A driver's sign-in state with an unusable URL dropped (the phase stays): such a URL would
/// not serialize and would stop the whole providers list and the command reply. A browser or
/// device-code interaction with such a URL is dropped whole.
fn clean_auth(instance_id: &str, mut state: ProviderAuthState) -> ProviderAuthState {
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
