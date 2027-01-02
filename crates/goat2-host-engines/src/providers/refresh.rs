//! Probing provider instances: refresh and its deadlines, per-workspace inventories, and how a
//! probe result replaces (or keeps) the row it stands for.

use goat2_engine_api::macos_asks;

use super::*;

#[path = "auto_refresh.rs"]
pub mod auto_refresh;
pub(super) use auto_refresh::AutoRefreshControl;

impl Providers {
    /// Probe one instance (or every listed one) again, publishing each result as it comes.
    /// Slow: callers that answer a command run it unlocked (it must never hold the command lock).
    /// A background refresh: the probes get the default [ProbeOptions] (no catalog reload).
    pub async fn refresh(
        &self,
        host: &dyn ProvidersHost,
        only: Option<&str>,
    ) -> Result<(), ProviderRefusal> {
        self.refresh_with_options(host, only, ProbeOptions::default())
            .await
    }

    /// Probe one instance (or every listed one) with explicit [ProbeOptions] (e.g.
    /// `refresh_models: true` after sign-in, CLI install/update, or background auto-refresh).
    pub async fn refresh_with_options(
        &self,
        host: &dyn ProvidersHost,
        only: Option<&str>,
        options: ProbeOptions,
    ) -> Result<(), ProviderRefusal> {
        let targets = self.begin_refresh(only)?;
        self.probe_targets(host, targets, None, options).await;
        Ok(())
    }

    /// Probe only listed instances of `driver` with explicit [ProbeOptions] so installing or
    /// removing one CLI never forces unrelated providers (e.g. Antigravity's bundle) to refresh.
    pub async fn refresh_driver_with_options(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        options: ProbeOptions,
    ) {
        let targets = {
            let mut state = self.state.lock().expect("providers");
            self.begin_driver_refresh_locked(&mut state, driver)
        };
        if !targets.is_empty() {
            self.probe_targets(host, targets, None, options).await;
        }
    }

    pub(super) fn begin_driver_refresh_locked(
        &self,
        state: &mut State,
        driver: &str,
    ) -> Vec<(ProviderInstance, u64)> {
        let picked: Vec<ProviderInstance> = state
            .instances
            .iter()
            .filter(|i| self.listed(i) && i.driver == driver)
            .cloned()
            .collect();
        picked
            .into_iter()
            .map(|i| {
                let generation = state.gens.entry(i.instance_id.clone()).or_default();
                *generation += 1;
                let generation = *generation;
                (i, generation)
            })
            .collect()
    }

    /// The initial probe (a host's first providers subscription), answered as
    /// [Self::refresh_for_command] answers: the first list is published within `answer_within` even
    /// when one provider's check never ends (#5517: a headless macOS host's `goat2 provider list`
    /// waited on every check), the check still running shows "The status check timed out." and its
    /// own result replaces that row when it ends. `busy_within` bounds waiting for a settings save.
    pub async fn initial_refresh(
        &self,
        host: &dyn ProvidersHost,
        answer_within: Duration,
        busy_within: Duration,
    ) {
        let arrived = tokio::time::Instant::now();
        let answered = self
            .refresh_for_command(
                host,
                None,
                ProbeOptions::default(),
                arrived + answer_within,
                arrived + busy_within,
            )
            .await;
        if answered.is_err() {
            // The state stayed busy past `busy_within` (a stalled settings save) and nothing was
            // probed: probe without the bound rather than leave the claimed first probe undone.
            let _ = self.refresh(host, None).await;
        }
    }

