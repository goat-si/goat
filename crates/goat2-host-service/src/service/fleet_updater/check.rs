//! Fleet updater check operations.

use super::*;

impl FleetUpdater {
    /// Scans local and remote fleet machines in parallel with bounded concurrency and
    /// non-blocking soft-budget partial progress.
    pub async fn check(
        &self,
        include_runtimes: bool,
        hosts: Option<Vec<String>>,
    ) -> FleetUpdateCheckResult {
        self.check_with_force(include_runtimes, hosts, false).await
    }

    /// The newest GOAT 2 server release named by this machine's release source
    /// ([FleetBackend::latest_server_release]).
    pub async fn latest_server_release(&self) -> Option<String> {
        self.backend.latest_server_release().await
    }

    /// Like `check`, but a forced check refreshes completed probes while joining those in flight.
    pub async fn check_with_force(
        &self,
        include_runtimes: bool,
        hosts: Option<Vec<String>>,
        force: bool,
    ) -> FleetUpdateCheckResult {
        self.check_as(include_runtimes, hosts, force, self.fleet_role())
            .await
    }

    // Pin the role through discovery and probe dispatch so a serving Hub cannot forward.
    pub(super) async fn check_as(
        &self,
        include_runtimes: bool,
        hosts: Option<Vec<String>>,
        force: bool,
        role: FleetRole,
    ) -> FleetUpdateCheckResult {
        if force {
            self.backend.forget_failed_feeds();
        }
        self.check_within(
            include_runtimes,
            hosts,
            force,
            self.config.check_soft_budget,
            true,
            role,
        )
        .await
    }

    /// This machine's own update report for a Pen member that asked (#4264): the full check of
    /// this machine when it ends within [FleetUpdaterConfig::report_within], else what it already
    /// knows (its server rows) with `checking_more` while the runtime probe keeps running for the
    /// next ask. It never replaces the check this machine's own applies read.
    pub async fn member_report(&self, include_runtimes: bool) -> FleetUpdateCheckResult {
        let within = self.config.report_within;
        let role = self.fleet_role();
        let here = || Some(vec!["local".to_owned()]);
        if !include_runtimes {
            return self
                .check_within(false, here(), false, within, false, role.clone())
                .await;
        }
        let (full, servers) = tokio::join!(
            self.check_within(true, here(), false, within, false, role.clone()),
            self.check_within(false, here(), false, within, false, role.clone())
        );
        if !full.checking_more {
            return full;
        }
        FleetUpdateCheckResult {
            checking_more: true,
            ..servers
        }
    }

