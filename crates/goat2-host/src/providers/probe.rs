use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    ProviderAuthPhase, ProviderAuthState, ProviderInstanceId, ProviderProbeResult,
    ServerProviderState,
};

use super::state::{
    ACP_REGISTRY, ANSWER_MARGIN, CHECK_TIMED_OUT, PROBE_DEADLINE, ProviderInstance,
    ProviderRefusal, Providers, State, status_only, valid_sign_in_url,
};
use crate::core::Host;
use crate::engine::{EngineError, EngineFactory, ProbeOptions, ProbeUsageUpdate, ProviderTarget};

impl Providers {
    /// Probe one instance (or every listed one) again, publishing each result as it comes.
    /// Slow: callers that answer a command run it unlocked (it must never hold the command lock).
    /// A background refresh: the probes get the default [ProbeOptions] (no catalog reload).
    pub async fn refresh(&self, host: &Host, only: Option<&str>) -> Result<(), ProviderRefusal> {
        let targets = self.begin_refresh(only)?;
        self.probe_targets(host, targets, None, ProbeOptions::default())
            .await;
        Ok(())
    }

    /// The instances a refresh probes, each with a new generation (a result from an older
    /// generation is dropped). Refuses an unknown instance.
    pub fn begin_refresh(
        &self,
        only: Option<&str>,
    ) -> Result<Vec<(ProviderInstance, u64)>, ProviderRefusal> {
        let mut guard = self.state.lock().expect("providers");
        self.begin_refresh_locked(&mut guard, only)
    }

    /// [Providers::begin_refresh] on state the caller already holds.
    fn begin_refresh_locked(
        &self,
        state: &mut State,
        only: Option<&str>,
    ) -> Result<Vec<(ProviderInstance, u64)>, ProviderRefusal> {
        let targets: Vec<(ProviderInstance, u64)> = {
            let listed = state.instances.iter().filter(|i| self.listed(i));
            let picked: Vec<ProviderInstance> = match only {
                Some(id) => {
                    let found: Vec<_> = listed.filter(|i| i.instance_id == id).cloned().collect();
                    if found.is_empty() {
                        return Err(ProviderRefusal::NotFound(format!(
                            "No provider instance {id}."
                        )));
                    }
                    found
                }
                None => listed.cloned().collect(),
            };
            picked
                .into_iter()
                .map(|i| {
                    let generation = state.gens.entry(i.instance_id.clone()).or_default();
                    *generation += 1;
                    let generation = *generation;
                    (i, generation)
                })
                .collect()
        };
        Ok(targets)
    }

    /// Probe these instances concurrently; each result is written and published as soon as it
    /// comes (one slow provider never holds the others back). `pending` loses each id whose
    /// result is in. Every probe gets `options`.
    pub async fn probe_targets(
        &self,
        host: &Host,
        targets: Vec<(ProviderInstance, u64)>,
        pending: Option<Arc<Mutex<std::collections::HashSet<String>>>>,
        options: ProbeOptions,
    ) {
        let pending = &pending;
        let options = &options;
        let mut probes: futures_util::stream::FuturesUnordered<_> = targets
            .iter()
            .map(|(i, generation)| async move {
                let generation = *generation;
                let id = i.instance_id.clone();
                let factory = self.factory_of(i).expect("a listed instance has a factory");
                let factory = factory.as_ref();
                // Capture the instance's usage epoch before probing so a settings/auth change
                // during the probe prevents stale probe usage from landing on a newer account.
                let usage_epoch = self.usage_epoch(&id);
                // A turned-off instance gets no folder; one whose home cannot be prepared is
                // never probed (it would fall back to the shared home's credentials).
                let (probe, usage_update, target) = if !i.enabled {
                    (
                        status_only(ServerProviderState::Disabled, "Turned off in settings."),
                        ProbeUsageUpdate::Unchanged,
                        None,
                    )
                } else {
                    match self.target_of(i) {
                        Ok(target) => {
                            let (probe, usage_update) = probe(factory, &target, options).await;
                            (probe, usage_update, Some(target))
                        }
                        Err(why) => (
                            status_only(ServerProviderState::Error, &why),
                            ProbeUsageUpdate::Unchanged,
                            None,
                        ),
                    }
                };
                // A turned-off registry instance keeps no sign-in (v1 driverSnapshots.ts:71-78).
                let turned_off = !i.enabled && i.driver == ACP_REGISTRY;
                // The result is written and published as soon as it is in; sign-in methods
                // come after (a slow methods call must not keep a finished check hidden: item 3
                // review r5 P2).
                let applied = {
                    let mut state = self.state.lock().expect("providers");
                    if let Some(pending) = pending {
                        pending.lock().expect("pending").remove(&id);
                    }
                    // A settings change or a newer refresh since this probe started wins, except
                    // over a timed-out marker that no newer result has replaced (an older
                    // refresh's late result still lands when the newer probe is slower; item 3
                    // review r4 P2).
                    let row_gen = state.row_gens.get(&id).copied().unwrap_or(0);
                    let marker = state.probes.get(&id).is_some_and(is_timed_out_marker);
                    let applied = state.gens.get(&id) == Some(&generation)
                        || (marker && row_gen < generation);
                    if applied {
                        state.probes.insert(id.clone(), probe);
                        state.row_gens.insert(id.clone(), generation);
                        if turned_off {
                            self.forget_registry_sign_in(&mut state, i);
                        }
                    }
                    self.update_ready(&mut state);
                    applied
                };
                if applied {
                    match usage_update {
                        ProbeUsageUpdate::Snapshot(mut snap) => {
                            snap.provider_instance_id = ProviderInstanceId::new(id.clone());
                            self.record_probe_usage(host, usage_epoch, snap);
                        }
                        ProbeUsageUpdate::Clear => {
                            self.clear_probe_usage(host, &id, usage_epoch);
                        }
                        ProbeUsageUpdate::Unchanged => {}
                    }
                }
                self.publish(host);
                // Sign-in methods for an instance with no flow yet (v1 lists them idle).
                // Bounded like the probe: a hanging driver never stalls the whole list.
                let Some(target) = target.filter(|_| applied) else {
                    return;
                };
                if !self.setup_of(i, factory).can_authenticate {
                    return;
                }
                let Some(methods) =
                    tokio::time::timeout(PROBE_DEADLINE, factory.auth_methods(&target))
                        .await
                        .ok()
                        .and_then(Result::ok)
                else {
                    return;
                };
                {
                    let mut state = self.state.lock().expect("providers");
                    // Only while this probe's row still stands.
                    if state.row_gens.get(&id) == Some(&generation)
                        && state
                            .auth
                            .get(&id)
                            .is_none_or(|a| a.phase == ProviderAuthPhase::Idle)
                    {
                        state.auth.insert(id.clone(), idle_auth(&id, methods));
                    }
                }
                self.publish(host);
            })
            .collect();
        while futures_util::StreamExt::next(&mut probes).await.is_some() {}
    }