    /// Refresh one cwd without holding the command lock across the driver probe.
    pub async fn refresh_workspace_for_command(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        cwd: String,
        deadline: tokio::time::Instant,
        busy_deadline: tokio::time::Instant,
    ) -> Result<(), ProviderRefusal> {
        let ready = {
            let Some(state) = self.state_until(deadline, busy_deadline).await? else {
                return Ok(());
            };
            state.ready
        };
        if !ready {
            self.refresh_for_command(host, None, ProbeOptions::default(), deadline, busy_deadline)
                .await?;
        }
        let (instance, epoch, generation) = {
            let Some(mut state) = self.state_until(deadline, busy_deadline).await? else {
                return Ok(());
            };
            let instance = state
                .instances
                .iter()
                .find(|i| i.instance_id == instance_id && self.listed(i))
                .cloned()
                .ok_or_else(|| {
                    ProviderRefusal::NotFound(format!("No provider instance {instance_id}."))
                })?;
            if !instance.enabled {
                return Err(ProviderRefusal::NotAvailable(
                    "Provider is disabled.".into(),
                ));
            }
            let epoch = *state.workspace_epochs.get(instance_id).unwrap_or(&0);
            state.workspace_sequence += 1;
            let generation = state.workspace_sequence;
            state
                .workspace_generations
                .insert((instance_id.to_owned(), cwd.clone()), generation);
            (instance, epoch, generation)
        };
        let factory = self.factory_of(&instance).ok_or_else(|| {
            ProviderRefusal::DriverUnavailable("Provider driver unavailable.".into())
        })?;
        let target = match self.target_of(&instance) {
            Ok(target) => target,
            Err(error) => {
                let mut state = self.state.lock().expect("providers");
                let key = (instance_id.to_owned(), cwd.clone());
                if state.workspace_generations.get(&key) == Some(&generation) {
                    state.workspace_generations.remove(&key);
                }
                return Err(ProviderRefusal::Internal(error));
            }
        };
        let host_for_task = host.clone_host();
        let (reply, mut answer) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let result = async move {
                let host = host_for_task;
                let (result, cwd_lists) =
                    host_skills::check_folder(&*host, &*factory, &target, &instance, &cwd).await;
                let providers = host.providers();
                let mut state = providers.state.lock().expect("providers");
                let key = (instance.instance_id.clone(), cwd.clone());
                if state
                    .workspace_epochs
                    .get(&instance.instance_id)
                    .copied()
                    .unwrap_or(0)
                    != epoch
                    || state.workspace_generations.get(&key) != Some(&generation)
                {
                    return Ok(());
                }
                state.workspace_generations.remove(&key);
                let result = match result {
                    Ok(Ok(result)) => result,
                    // No discovery of its own: the host's lists, the machine's commands.
                    Ok(Err(EngineError::Unsupported(_))) => {
                        goat2_engine_api::WorkspaceProbeResult {
                            slash_commands: None,
                            slash_commands_pending: false,
                            skills: None,
                            checked_at: crate::util::now_rfc3339(),
                        }
                    }
                    Ok(Err(_)) | Err(_) => {
                        return Err(ProviderRefusal::Internal(
                            "Provider workspace discovery failed.".into(),
                        ));
                    }
                };
                let Some(machine) = state.probes.get(&instance.instance_id).cloned() else {
                    return Ok(());
                };
                let inventories = state
                    .workspaces
                    .entry(instance.instance_id.clone())
                    .or_default();
                let previous = inventories
                    .iter()
                    .position(|item| item.snapshot.cwd == cwd)
                    .map(|index| inventories.remove(index));
                let held = previous.as_ref().map(|p| p.host_lists.clone());
                let mut inventory = merge_workspace(cwd, result, previous, &machine);
                inventory.host_lists = cwd_lists.or(held).unwrap_or_default();
                inventories.push(inventory);
                let evicted = (inventories.len() > 16).then(|| inventories.remove(0).snapshot.cwd);
                if let Some(evicted) = evicted {
                    state.live_catalogs.remove(&(instance.instance_id, evicted));
                }
                providers.publish_locked(&*host, &state);
                Ok(())
            }
            .await;
            let _ = reply.send(result);
        });
        host.track(&task);
        let margin =
            ANSWER_MARGIN.min(deadline.saturating_duration_since(tokio::time::Instant::now()) / 10);
        match tokio::time::timeout_at(deadline - margin, &mut answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(ProviderRefusal::Internal(
                "Provider workspace discovery stopped unexpectedly.".into(),
            )),
            Err(_) => Ok(()),
        }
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
    pub(super) fn begin_refresh_locked(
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
        host: &dyn ProvidersHost,
        targets: Vec<(ProviderInstance, u64)>,
        pending: Option<Arc<Mutex<std::collections::HashSet<String>>>>,
        options: ProbeOptions,
    ) {
        let pending = &pending;
        let options = &options;
        // A GOAT-decided slot switched on or off by its check: saved once all checks are in.
        let decided = &std::sync::atomic::AtomicBool::new(false);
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
                // `route`: the model route the probe read (None: turned off, not probed or no
                // route), recorded only when this probe's result is applied below.
                // A GOAT-decided slot is checked even while off: its check decides it (#4258).
                let (mut probe, usage_update, target, machine_lists, route) =
                    if !i.enabled && !i.auto() {
                        (
                            status_only(ServerProviderState::Disabled, "Turned off in settings."),
                            ProbeUsageUpdate::Unchanged,
                            None,
                            HostLists::default(),
                            None,
                        )
                    } else {
                        match self.target_of(i) {
                            Ok(target) => {
                                let started = std::time::Instant::now();
                                tracing::info!(
                                    target: "goat2_host_engines::providers",
                                    instance = %id,
                                    driver = %i.driver,
                                    generation,
                                    "provider probe started"
                                );
                                // First, so an ACP waiting_row lands as its sign-in is published;
                                // bounded by PROBE_DEADLINE so a stalled volume never hangs here.
                                let lists = match tokio::time::timeout(
                                    PROBE_DEADLINE,
                                    HostLists::read(host, i, None),
                                )
                                .await
                                {
                                    Ok(lists) => lists,
                                    Err(_) => {
                                        tracing::warn!(
                                            target: "goat2_host_engines::providers",
                                            instance = %id,
                                            driver = %i.driver,
                                            elapsed_ms = started.elapsed().as_millis() as u64,
                                            "host skills scan timed out during provider probe"
                                        );
                                        HostLists::default()
                                    }
                                };
                                let (probe, usage_update) = probe(factory, &target, options).await;
                                let elapsed_ms = started.elapsed().as_millis() as u64;
                                match probe.status {
                                    ServerProviderState::Error | ServerProviderState::Warning => {
                                        let reason = probe
                                            .message
                                            .as_deref()
                                            .map(goat2_secret_redaction::redact_diagnostic)
                                            .unwrap_or_default();
                                        tracing::warn!(
                                            target: "goat2_host_engines::providers",
                                            instance = %id,
                                            driver = %i.driver,
                                            status = ?probe.status,
                                            elapsed_ms,
                                            reason = %reason,
                                            "provider probe finished with warning or error"
                                        );
                                    }
                                    _ if elapsed_ms >= 5_000 => {
                                        tracing::warn!(
                                            target: "goat2_host_engines::providers",
                                            instance = %id,
                                            driver = %i.driver,
                                            status = ?probe.status,
                                            elapsed_ms,
                                            "provider probe finished slowly"
                                        );
                                    }
                                    _ => {
                                        tracing::info!(
                                            target: "goat2_host_engines::providers",
                                            instance = %id,
                                            driver = %i.driver,
                                            status = ?probe.status,
                                            models = probe.models.len(),
                                            elapsed_ms,
                                            "provider probe finished"
                                        );
                                    }
                                }
                                let route = factory.model_route(&target);
                                (probe, usage_update, Some(target), lists, route)
                            }
                            Err(why) => {
                                tracing::warn!(
                                    target: "goat2_host_engines::providers",
                                    instance = %id,
                                    driver = %i.driver,
                                    reason = %goat2_secret_redaction::redact_diagnostic(&why),
                                    "provider probe skipped: target setup failed"
                                );
                                (
                                    status_only(ServerProviderState::Error, &why),
                                    ProbeUsageUpdate::Unchanged,
                                    None,
                                    HostLists::default(),
                                    None,
                                )
                            }
                        }
                    };
                // A turned-off registry instance keeps no sign-in (v1 driverSnapshots.ts:71-78).
                let turned_off = !i.enabled && i.driver == ACP_REGISTRY;
                let held = macos_asks::is_held(&probe);
                // The result is written and published as soon as it is in; sign-in methods
                // come after (a slow methods call must not keep a finished check hidden: item 3
                // review r5 P2).
                let (applied, renewed_epoch, account_scope_changed, cache_payload) = {
                    let mut state = self.state.lock().expect("providers");
                    if let Some(pending) = pending {
                        pending.lock().expect("pending").remove(&id);
                    }
                    // A settings change or a newer refresh since this probe started wins, except
                    // over a row that holds no result yet (the timed-out marker, or the
                    // "Checking status…" row of an instance just turned on) and that no newer
                    // result has replaced: an older refresh's result still lands when the newer
                    // probe is slower (item 3 review r4 P2). Without it, provider.set_default on
                    // a turned-off provider dropped its own refresh's models whenever the
                    // background probe of the re-enable took the newer generation, and answered
                    // "no discovered models". A settings change moves row_gens past every probe
                    // started before it, so such a probe still never lands.
                    let row_gen = state.row_gens.get(&id).copied().unwrap_or(0);
                    let marker = state.probes.get(&id).is_some_and(holds_no_result);
                    let applied = state.gens.get(&id) == Some(&generation)
                        || (marker && row_gen < generation);
                    let mut renewed_epoch = None;
                    let mut cache_payload = None;
                    if applied {
                        // A GOAT-decided slot follows its check: off while the provider is not
                        // installed here, on once it is (#4258). A person's choice is never moved.
                        let st = &mut *state;
                        if let Some(slot) = st
                            .instances
                            .iter_mut()
                            .find(|s| s.instance_id == id && s.auto())
                        {
                            match install_known(&probe) {
                                Some(installed) => {
                                    if slot.enabled != installed {
                                        slot.enabled = installed;
                                        decided.store(true, std::sync::atomic::Ordering::SeqCst);
                                    }
                                    if !installed {
                                        probe = not_installed_row(probe);
                                    }
                                }
                                // Switched off as not installed, and this check could not
                                // tell: the slot keeps its not-installed row (rebuilt after a
                                // restart, when no row is held yet).
                                None if !slot.enabled => {
                                    probe = match st.probes.get(&id) {
                                        Some(previous)
                                            if install_known(previous) == Some(false) =>
                                        {
                                            previous.clone()
                                        }
                                        _ => not_installed_row(ProviderProbeResult {
                                            message: None,
                                            ..probe
                                        }),
                                    };
                                }
                                None => {}
                            }
                        }
                        let epoch = state.workspace_epochs.get(&id).copied().unwrap_or(0);
                        if i.enabled
                            && state.probe_catalog_epochs.get(&id) == Some(&epoch)
                            && let Some(previous) = state.probes.get(&id)
                        {
                            retain_missing_inventory(&mut probe, previous);
                        }
                        if probe.slash_commands.is_some() || probe.skills.is_some() {
                            state.probe_catalog_epochs.insert(id.clone(), epoch);
                        }
                        let mut probe = sanitize_probe(probe);
                        if probe.installed
                            && probe.status == ServerProviderState::Ready
                            && !probe.models.is_empty()
                        {
                            probe
                                .catalog_freshness
                                .get_or_insert(goat2_contracts::CatalogFreshness::Live);
                            probe
                                .catalog_fetched_at
                                .get_or_insert_with(|| probe.checked_at.clone());
                            cache_payload = state.catalog_cache.record_probe(
                                &id,
                                &probe,
                                catalog_cache::now_unix_ms(),
                            );
                        }
                        let external_signed_out = state.probes.get(&id).is_some_and(|prev| {
                            prev.auth.status == ServerProviderAuthStatus::Authenticated
                        }) && probe.auth.status
                            == ServerProviderAuthStatus::Unauthenticated;
                        let recycles = super::auth::recycles_sessions_on_auth_change(&i.driver);
                        let mut account_scope_changed = false;
                        if usage_account::note_scope(&mut state.usage_scopes, &id, &probe)
                            || external_signed_out
                        {
                            // Signed in as someone else or signed out outside GOAT (a CLI switch
                            // or `agy logout`): the limits held are the previous account's, and
                            // so are a running session's credentials. A new epoch drops them; this
                            // probe read the new state, so its own reading lands in the new epoch
                            // (when no other change raced).
                            account_scope_changed = true;
                            if recycles {
                                state.pending_session_recycle.insert(id.clone());
                            }
                            let before = state.usage_epochs.get(&id).copied().unwrap_or(0);
                            forget_usage(&mut state, &id);
                            let _ = usage_account::note_scope(&mut state.usage_scopes, &id, &probe);
                            if before == usage_epoch {
                                renewed_epoch = state.usage_epochs.get(&id).copied();
                            }
                        } else if recycles && state.pending_session_recycle.contains(&id) {
                            // A prior external account switch/logout recycle timed out: retry on
                            // subsequent probes even when the account state no longer changes.
                            account_scope_changed = true;
                        }
                        let before_sign_in = state.usage_epochs.get(&id).copied().unwrap_or(0);
                        if account_select::note_sign_in(&mut state, i, &probe.auth)
                            && before_sign_in == renewed_epoch.unwrap_or(usage_epoch)
                        {
                            renewed_epoch = state.usage_epochs.get(&id).copied();
                        }
                        self.auto_refresh
                            .record_probe(&id, &probe, catalog_cache::now_unix_ms());
                        state.probes.insert(id.clone(), probe);
                        state.host_lists.insert(id.clone(), machine_lists);
                        session_catalogs::probe_landed(&mut state, &id);
                        state.row_gens.insert(id.clone(), generation);
                        if turned_off {
                            self.forget_registry_sign_in(&mut state, i);
                        }
                        self.update_ready(&mut state);
                        (applied, renewed_epoch, account_scope_changed, cache_payload)
                    } else {
                        self.update_ready(&mut state);
                        (false, None, false, None)
                    }
                };
                if cache_payload.is_some() {
                    let _write_guard = self.catalog_cache_writer.lock().await;
                    let latest_payload = self
                        .state
                        .lock()
                        .expect("providers")
                        .catalog_cache
                        .snapshot();
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Err(err) = latest_payload.write() {
                            tracing::warn!(%err, "provider catalog cache write failed");
                        }
                    })
                    .await;
                }
                let usage_epoch = renewed_epoch.unwrap_or(usage_epoch);
                if applied {
                    if account_scope_changed {
                        let recycler = host.clone_host();
                        let instance = id.clone();
                        let recycles = super::auth::recycles_sessions_on_auth_change(&i.driver);
                        let task = tokio::spawn(async move {
                            if recycles {
                                recycler
                                    .providers()
                                    .recycle_with_auth_barrier(&*recycler, &instance)
                                    .await;
                            } else {
                                let _ = recycler.restart_stale_sessions(&instance).await;
                            }
                        });
                        host.track(&task);
                    }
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
                    // The route this probe read, only with its result (a stale probe whose
                    // result did not land must not move the route either); checked in the
                    // background (2 s at most), so it never holds the published result back.
                    if self.set_route(&id, route.as_deref()) {
                        let checker = host.clone_host();
                        let instance = id.clone();
                        let task = tokio::spawn(async move {
                            checker.providers().check_route(&instance).await;
                        });
                        host.track(&task);
                    }
                }
                self.publish(host);
                // Sign-in methods for an instance with no flow yet (v1 lists them idle).
                // Bounded like the probe: a hanging driver never stalls the whole list. To ask a
                // driver for them can start its program, which a check leaves to the person when
                // macOS asks about it.
                let Some(target) = target.filter(|_| applied && !held) else {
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
        if decided.load(std::sync::atomic::Ordering::SeqCst) {
            self.save_decided();
        }
    }

    /// Save what the checks decided for GOAT-decided slots, so the next start begins from it.
    /// Through the writer like every settings write; a failed save only means the next start
    /// decides again. Never creates the file: a host whose list is only GOAT's defaults has no
    /// file, so the GOAT 2 (Dev) import (`import_if_absent`, under the same writer) still offers
    /// the person's own settings; such a host decides again at each start.
    pub(super) fn save_decided(&self) {
        let _writer = self.writer.lock().expect("provider settings writer");
        if self.ensure_secrets_wal_clear().is_err() {
            return;
        }
        if std::fs::symlink_metadata(&self.path).is_err() {
            return;
        }
        let instances = self.state.lock().expect("providers").instances.clone();
        if let Err(err) = save(&self.path, &instances) {
            tracing::warn!(%err, "provider defaults decided by their checks not saved");
        }
    }

    /// Ready only when every listed instance has a row: the initial probe's results can be
    /// discarded by a newer refresh or setting, and an empty or partial first list would read
    /// as "no providers".
    pub(super) fn update_ready(&self, state: &mut State) {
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
        host: &dyn ProvidersHost,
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
        let probing = host.clone_host();
        let still = pending.clone();
        let task = tokio::spawn(async move {
            probing
                .providers()
                .probe_targets(&*probing, targets, Some(still), options)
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
                    let mut marker = status_only(ServerProviderState::Warning, CHECK_TIMED_OUT);
                    let epoch = state.workspace_epochs.get(id).copied().unwrap_or(0);
                    if state.probe_catalog_epochs.get(id) == Some(&epoch)
                        && let Some(previous) = state.probes.get(id)
                    {
                        retain_missing_inventory(&mut marker, previous);
                    }
                    state.probes.insert(id.clone(), marker);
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
    pub(super) async fn state_until(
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
    #[doc(hidden)]
    pub fn try_state(&self) -> Option<std::sync::MutexGuard<'_, State>> {
        match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(e)) => panic!("providers: {e}"),
        }
    }

    pub fn workspace_epoch(&self, instance_id: &str) -> u64 {
        self.state
            .lock()
            .expect("providers")
            .workspace_epochs
            .get(instance_id)
            .copied()
            .unwrap_or(0)
    }
}

