//! Per-instance credential-change gates and auth-transition admission barriers.

use super::super::instances::refuse_taken;
use super::super::*;

impl Providers {
    /// The gate that serializes the instance's credential changes: sign-in start, answer, pasted
    /// address and sign-out.
    pub(in crate::providers) fn auth_gate(&self, instance_id: &str) -> Arc<tokio::sync::Mutex<()>> {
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
    pub(in crate::providers) async fn recycle_with_auth_barrier(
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
    pub(in crate::providers) async fn acquire_flow_auth_barrier(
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

    pub(in crate::providers) async fn release_flow_auth_barrier(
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
}