    /// Ready only when every listed instance has a row: the initial probe's results can be
    /// discarded by a newer refresh or setting, and an empty or partial first list would read
    /// as "no providers".
    fn update_ready(&self, state: &mut State) {
        if !state.ready {
            let ready = state
                .instances
                .iter()
                .filter(|i| self.listed(i))
                .all(|i| state.probes.contains_key(&i.instance_id));
            state.ready = ready;
        }
    }

    /// refresh_providers: the list must reach the client before the command answers (the web
    /// port reads the reply as "the refreshed list is here"), and on time even when one
    /// provider's check hangs (owner, Jun's Antigravity report). Waits for the probes until
    /// `deadline` (the command's arrival plus REFRESH_ANSWER_WITHIN, so time spent waiting for the
    /// command lock counts too); an instance still being checked then shows "The status check
    /// timed out." and its probe goes on, replacing that row when it finishes.
    /// Each probe of this refresh gets `options` (`refreshModels` asks for a catalog reload).
    pub async fn refresh_for_command(
        &self,
        host: &Host,
        only: Option<&str>,
        options: ProbeOptions,
        deadline: tokio::time::Instant,
        busy_deadline: tokio::time::Instant,
    ) -> Result<(), ProviderRefusal> {
        // Every state access of the refresh polls up to the deadline: a settings save can hold
        // the mutex across fsync (item 3 reviews r5/r6 P1; that save is a follow-up).
        let targets = {
            let Some(mut state) = self.state_until(deadline, busy_deadline).await? else {
                return Ok(());
            };
            // A full refresh is the initial probe when it comes first (the first subscription
            // then probes nothing again); claimed only here, once this refresh will probe
            // (item 3 review r7 P1).
            if only.is_none() {
                self.claim_initial_probe();
            }
            self.begin_refresh_locked(&mut state, only)?
        };
        let generations: Vec<(String, u64)> = targets
            .iter()
            .map(|(i, generation)| (i.instance_id.clone(), *generation))
            .collect();
        let pending = Arc::new(Mutex::new(
            generations
                .iter()
                .map(|(id, _)| id.clone())
                .collect::<std::collections::HashSet<_>>(),
        ));
        let probing = host.clone();
        let still = pending.clone();
        let task = tokio::spawn(async move {
            probing
                .inner
                .providers
                .probe_targets(&probing, targets, Some(still), options)
                .await;
        });
        host.track(&task);
        // Stop waiting a little before the deadline, so marking, publishing and the
        // connection's flush still answer by it (item 3 review r4 P1).
        let margin =
            ANSWER_MARGIN.min(deadline.saturating_duration_since(tokio::time::Instant::now()) / 10);
        let mut task = task;
        let _ = tokio::time::timeout_at(deadline - margin, &mut task).await;
        // The state mutex can be held across a settings save (fsync): polled up to the deadline;
        // if still busy, the answer goes out with the list already published, unmarked (item 3
        // review r5 P1, lane E; the save holding it is a follow-up).
        let Some(mut state) = self.state_until(deadline, busy_deadline).await? else {
            return Ok(());
        };
        {
            // State first, then pending (the order probe_targets takes them): an id is still
            // pending only if its result has not been written, so the marker never replaces one.
            let late = pending.lock().expect("pending").clone();
            // An instance of this refresh still probing shows the marker unless a result newer
            // than this refresh's start is there (a newer refresh's or a settings row). Judged by
            // the row's own generation, so an overlapping newer refresh that is still probing
            // does not leave the old healthy row standing (item 3 review r4 P2).
            for (id, generation) in &generations {
                let row_gen = state.row_gens.get(id).copied().unwrap_or(0);
                if late.contains(id) && row_gen < *generation {
                    state.probes.insert(
                        id.clone(),
                        status_only(ServerProviderState::Warning, CHECK_TIMED_OUT),
                    );
                }
            }
            // A refresh of one instance while another one's first probe is still running: that
            // instance has no row, and the first list waits for a row of every instance, so the
            // answer would carry no list (item 3 review P1). It shows the same marker; its probe
            // replaces it when it lands (the marker does not change its generation).
            let missing: Vec<String> = state
                .instances
                .iter()
                .filter(|i| self.listed(i) && !state.probes.contains_key(&i.instance_id))
                .map(|i| i.instance_id.clone())
                .collect();
            for id in missing {
                state.probes.insert(
                    id,
                    status_only(ServerProviderState::Warning, CHECK_TIMED_OUT),
                );
            }
            self.update_ready(&mut state);
        }
        self.publish_locked(host, &state);
        Ok(())
    }

