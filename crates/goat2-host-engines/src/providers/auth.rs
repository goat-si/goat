//! Provider sign-in and install: starting, answering, cancelling and signing out of a driver's
//! sign-in, running its install recipe, and recording the states the drivers report.

use super::*;

mod barrier;
#[cfg(test)]
mod barrier_tests;
mod environment;
mod install;

pub(in crate::providers) use install::{install_running, install_terminal};

pub(in crate::providers) enum FlowAnswer<'a> {
    Respond {
        interaction_id: &'a str,
        response: goat2_contracts::ProviderAuthResponse,
    },
    Complete {
        callback_url: &'a str,
    },
}

impl Providers {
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
        self.finish_flow_answer(
            host,
            &instance,
            &*factory,
            flow_id,
            FlowAnswer::Respond {
                interaction_id,
                response,
            },
        )
        .await
    }

    /// Shared tail for `auth_respond` and `auth_complete` after caller-specific admission checks.
    /// Acquires the flow-scoped auth-transition barrier when the driver recycles sessions, bounds
    /// the driver call, settles the returned flow state, and releases the barrier ONLY if THIS call
    /// acquired it on error or if the flow reached a terminal/non-stored state.
    pub(in crate::providers) async fn finish_flow_answer(
        &self,
        host: &dyn ProvidersHost,
        instance: &ProviderInstance,
        factory: &dyn EngineFactory,
        flow_id: &str,
        answer: FlowAnswer<'_>,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let instance_id = instance.instance_id.as_str();
        let target = self
            .target_of(instance)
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
        let driver_call = match answer {
            FlowAnswer::Respond {
                interaction_id,
                response,
            } => bounded(factory.auth_respond(&target, flow_id, interaction_id, response)).await,
            FlowAnswer::Complete { callback_url } => {
                bounded(factory.auth_complete(&target, flow_id, callback_url)).await
            }
        };
        let state = match driver_call {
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
        let recorded = match self.settle_sign_in(host, instance_id, state.clone(), |current| {
            current.is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        }) {
            Ok(recorded) => recorded,
            Err(err) => {
                if acquired_here {
                    let _ = self
                        .release_flow_auth_barrier(host, instance_id, Some(flow_id))
                        .await;
                }
                return Err(err);
            }
        };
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
            invalidate_probes(&mut self.locked(), instance_id);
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
    pub(in crate::providers) fn reprobe_after_sign_in(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) {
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
    pub(in crate::providers) async fn sign_out_held(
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
        self.reprobe_after_sign_in(host, instance_id);
        if signed_out(&result) {
            sign_in_check::forget_last_sign_in(&mut self.locked(), instance_id);
            self.promote_next_open_default_after_logout(&instance.driver, instance_id);
        }
        result
    }

    #[allow(clippy::type_complexity)] // reason: one (instance, factory) pair, read only by its callers here
    pub(in crate::providers) fn lookup(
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
    pub(in crate::providers) fn record_auth_if(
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
}

/// Whether a sign-out worked: the driver can answer Ok with a failed state.
pub(in crate::providers) fn signed_out(
    answer: &Result<ProviderAuthState, ProviderRefusal>,
) -> bool {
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
pub(in crate::providers) fn store_auth(s: &mut State, instance_id: &str, state: ProviderAuthState) {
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
pub(in crate::providers) async fn watch_auth(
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

/// Whether a provider's long-lived engine sessions hold in-memory credentials that must be
/// stopped and recycled across account switches and auth config changes.
pub(in crate::providers) fn recycles_sessions_on_auth_change(driver: &str) -> bool {
    driver == crate::engine::acp::ANTIGRAVITY
}

pub(in crate::providers) fn auth_running(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting | ProviderAuthPhase::Verifying
    )
}

pub(in crate::providers) fn auth_terminal(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    )
}

pub(in crate::providers) fn idle_auth(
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

pub(in crate::providers) fn engine_refusal(err: EngineError) -> ProviderRefusal {
    match err {
        EngineError::Unsupported(what) => ProviderRefusal::NotAvailable(format!(
            "This provider does not support {what} from GOAT."
        )),
        other => ProviderRefusal::Internal(other.to_string()),
    }
}

/// Upper bound on one driver sign-in or install call made while a command waits on it.
pub(in crate::providers) const DRIVER_CALL_DEADLINE: Duration = Duration::from_secs(30);

/// A driver call a command waits on, bounded so a hanging driver cannot hold the command lock.
pub(in crate::providers) async fn bounded<T>(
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
pub(in crate::providers) fn valid_sign_in_url(url: &str) -> bool {
    goat2_contracts::serde_util::sign_in_url::check(url).is_ok()
}

/// A driver's sign-in state with an unusable URL dropped (the phase stays): such a URL would
/// not serialize and would stop the whole providers list and the command reply. A browser or
/// device-code interaction with such a URL is dropped whole.
pub(in crate::providers) fn clean_auth(
    instance_id: &str,
    mut state: ProviderAuthState,
) -> ProviderAuthState {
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
