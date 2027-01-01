//! Fleet updater sync operations.

use super::*;

impl FleetUpdater {
    /// This machine as an OpenCodex Child, asked by its Home: runs the bound sync while `hold` keeps new work out, and
    /// keeps holding it until `ocx` ends, also after [super::super::opencodex_child_sync::CHILD_SYNC_DEADLINE] (then the
    /// answer is `unknown`: the sync may still change the machine).
    pub async fn run_bound_child_sync(
        &self,
        link_id: &str,
        hold: Box<dyn Send + Sync>,
    ) -> OpenCodexChildSyncOutcome {
        use super::super::opencodex_child_sync as child;
        if !child::valid_link_id(link_id) {
            return OpenCodexChildSyncOutcome::Failed {
                error: "the Home sent a malformed link id; nothing was changed".to_owned(),
            };
        }
        // Another Home request is still syncing here: this one changes nothing.
        let Ok(flight) = Arc::clone(&self.child_flight).try_lock_owned() else {
            return OpenCodexChildSyncOutcome::Deferred {
                reason: goat2_contracts::OpenCodexSyncDeferralKnown::Busy.into(),
                busy_threads: None,
            };
        };
        let done = match self.backend.start_bound_child_sync(link_id).await {
            Ok(done) => done,
            Err(outcome) => return outcome,
        };
        let (answer, answered) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            // A hung ocx never holds this machine's work forever: past the ceiling admission reopens (the sync may
            // still change the machine, and the Home already reads it as unknown).
            let end = tokio::select! {
                end = done => Some(end),
                () = tokio::time::sleep(child::HOLD_CEILING) => None,
            };
            drop(hold);
            // The next Home request may start once this ocx is done (or past the ceiling).
            drop(flight);
            match end {
                Some(end) => {
                    let _ = answer.send(end);
                }
                None => tracing::warn!(
                    ceiling_secs = child::HOLD_CEILING.as_secs(),
                    "ocx sync still runs past the hold ceiling: new work is admitted again"
                ),
            }
        });
        match tokio::time::timeout(child::CHILD_SYNC_DEADLINE, answered).await {
            Err(_) => OpenCodexChildSyncOutcome::Unknown {
                cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::TimedOut.into(),
            },
            Ok(Ok(Ok(Ok(end)))) => {
                child::classify(end.code, &end.stdout, &end.stderr, || end.failure.clone())
            }
            Ok(Ok(Ok(Err(err)))) => OpenCodexChildSyncOutcome::Failed {
                error: child::one_line(&format!("ocx sync: {err}")),
            },
            // The waiter went away without a result: the command may have run.
            Ok(_) => OpenCodexChildSyncOutcome::Unknown {
                cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::StreamLost.into(),
            },
        }
    }

    /// Synchronizes OpenCodex's current model catalog into Codex config on the Home machine
    /// first and then on each Child machine.
    ///
    /// Fail-closed: if the Home sync fails, Child machines are NOT synced with stale models and
    /// are recorded in `failed_hosts` with an explicit error referencing the Home failure.
    /// `models_loaded` reports the peak catalog size loaded across synced hosts (avoiding
    /// double-counting the same catalog across Home and Children).
    pub async fn opencodex_sync(&self, hosts: Option<Vec<String>>) -> OpenCodexSyncResult {
        let _flight = self.sync_flight.lock().await;
        let filter_slice = hosts.as_deref().filter(|h| !h.is_empty());
        let discovered = self.backend.discover_targets(filter_slice).await;
        let targets = filter_targets(deduplicate_targets(discovered), filter_slice);

        let sem = Arc::new(Semaphore::new(self.config.effective_max_concurrency()));
        let mut probe_set: JoinSet<(FleetTarget, Result<Vec<RuntimeProbeSnapshot>, String>)> =
            JoinSet::new();

        for target in targets {
            let backend = Arc::clone(&self.backend);
            let sem = Arc::clone(&sem);
            let per_host_timeout = self.config.per_host_timeout;
            probe_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (
                        target,
                        Err("fleet sync concurrency limiter closed".to_string()),
                    );
                };
                let probed =
                    match tokio::time::timeout(per_host_timeout, backend.probe_runtimes(&target))
                        .await
                    {
                        Ok(res) => res,
                        Err(_) => Err(format!(
                            "runtime probe timed out after {}s",
                            per_host_timeout.as_secs()
                        )),
                    };
                (target, probed)
            });
        }

        let mut homes: Vec<FleetTarget> = Vec::new();
        let mut children: Vec<FleetTarget> = Vec::new();
        let mut probe_failures: Vec<OpenCodexHostSyncFailure> = Vec::new();

        while let Some(joined) = probe_set.join_next().await {
            match joined {
                Ok((target, Ok(snapshots))) => {
                    let role = snapshots
                        .iter()
                        .find(|s| {
                            s.kind == FleetRuntimeKind::Opencodex
                                || s.runtime.eq_ignore_ascii_case(OPENCODEX_RUNTIME)
                        })
                        .and_then(|s| s.open_codex_role.as_ref());
                    match role {
                        Some(RoleRead::Role(OpenCodexRole::Home)) => homes.push(target),
                        Some(RoleRead::Role(OpenCodexRole::Child)) => children.push(target),
                        Some(RoleRead::Silent) => probe_failures.push(OpenCodexHostSyncFailure {
                            link_mismatch: None,
                            host: target.host,
                            role: None,
                            error: format!("runtime probe failed: {SILENT_OPENCODEX}"),
                        }),
                        Some(RoleRead::Standalone | RoleRead::Unknown(_)) | None => {}
                    }
                }
                Ok((target, Err(err))) => {
                    tracing::warn!(
                        host = %target.host,
                        error = %err,
                        "opencodex_sync failed probing target"
                    );
                    probe_failures.push(OpenCodexHostSyncFailure {
                        link_mismatch: None,
                        host: target.host,
                        role: None,
                        error: format!("runtime probe failed: {err}"),
                    });
                }
                Err(join_err) => {
                    tracing::warn!(
                        error = %join_err,
                        "opencodex_sync runtime probe task aborted"
                    );
                }
            }
        }

        sort_targets_deterministically(&mut homes);
        sort_targets_deterministically(&mut children);

        if homes.is_empty() && children.is_empty() {
            probe_failures.sort_by(|a, b| a.host.cmp(&b.host));
            return OpenCodexSyncResult {
                deferred_hosts: Vec::new(),
                unknown_hosts: Vec::new(),
                home_host: None,
                synced_hosts: Vec::new(),
                failed_hosts: probe_failures,
                models_loaded: 0,
            };
        }

        let home_host = homes.first().map(|t| t.host.clone());
        let mut synced_hosts: Vec<String> = Vec::new();
        let mut failed_hosts: Vec<OpenCodexHostSyncFailure> = probe_failures;
        let mut deferred_hosts = Vec::new();
        let mut unknown_hosts = Vec::new();
        let mut models_loaded: u32 = 0;
        let mut home_failure: Option<String> = None;

        // 1. Sync Home strictly BEFORE any Child starts.
        // Fail-closed: if Children exist without a confirmed reachable Home, refuse to sync
        // Children with potentially stale models.
        if homes.is_empty() && !children.is_empty() {
            let detail = if failed_hosts.is_empty() {
                "OpenCodex Home is not a Pen-connected machine; connect it with Pen or name its SSH host".to_string()
            } else {
                let probe_summary: Vec<String> = failed_hosts
                    .iter()
                    .map(|f| format!("{}: {}", f.host, f.error))
                    .collect();
                format!(
                    "OpenCodex Home could not be confirmed ({})",
                    probe_summary.join("; ")
                )
            };
            home_failure = Some(detail);
        }

        // The Home whose links name the Children (P1-03.1).
        let link_home = homes.first().cloned();
        for home in homes {
            let outcome = tokio::time::timeout(
                self.config.sync_timeout,
                // Its steps share a budget inside this limit, so they answer first (#4769).
                within(
                    self.config.sync_timeout,
                    self.backend.sync_opencodex(&home, OpenCodexRole::Home),
                ),
            )
            .await;
            match outcome {
                Ok(Ok(count)) => {
                    synced_hosts.push(home.host);
                    models_loaded = models_loaded.max(count);
                }
                Ok(Err(err)) => {
                    if home_failure.is_none() {
                        home_failure = Some(err.clone());
                    }
                    failed_hosts.push(OpenCodexHostSyncFailure {
                        link_mismatch: None,
                        host: home.host,
                        role: Some(OpenCodexRole::Home),
                        error: err,
                    });
                }
                Err(_) => {
                    let err = format!(
                        "OpenCodex Home sync timed out after {}s",
                        self.config.sync_timeout.as_secs()
                    );
                    if home_failure.is_none() {
                        home_failure = Some(err.clone());
                    }
                    failed_hosts.push(OpenCodexHostSyncFailure {
                        link_mismatch: None,
                        host: home.host,
                        role: Some(OpenCodexRole::Home),
                        error: err,
                    });
                }
            }
        }

        // 2. Fail-closed if Home failed; otherwise sync Children with bounded concurrency.
        if let Some(ref err) = home_failure {
            for child in children {
                failed_hosts.push(OpenCodexHostSyncFailure {
                    link_mismatch: None,
                    host: child.host,
                    role: Some(OpenCodexRole::Child),
                    error: format!("skipped because OpenCodex Home sync failed: {err}"),
                });
            }
        } else if !children.is_empty() {
            // P1-03.1: a Child syncs only through its own GOAT host, which holds its work for the whole sync and binds
            // the sync to this Home's link to it. Never `ocx sync` run here on its behalf.
            let links = match &link_home {
                Some(home) => self.backend.home_link_status(home).await,
                None => Err("no OpenCodex Home".to_owned()),
            };
            let syncer = self.child_syncer.get().cloned();
            // All Children at once: each is one Pen request here and the work runs on the Child, so the whole phase
            // ends within one Child's deadline (the web waits a little longer than that).
            let links = Arc::new(links);
            let mut child_set: JoinSet<(usize, super::super::opencodex_child_sync::ChildResult)> =
                JoinSet::new();
            let hosts: Vec<String> = children.iter().map(|c| c.host.clone()).collect();
            for (idx, child) in children.into_iter().enumerate() {
                let links = Arc::clone(&links);
                let syncer = syncer.clone();
                child_set.spawn(async move {
                    let result = super::super::opencodex_child_sync::sync_child(
                        &child,
                        &links,
                        syncer.as_deref(),
                    )
                    .await;
                    (idx, result)
                });
            }
            let mut child_outcomes = Vec::new();
            while let Some(joined) = child_set.join_next().await {
                match joined {
                    Ok(item) => child_outcomes.push(item),
                    Err(join_err) => {
                        tracing::warn!(error = %join_err, "opencodex child sync task aborted");
                    }
                }
            }
            // A task that ended without a result may have sent its request: that Child's outcome is unknown.
            for (idx, host) in hosts.into_iter().enumerate() {
                if !child_outcomes.iter().any(|(i, _)| *i == idx) {
                    child_outcomes.push((
                        idx,
                        super::super::opencodex_child_sync::ChildResult::Unknown(
                            goat2_contracts::OpenCodexHostSyncUnknown {
                                host,
                                cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::StreamLost
                                    .into(),
                            },
                        ),
                    ));
                }
            }
            child_outcomes.sort_by_key(|(idx, _)| *idx);
            for (_, result) in child_outcomes {
                use super::super::opencodex_child_sync::ChildResult;
                match result {
                    ChildResult::Synced {
                        host,
                        models_loaded: count,
                    } => {
                        synced_hosts.push(host);
                        models_loaded = models_loaded.max(count);
                    }
                    ChildResult::Deferred(deferral) => deferred_hosts.push(deferral),
                    ChildResult::Failed(failure) => failed_hosts.push(failure),
                    ChildResult::Unknown(unknown) => unknown_hosts.push(unknown),
                }
            }
        }

        OpenCodexSyncResult {
            deferred_hosts,
            unknown_hosts,
            home_host,
            synced_hosts,
            failed_hosts,
            models_loaded,
        }
    }
}