    /// The state, polled until `deadline`; Ok(None) (logged) when it stays busy and a list is
    /// already published, which the refresh then answers with. With no list published yet there
    /// is nothing to answer with: it keeps polling until `busy_deadline` (the per-provider probe
    /// bound), so a settings save stalled across fsync makes that first refresh late, never
    /// empty, and past it the refresh answers an error, never a success without a list (item 3
    /// review r8 P1, lane E decision; the save holding the mutex is a follow-up).
    async fn state_until(
        &self,
        deadline: tokio::time::Instant,
        busy_deadline: tokio::time::Instant,
    ) -> Result<Option<std::sync::MutexGuard<'_, State>>, ProviderRefusal> {
        let mut warned = false;
        loop {
            if let Some(state) = self.try_state() {
                return Ok(Some(state));
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                if self.current().is_some() {
                    tracing::warn!(
                        "refresh_providers: provider state busy at the deadline; answering with the published list"
                    );
                    return Ok(None);
                }
                if now >= busy_deadline {
                    tracing::warn!("refresh_providers: provider state still busy; refusing");
                    return Err(ProviderRefusal::NotAvailable(
                        "Provider settings are being saved. Try again in a moment.".into(),
                    ));
                }
                if !warned {
                    tracing::warn!(
                        "refresh_providers: provider state busy at the deadline and no list published yet; waiting for it"
                    );
                    warned = true;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The state if nobody holds it right now.
    pub(super) fn try_state(&self) -> Option<std::sync::MutexGuard<'_, State>> {
        match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(e)) => panic!("providers: {e}"),
        }
    }

    /// Latest probed CLI/engine version for `instance_id` (metadata-only telemetry).
    pub fn probe_version(&self, instance_id: &str) -> Option<String> {
        self.state
            .lock()
            .expect("providers")
            .probes
            .get(instance_id)
            .and_then(|p| p.version.clone())
    }
}

fn is_timed_out_marker(probe: &ProviderProbeResult) -> bool {
    probe.status == ServerProviderState::Warning
        && probe.message.as_deref() == Some(CHECK_TIMED_OUT)
        && probe.models.is_empty()
}

async fn probe(
    factory: &dyn EngineFactory,
    target: &ProviderTarget,
    options: &ProbeOptions,
) -> (ProviderProbeResult, ProbeUsageUpdate) {
    match tokio::time::timeout(PROBE_DEADLINE, factory.probe_instance_full(target, options)).await {
        Ok(Ok(mut outcome)) => {
            // A sign-in action with an unusable URL would stop the whole list: dropped.
            if outcome
                .probe
                .auth
                .action
                .as_ref()
                .is_some_and(|a| !valid_sign_in_url(&a.url))
            {
                tracing::warn!("a probe sign-in URL that is not a valid http(s) URL was dropped");
                outcome.probe.auth.action = None;
            }
            (outcome.probe, outcome.usage)
        }
        Ok(Err(EngineError::Unsupported(_))) => (
            status_only(
                ServerProviderState::Warning,
                "This driver cannot report its status yet.",
            ),
            ProbeUsageUpdate::Unchanged,
        ),
        Ok(Err(err)) => (
            status_only(ServerProviderState::Error, &err.to_string()),
            ProbeUsageUpdate::Unchanged,
        ),
        Err(_) => (
            status_only(ServerProviderState::Error, "The status check timed out."),
            ProbeUsageUpdate::Unchanged,
        ),
    }
}

fn idle_auth(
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