pub(super) fn is_timed_out_marker(probe: &ProviderProbeResult) -> bool {
    probe.status == ServerProviderState::Warning
        && probe.message.as_deref() == Some(CHECK_TIMED_OUT)
        && probe.models.is_empty()
}

/// A row that stands in for a result still to come: the timed-out marker, or the
/// "Checking status…" row of an instance that was just turned on or added.
pub(super) fn holds_no_result(probe: &ProviderProbeResult) -> bool {
    is_timed_out_marker(probe)
        || (probe.status == ServerProviderState::Warning
            && probe.message.as_deref() == Some(CHECKING)
            && probe.models.is_empty())
}

/// Whether every row of a published list holds its check's own result (none is a timed-out marker or
/// a "Checking status…" row): what a caller that may wait for the whole list waits for.
pub fn list_settled(list: &[ServerProviderEntry]) -> bool {
    !list.iter().any(|entry| holds_no_result(&entry.probe))
}

/// The program that a check of `target` would start although macOS asks a person about it first. Nobody asked for it to start, so
/// the check has to do without.
pub(super) async fn held_program(
    factory: &dyn EngineFactory,
    target: &ProviderTarget,
) -> Option<PathBuf> {
    let program = factory.checked_program(target).await?;
    let look = move || macos_asks::would_ask(&program).then_some(program);
    tokio::task::spawn_blocking(look).await.ok().flatten()
}