    pub(super) async fn check_within(
        &self,
        include_runtimes: bool,
        hosts: Option<Vec<String>>,
        force: bool,
        soft_budget: Duration,
        // Whether this check becomes the snapshot applies read (a member's report for another
        // machine never does).
        record: bool,
        role: FleetRole,
    ) -> FleetUpdateCheckResult {
        let filter_slice = hosts.as_deref().filter(|h| !h.is_empty());
        let child = matches!(role, FleetRole::Child { .. });
        let discovered = match self
            .discover_shared(if child { None } else { filter_slice })
            .await
        {
            Ok(found) => found,
            Err(error) => {
                return FleetUpdateCheckResult {
                    checked_at: crate::util::now_rfc3339(),
                    checking_more: false,
                    app_and_servers: Vec::new(),
                    runtimes: Vec::new(),
                    timed_out_hosts: Vec::new(),
                    errors: vec![FleetHostError {
                        host: "fleet".to_owned(),
                        error,
                        reason: None,
                    }],
                    auto_update: Vec::new(),
                };
            }
        };
        let discovered = deduplicate_targets(discovered);
        let (targets, linked) = match role {
            FleetRole::Child {
                hub_device_id,
                hub_node_id,
            } => (
                fleet_hub::child_targets(
                    discovered,
                    hub_device_id.as_deref(),
                    &hub_node_id,
                    filter_slice,
                ),
                Some(hub_device_id.is_some()),
            ),
            _ => (filter_targets(discovered, filter_slice), None),
        };
        // Local probes are always shared. A member report and a fleet report are distinct.
        let key_for = |t: &FleetTarget| {
            (
                t.clone(),
                include_runtimes,
                if t.is_local { None } else { linked },
            )
        };
        let projection = filter_slice.filter(|_| child && targets.iter().any(|t| !t.is_local));

        let checked_at = crate::util::now_rfc3339();
        let soft_deadline = tokio::time::Instant::now() + soft_budget;

        // A check owns the probes, not the request waiting for them. Subsequent polls reuse
        // both in-flight probes and recent results; a targeted retry replaces a timed-out probe.
        {
            let mut probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            let checking = probes.iter().any(|((_, runtimes, _), probe)| {
                *runtimes == include_runtimes && probe.outcome.is_none()
            });
            probes.retain(|(_, runtimes, _), probe| {
                (checking && *runtimes == include_runtimes)
                    || probe.outcome.is_none()
                    || probe.last_access.elapsed() < PROBE_CACHE_TTL
            });
            for target in &targets {
                let key = key_for(target);
                if let Some(probe) = probes.get_mut(&key) {
                    probe.last_access = tokio::time::Instant::now();
                }
                let refresh = force
                    && probes
                        .get(&key)
                        .is_some_and(|probe| probe.outcome.is_some());
                // A machine that answered with part of its report is asked again on every check
                // until it answers in full (#4264); its part stays shown meanwhile.
                let stale = probes
                    .get(&key)
                    .and_then(|probe| probe.outcome.clone())
                    .filter(TargetProbeOutcome::is_partial);
                if probes.contains_key(&key) && !refresh && stale.is_none() {
                    continue;
                }
                probes.insert(
                    key.clone(),
                    CachedProbe {
                        outcome: None,
                        stale,
                        last_access: tokio::time::Instant::now(),
                    },
                );
                let hub = key.2;
                let backend = Arc::clone(&self.backend);
                let reader = self.member_reader.get().cloned();
                let timing = super::super::fleet_member::MemberTiming::of(&self.config);
                let sem = Arc::clone(&self.probe_semaphore);
                let probe_cache = Arc::clone(&self.probes);
                let changed = Arc::clone(&self.probe_changed);
                let target = target.clone();
                let per_host_timeout = self.config.per_host_timeout;
                tokio::spawn(async move {
                    let failed_target = target.clone();
                    let outcome = tokio::spawn(async move {
                        match sem.acquire_owned().await {
                            Ok(_permit) => match tokio::time::timeout(
                                per_host_timeout,
                                probe_target(
                                    backend.as_ref(),
                                    reader.as_deref(),
                                    &target,
                                    include_runtimes,
                                    timing,
                                    hub,
                                    force,
                                ),
                            )
                            .await
                            {
                                Ok(outcome) => outcome,
                                Err(_) if hub.is_some() => TargetProbeOutcome::Slow {
                                    error: FleetHostError {
                                        host: target.host.clone(),
                                        error: format!(
                                            "The Hub {} did not answer. Check again.",
                                            target.machine_label
                                        ),
                                        reason: Some(
                                            FleetHostErrorReasonKnown::HubUnreachable.into(),
                                        ),
                                    },
                                    target,
                                },
                                Err(_) => TargetProbeOutcome::TimedOut { target },
                            },
                            Err(_) => TargetProbeOutcome::error(
                                target,
                                "fleet probe concurrency limiter closed".to_string(),
                            ),
                        }
                    })
                    .await
                    .unwrap_or_else(|error| {
                        TargetProbeOutcome::error(
                            failed_target,
                            format!("fleet probe task failed: {error}"),
                        )
                    });
                    if let Some(probe) = probe_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_mut(&key)
                    {
                        probe.outcome = Some(outcome);
                        probe.stale = None;
                        probe.last_access = tokio::time::Instant::now();
                    }
                    changed.notify_waiters();
                });
            }
        }

        let mut timed_out_hosts: Vec<String> = Vec::new();
        let mut errors: Vec<FleetHostError> = Vec::new();
        let mut app_and_servers: Vec<FleetServerUpdateEntry> = Vec::new();
        let mut runtimes: Vec<FleetRuntimeUpdateEntry> = Vec::new();
        let mut server_targets: HashMap<String, FleetTarget> = HashMap::new();
        let mut runtime_targets: HashMap<String, FleetTarget> = HashMap::new();
        let mut self_applying: HashSet<String> = HashSet::new();
        let outcomes = loop {
            let notified = self.probe_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let outcomes: Vec<_> = {
                let probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
                targets
                    .iter()
                    .map(|target| {
                        probes
                            .get(&key_for(target))
                            .and_then(|probe| probe.outcome.clone())
                    })
                    .collect()
            };
            if outcomes.iter().all(Option::is_some) || tokio::time::Instant::now() >= soft_deadline
            {
                break outcomes;
            }
            if tokio::time::timeout_at(soft_deadline, notified)
                .await
                .is_err()
            {
                // Read one final time so completions at the deadline are not lost.
                continue;
            }
        };
        // A machine still being asked again shows the part it answered before.
        let outcomes: Vec<_> = {
            let probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            outcomes
                .into_iter()
                .zip(&targets)
                .map(|(outcome, target)| {
                    outcome.or_else(|| {
                        probes
                            .get(&key_for(target))
                            .and_then(|probe| probe.stale.clone())
                    })
                })
                .collect()
        };
        let checking_more = outcomes
            .iter()
            .any(|outcome| outcome.as_ref().is_none_or(TargetProbeOutcome::is_partial));
        for outcome in outcomes.into_iter().flatten() {
            match outcome {
                TargetProbeOutcome::Completed {
                    target,
                    servers,
                    runtimes: target_runtimes,
                    errors: target_errors,
                    partial: _,
                    applies_itself,
                } => {
                    if applies_itself {
                        self_applying.insert(target.id.clone());
                    }
                    for entry in &servers {
                        server_targets.insert(entry.id.clone(), target.clone());
                    }
                    for entry in &target_runtimes {
                        runtime_targets.insert(entry.id.clone(), target.clone());
                    }
                    app_and_servers.extend(servers);
                    runtimes.extend(target_runtimes);
                    errors.extend(target_errors);
                }
                TargetProbeOutcome::TimedOut { target } => {
                    timed_out_hosts.push(target.host.clone());
                    errors.push(FleetHostError {
                        host: target.host,
                        error: format!(
                            "{} did not answer in {} s",
                            target.machine_label,
                            self.config.per_host_timeout.as_secs_f64()
                        ),
                        reason: Some(FleetHostErrorReasonKnown::NoAnswer.into()),
                    });
                }
                TargetProbeOutcome::Slow { target, error } => {
                    timed_out_hosts.push(target.host);
                    errors.push(error);
                }
                TargetProbeOutcome::Error { error, .. } => errors.push(error),
            }
        }

        // Deterministic sorting: local machine first, then alphabetical by machine_label / id.
        let local_hosts: HashSet<String> = targets
            .iter()
            .filter(|t| t.is_local)
            .map(|t| t.host.clone())
            .collect();

        app_and_servers.sort_by(|a, b| {
            b.is_local
                .cmp(&a.is_local)
                .then_with(|| {
                    a.machine_label
                        .to_ascii_lowercase()
                        .cmp(&b.machine_label.to_ascii_lowercase())
                })
                .then_with(|| server_kind_rank(a.kind).cmp(&server_kind_rank(b.kind)))
                .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });

        runtimes.sort_by(|a, b| {
            let a_local = local_hosts.contains(&a.host);
            let b_local = local_hosts.contains(&b.host);
            b_local
                .cmp(&a_local)
                .then_with(|| {
                    a.machine_label
                        .to_ascii_lowercase()
                        .cmp(&b.machine_label.to_ascii_lowercase())
                })
                .then_with(|| {
                    a.runtime
                        .to_ascii_lowercase()
                        .cmp(&b.runtime.to_ascii_lowercase())
                })
                .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });

        timed_out_hosts.sort();
        timed_out_hosts.dedup();
        errors.sort_by(|a, b| a.host.cmp(&b.host).then_with(|| a.error.cmp(&b.error)));

        let result = FleetUpdateCheckResult {
            checked_at,
            checking_more,
            app_and_servers,
            runtimes,
            timed_out_hosts,
            errors,
            auto_update: Vec::new(),
        };

        self.record_local_check(&result);

        if !record {
            return result;
        }
        let mut snapshot = CachedFleetSnapshot {
            check_result: result.clone(),
            server_targets,
            runtime_targets,
            self_applying,
        };
        if filter_slice.is_some() {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(previous) = guard.as_ref() {
                let filtered_ids: HashSet<_> = targets.iter().map(|target| &target.id).collect();
                for id in &previous.self_applying {
                    if !filtered_ids.contains(id) {
                        snapshot.self_applying.insert(id.clone());
                    }
                }
                for (id, target) in &previous.server_targets {
                    if !filtered_ids.contains(&target.id) {
                        snapshot.server_targets.insert(id.clone(), target.clone());
                        if let Some(entry) = previous
                            .check_result
                            .app_and_servers
                            .iter()
                            .find(|entry| &entry.id == id)
                        {
                            snapshot.check_result.app_and_servers.push(entry.clone());
                        }
                    }
                }
                for (id, target) in &previous.runtime_targets {
                    if !filtered_ids.contains(&target.id) {
                        snapshot.runtime_targets.insert(id.clone(), target.clone());
                        if let Some(entry) = previous
                            .check_result
                            .runtimes
                            .iter()
                            .find(|entry| &entry.id == id)
                        {
                            snapshot.check_result.runtimes.push(entry.clone());
                        }
                    }
                }
            }
            *guard = Some(snapshot);
        } else {
            self.write_cache(snapshot);
        }

        match projection {
            Some(names) => fleet_hub::project_hosts(result, names),
            None => result,
        }
    }
}