/// A warning, because clients start nothing from a row in error, and a person may start this one.
fn held_row(program: &Path) -> ProviderProbeResult {
    ProviderProbeResult {
        cli: Some(goat2_contracts::ServerProviderCli::Present),
        binary_path: Some(program.display().to_string()),
        ..status_only(ServerProviderState::Warning, macos_asks::MACOS_ASKS)
    }
}

pub(super) async fn probe(
    factory: &dyn EngineFactory,
    target: &ProviderTarget,
    options: &ProbeOptions,
) -> (ProviderProbeResult, ProbeUsageUpdate) {
    let check = async {
        if let Some(program) = held_program(factory, target).await {
            return Ok(goat2_engine_api::ProbeOutcome {
                probe: held_row(&program),
                usage: ProbeUsageUpdate::Unchanged,
            });
        }
        factory.probe_instance_full(target, options).await
    };
    match tokio::time::timeout(PROBE_DEADLINE, check).await {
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

/// A row with only a state and a reason: nothing about install, sign-in or models is known.
/// `installed` stays true because v1's UI reads `installed:false` as "not found", which such a
/// row does not know (v1 shows these as "needs attention").
#[doc(hidden)]
pub fn status_only(status: ServerProviderState, message: &str) -> ProviderProbeResult {
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: None,
        installed_version: None,
        cli: None,
        binary_path: None,
        status,
        auth: unknown_auth(),
        provider_sources: None,
        models: Vec::new(),
        checked_at: crate::util::now_rfc3339(),
        message: Some(message.to_owned()),
        catalog_freshness: None,
        catalog_fetched_at: None,
    }
}

pub(super) fn unknown_auth() -> ServerProviderAuth {
    serde_json::from_value(serde_json::json!({ "status": ServerProviderAuthStatus::Unknown }))
        .expect("an auth with only a status decodes")
}

/// After a settings write: the instance's row now stands for the new settings, so no probe
/// started before it (from the old settings, also while the save ran) may replace the row, not
/// even over a timed-out marker (item 3 review r5 P2; settings writer review P2).
/// What is known about the account goes too: its limits were those of the old home, environment or sign-in.
#[doc(hidden)]
pub fn invalidate_probes(state: &mut State, instance_id: &str) {
    invalidate_row(state, instance_id);
    forget_usage(state, instance_id);
}

/// [invalidate_probes] after a write that cannot change who is signed in: the account keeps its limits.
pub(super) fn invalidate_row(state: &mut State, instance_id: &str) {
    account_select::keep_kind(state, instance_id);
    *state
        .workspace_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
    state.live_catalogs.retain(|(id, _), _| id != instance_id);
    state.session_catalogs.forget(instance_id);
    state.probe_catalog_epochs.remove(instance_id);
    state.workspaces.remove(instance_id);
    // The new settings can name another home, where the files' commands are not.
    if let Some(lists) = state.host_lists.get_mut(instance_id) {
        lists.commands.clear();
    }
    state
        .workspace_generations
        .retain(|(id, _), _| id != instance_id);
    let generation = {
        let generation = state.gens.entry(instance_id.to_owned()).or_default();
        *generation += 1;
        *generation
    };
    state.row_gens.insert(instance_id.to_owned(), generation);
    // A row from the previous settings cannot describe the new configuration, even if
    // the old probe had already finished. Keep a visible checking row until a new probe lands.
    if state
        .instances
        .iter()
        .any(|i| i.instance_id == instance_id && i.enabled)
    {
        state.probes.insert(
            instance_id.to_owned(),
            status_only(ServerProviderState::Warning, CHECKING),
        );
    }
}

pub(super) fn retain_missing_inventory(
    next: &mut ProviderProbeResult,
    previous: &ProviderProbeResult,
) {
    if next.slash_commands.is_none() {
        next.slash_commands.clone_from(&previous.slash_commands);
    }
    if next.skills.is_none() {
        next.skills.clone_from(&previous.skills);
    }
}
